"""Common real-manager notify/watchdog matrix; no host service installation.

Uses the existing disposable SLES Case and the existing approved 228 bootstrap.
Every case retains manager receipts/properties; an evidence gap cannot pass.
"""
import json
from pathlib import Path
import re
import time
import traceback

ROOT = Path(__file__).resolve().parents[1]
PROPERTIES = ('Type,NotifyAccess,WatchdogUSec,WatchdogTimestampMonotonic,Restart,RestartUSec,'
              'StartLimitInterval,StartLimitIntervalUSec,StartLimitBurst,StartLimitAction,'
              'TimeoutStartUSec,TimeoutStopUSec,LimitCORE,KillMode,SendSIGKILL,'
              'ActiveState,SubState,MainPID,ExecMainCode,ExecMainStatus,Result,NRestarts,StatusText,'
              'User,Group,RootDirectory,CapabilityBoundingSet,NoNewPrivileges,UMask')
KINDS = ('pre-ready', 'stop-restart', 'watchdog-recovery', 'live-child', 'rate-limit',
         'load', 'incomplete-stop', 'large-history')


def duration(value):
    """Normalize systemctl's human time spans on both manager versions."""
    if value == 'infinity':
        return float('inf')
    units = {'us': .000001, 'ms': .001, 's': 1, 'min': 60, 'h': 3600}
    assert re.fullmatch(r'\s*(?:\d+(?:\.\d+)?(?:us|ms|min|s|h)\s*)+', value), 'invalid effective duration'
    parts = re.findall(r'(\d+(?:\.\d+)?)(us|ms|min|s|h)', value)
    if not parts:
        raise ValueError('missing effective duration')
    return sum(float(n) * units[u] for n, u in parts)


def render(binary, config, envfile, *, watchdog=120, stop=75, canonical=False):
    text = (ROOT/'scripts/bundle/file-mover.service.in').read_text()
    text = text.replace('@SERVICE_USER@', 'mover').replace('@SERVICE_GROUP@', 'mover')
    text = text.replace('ExecStart=@INSTALL_ROOT@/bin/file-mover @CONFIG_PATH@', f'ExecStart={binary} {config}')
    text = text.replace('UMask=0077', f'UMask=0077\nRootDirectory=/sles\nEnvironmentFile={envfile}')
    text = text.replace('WatchdogSec=120', f'WatchdogSec={watchdog}').replace('TimeoutStopSec=75', f'TimeoutStopSec={stop}')
    if canonical:
        text = text.replace('StartLimitInterval=300\nStartLimitBurst=3\nStartLimitAction=none\n', '')
        text = text.replace('[Unit]\n', '[Unit]\nStartLimitIntervalSec=300\nStartLimitBurst=3\nStartLimitAction=none\n')
    assert '@' not in text
    return text


def effective(p, watchdog=120, stop=75):
    for k, v in {'Type': 'notify', 'NotifyAccess': 'main', 'Restart': 'on-failure',
                 'StartLimitBurst': '3', 'StartLimitAction': 'none', 'LimitCORE': '0',
                 'KillMode': 'control-group', 'SendSIGKILL': 'no'}.items():
        assert p.get(k) == v, (k, p)
    for k, seconds in [('WatchdogUSec', watchdog), ('RestartUSec', 5), ('TimeoutStopUSec', stop)]:
        assert duration(p[k]) == seconds, (k, p)
    assert duration(p['TimeoutStartUSec']) == float('inf'), p
    interval = p.get('StartLimitIntervalUSec') or p.get('StartLimitInterval')
    assert duration(interval) == 300, p


def receipts(journal):
    # Manager debug logs include the accepted datagram fields; don't invent
    # receipts from stdout Ready, /healthz or ActiveState alone.
    return [line for line in journal.splitlines()
            if 'Got notification message from PID' in line]


def exercise(Case, host, execute, spawn, popen, output, client, report, nfs_lab=None, copy=None, stdin_exec=None, core_prepare=None, core_check=None):
    assert nfs_lab is None
    from systemd_history import exercise as history
    from nfs_both import before, recovered

    def ctl(command, check=True):
        return host('systemctl ' + command, check=check, timeout=180)

    def props(unit):
        return dict(line.split('=', 1) for line in ctl(f'show {unit} --property={PROPERTIES}').stdout.splitlines() if '=' in line)

    def journal(unit):
        return host(f'journalctl -b --no-pager -o short-monotonic _SYSTEMD_UNIT={unit} + UNIT={unit} + SYSLOG_IDENTIFIER={unit}', timeout=60).stdout

    level = host('systemd-analyze set-log-level debug', check=False)
    if level.returncode:
        level = host('systemd-analyze log-level debug', check=False)
    assert level.returncode == 0, 'manager debug notification receipts unavailable'
    report['manager_debug_capture'] = True
    report['candidate_sha256'] = report['driver_sha256']['bundle/file-mover.service.in']

    def install(c, *, pause=None, watchdog=120, stop=75, config=None):
        env = f'/run/{c.unit}.env'
        environment = '' if pause is None else f'FILE_MOVER_QUALIFICATION_PAUSE={pause}\nFILE_MOVER_QUALIFICATION_RENDEZVOUS={c.rendezvous}\n'
        host(f"umask 077; cat >{env} <<'ENV'\n{environment}ENV")
        text = render(c.binary, config or c.config_path, env, watchdog=watchdog, stop=stop)
        text = text.replace('Description=Background File Mover (Rust prototype)', f'Description={c.unit}')
        text = text.replace('StandardError=journal', f'StandardError=journal\nSyslogIdentifier={c.unit}')
        (output/c.unit).write_text(text)
        host(f"cat >/etc/systemd/system/{c.unit} <<'UNIT'\n{text}UNIT")
        ctl('daemon-reload')
        verification = host(f'systemd-analyze verify /etc/systemd/system/{c.unit}', check=False)
        c.result['parser'] = dict(exit_code=verification.returncode, stdout=verification.stdout, stderr=verification.stderr)
        assert verification.returncode == 0
        assert not re.search(r'unknown|ignoring.*(startlimit|watchdog)|failed to parse', verification.stderr, re.I), verification.stderr
        p = props(c.unit)
        effective(p, watchdog, stop)
        c.result['effective'] = p
        if report['manager_profile'] == 'modern':
            other = c.unit.replace('.service', '-canonical.service')
            canonical = render(c.binary, c.config_path, env, canonical=True)
            host(f"cat >/etc/systemd/system/{other} <<'UNIT'\n{canonical}UNIT")
            ctl('daemon-reload')
            verify = host(f'systemd-analyze verify /etc/systemd/system/{other}', check=False)
            assert verify.returncode == 0
            comparison = props(other)
            effective(comparison)
            c.result['canonical_unit_comparison'] = dict(effective=comparison, parser=verify.stderr)
            # Never start the canonical comparison unit.

    def wait(c, predicate, budget=30):
        end = time.monotonic() + budget
        while True:
            p = props(c.unit)
            if predicate(p):
                return p
            assert time.monotonic() < end, (p, journal(c.unit)[-16000:])
            time.sleep(.2)

    def start(c, **options):
        install(c, **options)
        ctl(f'start --no-block {c.unit}')
        p = wait(c, lambda p: (p['ActiveState'] == 'active' and p['SubState'] == 'running') or p['ActiveState'] == 'failed', budget=1200)
        assert p['ActiveState'] == 'active' and p['MainPID'] != '0', p
        execute(f"printf '%s' {p['MainPID']} >{c.marker}", '1000:1000')
        assert c.request('GET', '/healthz')[0] == 200
        assert any('READY=1' in r for r in receipts(journal(c.unit))), 'no manager READY receipt'
        status = execute(f'cat /proc/{p["MainPID"]}/status', '1000:1000').stdout
        fields = dict(line.split(':', 1) for line in status.splitlines() if ':' in line)
        assert fields['Uid'].split() == ['1000']*4 and fields['Gid'].split() == ['1000']*4
        assert all(int(fields[k].strip(), 16) == 0 for k in ('CapInh', 'CapPrm', 'CapEff'))
        assert fields['NoNewPrivs'].strip() == '1'
        mapped = execute(f'grep libc-2.22.so /proc/{p["MainPID"]}/maps', '1000:1000').stdout
        assert mapped
        c.result.setdefault('service_identity', []).append(dict(pid=p['MainPID'], uid=1000, gid=1000,
                                                               capabilities=0, no_new_privileges=True, libc_maps=mapped))
        return p['MainPID']

    def stop(c):
        ctl(f'stop {c.unit}')
        p = wait(c, lambda p: p['MainPID'] == '0')
        assert p['ExecMainStatus'] == '0', p
        assert any('STOPPING=1' in r for r in receipts(journal(c.unit))), 'no manager STOPPING receipt'
        local = execute(f'{c.binary} --status {c.config_path}', '1000:1000')
        ownership = json.loads(local.stdout)
        assert ownership['phase'] == 'NoActiveOwner', ownership
        c.result.setdefault('closed_ownership', []).append(ownership)
        return p

    def stable(c, pid, seconds, request=False):
        end = time.monotonic() + seconds
        samples = []
        while time.monotonic() < end:
            p = props(c.unit)
            assert p['MainPID'] == pid and p['ActiveState'] == 'active', p
            sample = dict(seconds=time.monotonic(), properties=p)
            if request:
                began = time.monotonic()
                assert c.request('GET', '/api/v2/jobs/1')[0] == 200
                sample['status_seconds'] = time.monotonic()-began
                assert c.request('GET', '/healthz')[0] == 200
            samples.append(sample)
            time.sleep(1)
        r = receipts(journal(c.unit))
        assert sum('WATCHDOG=1' in line for line in r) >= 3, r
        assert not any('Critical loop progress stale' in line for line in r), r
        c.result['stable_samples'] = samples

    def pre_ready(c):
        bad = dict(c.config, source_root=c.base+'/absent-source')
        path = c.base+'/bad.json'
        execute(f"cat >{path} <<'JSON'\n{json.dumps(bad)}\nJSON", '1000:1000')
        install(c, config=path)
        ctl(f'start --no-block {c.unit}')
        p = wait(c, lambda p: p['ExecMainStatus'] == '1')
        ctl(f'stop {c.unit}', check=False)  # Retire scheduled restart of failed start.
        r = receipts(journal(c.unit))
        assert not any('READY=1' in x for x in r), r
        failure = [x for x in r if 'STOPPING=1' in x]
        assert len(failure) == 1 and 'Stopping after service failure' in failure[0], r
        c.result['failure'] = p
        # Also stop while the real source bootstrap has not reached READY.
        ctl(f'reset-failed {c.unit}')
        install(c, pause='enrollment_read')
        ctl(f'start --no-block {c.unit}')
        end = time.monotonic()+20
        while execute(f'test -f {c.rendezvous}/ready', '1000:1000', check=False).returncode:
            assert time.monotonic()<end
            time.sleep(.1)
        old = props(c.unit)['MainPID']
        ctl(f'stop --no-block {c.unit}')
        execute(f': >{c.rendezvous}/go', '1000:1000')
        p = wait(c, lambda p: p['MainPID'] == '0')
        assert p['ExecMainStatus'] == '0', p
        assert not any('READY=1' in x for x in receipts(journal(c.unit))), 'READY after pre-ready stop'
        c.result['pre_ready_stop_pid'] = old

    def stop_restart(c):
        pid = start(c)
        c.recover(restart=False)
        c.verify()
        # A real guard-invalid error stop, not kill -9 disguised as exit 1.
        execute(f'mv {c.base}/state/instance.lock {c.base}/state/instance.lock.saved', '1000:1000')
        failed = wait(c, lambda p: p['MainPID'] == '0' and p['ExecMainStatus'] == '1', budget=30)
        c.result['error_stop'] = failed
        # Preserve the exact original lock object; never unlink/recreate a lock.
        execute(f'mv {c.base}/state/instance.lock.saved {c.base}/state/instance.lock', '1000:1000')
        new = wait(c, lambda p: p['MainPID'] not in ('0', pid) and p['ActiveState'] == 'active')['MainPID']
        c.result['restart_pid'] = new
        c.verify()
        stopped = stop(c)
        time.sleep(6)
        assert props(c.unit)['MainPID'] == '0'
        c.result['clean_stop'] = stopped

    def watchdog_recovery(c):
        # Short manager interval is a declared fixture override, not a changed
        # candidate/API deadline. The full 120-second profile runs in live/load.
        pid = start(c, pause='copy_chunk', watchdog=8)
        assert c.request('POST', '/api/v2/jobs', c.body)[0] == 202
        c.await_pause()
        before(c, execute)
        worker = c.worker
        old_epoch = execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout
        host(f': >/run/{c.unit}.env') # Next start must not pause again.
        core_context = core_prepare([pid, worker])
        c.signal(pid, 'STOP') # Whole-coordinator hang, including notifier.
        failure = wait(c, lambda p: p['Result'] == 'watchdog', budget=30)
        c.result['watchdog_failure'] = failure
        # A stopped process can have SIGABRT pending. Resume only the exact owned
        # fixture PID so the already-requested abort can finish; no replacement
        # is authorized by this release. Workers were not separately SIGSTOPed.
        if c.state(pid) in ('T', 't'):
            c.signal(pid, 'CONT')
        abort = wait(c, lambda p: p['MainPID'] == '0' and p['ExecMainStatus'] == '6' and p['ExecMainCode'] in ('2', '3'), budget=15)
        c.result['watchdog_abort'] = abort
        c.await_exit(pid)
        c.await_exit(worker)
        core_check(core_context, c.result)
        new = wait(c, lambda p: p['MainPID'] not in ('0', pid) and p['ActiveState'] == 'active', budget=45)['MainPID']
        c.result['old_main_exit'] = c.state(pid)
        c.result['old_worker_exit'] = c.state(worker)
        assert c.state(pid) in ('', 'Z') and c.state(worker) in ('', 'Z')
        assert execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout != old_epoch
        c.worker = None
        execute(f"printf 'next recording' >{c.source}/current/nested/data.bin", '1000:1000')
        c.recover(restart=False)
        assert c.result['recovered_status']['details']['files'][0]['attempt'] == 2
        c.verify(); recovered(c, execute)
        c.result['restart_pid'] = new
        stop(c)

    def live_child(c):
        pid = start(c, pause='copy_chunk')
        assert c.request('POST', '/api/v2/jobs', c.body)[0] == 202
        c.await_pause()
        c.signal(c.worker, 'STOP')
        stable(c, pid, 150, request=True)
        assert any('Supervised operation pending; supervisor live' in r for r in receipts(journal(c.unit)))
        execute(f': >{c.rendezvous}/go', '1000:1000')
        c.signal(c.worker, 'CONT'); c.worker = None
        c.recover(restart=False); c.verify(); stop(c)

    def rate_limit(c):
        bad = dict(c.config, source_root=c.base+'/absent-source')
        path = c.base+'/bad.json'
        execute(f"cat >{path} <<'JSON'\n{json.dumps(bad)}\nJSON", '1000:1000')
        install(c, config=path)
        ctl(f'start --no-block {c.unit}')
        p = wait(c, lambda p: p['MainPID'] == '0' and p['ActiveState'] == 'failed'
                 and 'repeated too quickly' in journal(c.unit), budget=60)
        text = journal(c.unit)
        failures = [r for r in receipts(text) if 'Stopping after service failure' in r]
        assert len(failures) == 3, (p, failures)
        time.sleep(6)
        assert len([r for r in receipts(journal(c.unit)) if 'Stopping after service failure' in r]) == 3
        c.result['start_limit'] = p
        # Remove cause; operator reset, then same original state can start.
        install(c); ctl(f'reset-failed {c.unit}')
        ctl(f'start --no-block {c.unit}')
        wait(c, lambda p: p['ActiveState'] == 'active')
        stop(c)

    def load(c):
        from concurrent.futures import ThreadPoolExecutor
        import copy as shallow
        pid = start(c)
        c.recover(restart=False); c.verify()
        end = time.monotonic()+150
        def sender(index):
            caller = shallow.copy(c)
            caller.label += f'-sender-{index}'
            caller.counter = 0
            counts = {'accepted': 0, 'service_busy': 0, 'handoff_pending': 0, 'rate_limited': 0}
            while time.monotonic()<end:
                code, body = caller.request('POST', '/api/v2/jobs', c.body)
                if code == 202:
                    assert body['job_id'] == '1' and body['source_paths_released']
                    counts['accepted'] += 1
                else:
                    assert (code == 503 and body['error'] in ('service_busy', 'handoff_pending')) or (code == 429 and body['error'] == 'rate_limited'), (code, body)
                    counts[body['error']] += 1
                    time.sleep(.03)
            return counts
        latencies = []
        with ThreadPoolExecutor(max_workers=6) as workers:
            futures = [workers.submit(sender, i) for i in range(6)]
            while time.monotonic()<end:
                began = time.monotonic()
                assert c.request('GET', '/api/v2/jobs/1')[0] == 200
                latencies.append(time.monotonic()-began)
                assert c.request('GET', '/healthz')[0] == 200
                assert props(c.unit)['MainPID'] == pid
                time.sleep(1)
            c.result['load_senders'] = [f.result() for f in futures]
        c.result['status_latency_seconds'] = latencies
        stable(c, pid, 1)
        stop(c)

    def incomplete(c):
        pid = start(c, pause='shutdown_drain', stop=8)
        controller = execute(f'{c.binary} --stop {c.config_path}', '1000:1000', check=False)
        value = json.loads(controller.stdout)
        assert controller.returncode == 2 and value['phase'] == 'ShutdownIncomplete'
        ctl(f'stop --no-block {c.unit}')
        time.sleep(9)
        assert c.state(pid) not in ('', 'Z')
        held = execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout
        ctl(f'start --no-block {c.unit}', check=False)
        time.sleep(2)
        assert c.state(pid) not in ('', 'Z')
        assert execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout == held
        c.result['incomplete_stop'] = dict(application=value, manager=props(c.unit))
        execute(f': >{c.rendezvous}/go', '1000:1000')
        c.await_exit(pid)

    handlers = {'pre-ready': pre_ready, 'stop-restart': stop_restart, 'watchdog-recovery': watchdog_recovery,
                'live-child': live_child, 'rate-limit': rate_limit, 'load': load, 'incomplete-stop': incomplete}
    for production in (False, True):
        for profile in ('debug', 'release'):
            for kind in KINDS:
                if production and kind in ('pre-ready', 'watchdog-recovery', 'live-child', 'incomplete-stop'):
                    report.setdefault('not_run', []).append(dict(case=kind, profile=profile, production=True,
                        reason='fault requires qualification artifact; exercised in both qualification profiles, never count production no-op as PASS'))
                    continue
                c = None
                try:
                    c = Case(profile, 'copy_chunk', production=production, local_only=True,
                             shutdown=kind == 'incomplete-stop', shutdown_wait=2 if kind == 'incomplete-stop' else None,
                             suffix=f'-notify-{kind}')
                    c.unit = f'fm-notify-{len(report["cases"])}.service'
                    c.result['case'] = kind
                    c.result['evidence_label'] = 'pinned-manager-profile qualification candidate; NOT a deployment approval'
                    if kind == 'large-history':
                        history(c, host, execute, output, client, install=install, ctl=ctl,
                                props=props, start=start, stop=stop, journal=journal, receipts=receipts,
                                copy=copy, stdin_exec=stdin_exec)
                    else:
                        handlers[kind](c)
                        c.result['passed'] = True
                except Exception as error:
                    result = c.result if c else dict(case=kind, profile=profile, production=production, passed=False)
                    result.update(error=f'{type(error).__name__}: {error}', traceback=traceback.format_exc())
                finally:
                    if c:
                        try:
                            if report.get('retain_core_evidence'):
                                raise RuntimeError('cleanup deliberately skipped to preserve VM coredump evidence and owned container')
                            execute(f': >{c.rendezvous}/go', '1000:1000', check=False)
                            if c.worker:
                                c.signal(c.worker, 'CONT')
                            if not c.result.get('not_applicable'):
                                pid = props(c.unit).get('MainPID', '0')
                                if pid != '0':
                                    c.signal(pid, 'CONT')
                                ctl(f'stop {c.unit}', check=False)
                                c.result['final_manager'] = props(c.unit)
                                text = journal(c.unit)
                                c.result['notify_receipts'] = receipts(text)
                                (output/(c.unit+'.journal')).write_text(text)
                                c.result['journal_file'] = c.unit+'.journal'
                            c.cleanup()
                        except Exception as error:
                            c.result.update(passed=False, cleanup_error=str(error))
                        report['cases'].append(c.result)
                    else:
                        report['cases'].append(result)
                    (output/'cases-progress.json').write_text(json.dumps(report['cases'], indent=2)+'\n')
                if report.get('retain_core_evidence'):
                    raise RuntimeError('matrix stopped; VM core evidence and owned resources retained')
