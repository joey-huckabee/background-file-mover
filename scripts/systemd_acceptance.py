"""Common real-manager notify/watchdog matrix; no host service installation.

Uses the existing disposable SLES Case and the existing approved 228 bootstrap.
Every case retains manager receipts/properties; an evidence gap cannot pass.
"""
import json
from pathlib import Path
import re
import shlex
import time
import traceback
import uuid

ROOT = Path(__file__).resolve().parents[1]
PROPERTIES = ('Type,NotifyAccess,WatchdogUSec,WatchdogTimestampMonotonic,Restart,RestartUSec,RestartPreventExitStatus,'
              'StartLimitInterval,StartLimitIntervalUSec,StartLimitBurst,StartLimitAction,'
              'TimeoutStartUSec,TimeoutStopUSec,TimeoutStartFailureMode,TimeoutStopFailureMode,TimeoutAbortUSec,'
              'WatchdogSignal,FinalKillSignal,LimitCORE,KillMode,SendSIGKILL,'
              'ActiveState,SubState,MainPID,ExecMainCode,ExecMainStatus,Result,NRestarts,StatusText,'
              'User,Group,RootDirectory,CapabilityBoundingSet,NoNewPrivileges,UMask,'
              'StateChangeTimestampMonotonic,ExecMainStartTimestampMonotonic,ExecMainExitTimestampMonotonic')
KINDS = ('pre-ready', 'stop-restart', 'watchdog-recovery', 'crash-claim', 'crash-publish', 'crash-publish-receipt',
         'critical-claim', 'critical-writer', 'live-child', 'rate-limit', 'long-window',
         'load', 'transfer-compare', 'incomplete-stop', 'incomplete-stop-manager', 'incomplete-stop-error', 'large-history')
FAULTS = {'pre-ready', 'watchdog-recovery', 'crash-claim', 'crash-publish', 'crash-publish-receipt',
          'critical-claim', 'critical-writer', 'live-child', 'incomplete-stop', 'incomplete-stop-manager', 'incomplete-stop-error'}
ABORT_KINDS = frozenset({'watchdog-recovery', 'crash-claim', 'crash-publish',
                         'crash-publish-receipt', 'critical-claim', 'critical-writer'})
ABORT_EXCLUSION_REASON = ('user decision 2026-12-01: crash collector unverifiable on shared WSL2 kernel; '
                          'deferred to non-WSL target')


def excluded_abort(kind, exclude):
    return exclude and kind in ABORT_KINDS


PENDING_COVERAGE = [
    dict(id='SD-GAP-TLS-ADMIN-SUITES', status='unapproved gap',
         reason='Existing Rust TLS/admin suites own/start their daemons; no adapter targets an externally managed unit with NotifyAccess=main. Requires a reviewed fixture lifecycle adapter. History HTTPS checks are not the full suites.'),
]


def require_coverage_complete(report):
    if report.get('unapproved_coverage_gaps'):
        raise RuntimeError('mandatory acceptance gaps remain unapproved; see unapproved_coverage_gaps; no qualification claimed')


def clean_exit_evidence(text, unit, pid):
    """Full unit journal ties an otherwise PID-less main exit to its Forked PID."""
    active = None
    found = []
    outcomes = []
    for line in text.splitlines():
        match = re.search(r'\bsystemd\[1\]: '+re.escape(unit)+r': (.*)$', line)
        if not match:
            continue
        message = match[1]
        fork = re.search(r'\bForked .* as ([1-9][0-9]*)(?:[ .].*)?$', message)
        if fork:
            active = fork[1]
        if active == str(pid):
            failure = re.match(r"Failed with result '([a-z-]+)'\.", message)
            if failure:
                outcomes.append(dict(result=failure[1], line=line))
            elif message == 'Deactivated successfully.' or re.fullmatch(r'Changed [a-z-]+ -> dead', message):
                outcomes.append(dict(result='success', line=line))
        ended = re.match(r'Main process exited, code=([a-z]+), status=([0-9]+)/', message)
        if ended and active == str(pid):
            found.append(dict(code=ended[1], status=int(ended[2]), line=line))
        child = re.match(r'Child ([1-9][0-9]*) .* died \(code=([a-z]+), status=([0-9]+)/', message)
        if child and child[1] == str(pid):
            found.append(dict(code=child[2], status=int(child[3]), line=line))
    assert found, f'missing PID-scoped clean exit journal evidence: pid={pid}'
    assert all(e['code'] == 'exited' and e['status'] == 0 for e in found), f'non-clean exit for pid={pid}: {found}'
    assert outcomes, f'missing PID-scoped manager result journal evidence: pid={pid}'
    failures = [e for e in outcomes if e['result'] != 'success']
    results = {e['result'] for e in failures}
    assert len(results) <= 1, f'conflicting manager results for pid={pid}: {outcomes}'
    # A later transition to dead (collection/stop job) must not erase protocol.
    result = next(iter(results)) if results else 'success'
    return dict(pid=str(pid), code='exited', status=0, result=result,
                evidence=found, result_evidence=outcomes)


def invocation_forks(text):
    return [line for line in text.splitlines() if re.search(r'\bForked .* as [1-9][0-9]*(?:[ .].*)?$', line)]


def startup_health(c, execute):
    if c.config.get('native_ingress') or c.config.get('protected_ingress'):
        # Producer-only native/protected routes intentionally forbid /healthz.
        response = execute(f'{c.binary} --status {c.config_path}', '1000:1000', check=False)
        return response.returncode == 0 and json.loads(response.stdout)['phase'] == 'Running'
    return c.request('GET', '/healthz')[0] == 200


def stopped_invocation_unchanged(before, after, *, proof):
    assert proof and proof.get('result') in ('success', 'protocol'), 'clean PID manager-result journal proof required'
    assert proof and proof.get('code') == 'exited' and proof.get('status') == 0, 'clean PID journal proof required'
    collected = []
    for snapshot in (before, after):
        assert snapshot['MainPID'] == '0' and snapshot['ExecMainStatus'] == '0', f'clean stop contradicted: {snapshot}'
        reset = snapshot.get('ExecMainCode') == '0' and snapshot.get('ExecMainStartTimestampMonotonic') == '0'
        collected.append(reset)
        if reset:
            assert snapshot['Result'] == 'success', f'collected unit has unexpected reset result: {snapshot}'
        else:
            assert snapshot['ExecMainCode'] == '1' and snapshot['Result'] == proof['result'], f'retained exit contradicts journal: {snapshot}'
    if not any(collected):
        for field in ('NRestarts','ExecMainStartTimestampMonotonic','Result'):
            assert before.get(field) == after.get(field), f'clean exit restarted/changed {field}: before={before} after={after}'
        assert before.get('ExecMainStartTimestampMonotonic') not in (None,'0'), 'missing original invocation start timestamp'
    # The caller ALWAYS checks the PID-bound Forked journal across the window.
    # Collection can reset NRestarts/timestamps/Result on either manager.


def pre_ready_clean_result(snapshot, *, modern, operator, proof):
    assert proof and proof.get('code') == 'exited' and proof.get('status') == 0, 'clean PID journal proof required'
    expected = 'protocol' if modern and operator else 'success'
    assert proof.get('result') == expected, f'expected PID-scoped pre-READY journal result {expected}: {proof}'
    stopped_invocation_unchanged(snapshot, snapshot, proof=proof)
    return dict(result=proof['result'], process_exit=0, source='PID-scoped manager journal',
                raw_properties=snapshot,
                scope='manager protocol classification does not authorize a restart after clean exit0')


def startup_error_restarts(text, unit):
    events=receipt_events(text)
    pids=list(dict.fromkeys(e['pid'] for e in events if 'STATUS=Stopping after service failure' in e['fields']))
    assert len(pids) >= 2, 'pre-READY exit1 did not restart into a second failed invocation'
    exits={pid: [] for pid in pids}
    forks={pid: [] for pid in pids}
    active=None
    for line in text.splitlines():
        match=re.search(r'\bsystemd\[1\]: '+re.escape(unit)+r': (.*)$',line)
        if not match: continue
        message=match[1]
        fork=re.search(r'\bForked .* as ([1-9][0-9]*)(?:[ .].*)?$',message)
        stamp=re.match(r'^\[\s*([0-9]+(?:\.[0-9]+)?)\]',line)
        if fork:
            active=fork[1]
            if active in forks:
                assert stamp, 'fork lacks manager monotonic timestamp'
                forks[active].append(dict(seconds=float(stamp[1]),line=line))
        ended=re.match(r'Main process exited, code=([a-z]+), status=([0-9]+)/',message)
        if ended and active in exits:
            assert stamp, 'exit lacks manager monotonic timestamp'
            exits[active].append(dict(code=ended[1], status=int(ended[2]), seconds=float(stamp[1]),line=line))
    for pid in pids:
        lifecycle_receipts(text,pid,ready=False,failed=True)
        assert len(forks[pid]) == 1, f'pre-READY invocation lacks exact fork evidence: pid={pid}'
        assert len(exits[pid]) == 1 and exits[pid][0]['code'] == 'exited' and exits[pid][0]['status'] == 1, f'pre-READY invocation lacks exact exit1 evidence: pid={pid}'
    starts=[next(e for e in events if e['pid']==pid and 'STOPPING=1' in e['fields']) for pid in pids]
    times=[e['manager_monotonic_seconds'] for e in starts]
    assert all(t is not None for t in times), 'missing failure notification timestamps'
    intervals=[dict(exited_pid=old,next_pid=new,exit=exits[old][0],fork=forks[new][0],
                    seconds=forks[new][0]['seconds']-exits[old][0]['seconds'])
               for old,new in zip(pids,pids[1:])]
    assert all(i['seconds'] >= 5 for i in intervals), f'pre-READY exit-to-fork restart preceded RestartSec=5: {intervals}'
    return dict(pids=pids, exits=exits, forks=forks, restart_intervals=intervals, failure_notification_monotonic_seconds=times,
                proof='distinct pre-READY exit1 invocations restarted with unchanged RestartSec=5')


def filter_unit_journal(text, unit):
    assert re.fullmatch(r'fm-notify-[0-9]+\.service', unit), 'unexpected fixture unit'
    # v228 debug notifications need not carry structured UNIT metadata. Read
    # manager PID1 plus app records, then select the exact textual unit token.
    token = re.compile(r'(?<![A-Za-z0-9_.@-])'+re.escape(unit)+r'(?![A-Za-z0-9_.@-])')
    return '\n'.join(line for line in text.splitlines() if token.search(line))+'\n'


def selected_profiles(report):
    profiles = report.get('profiles', ['debug', 'release'])
    assert profiles in (['debug'], ['release'], ['debug','release']), 'invalid profile selection'
    return profiles


def request_client(c, index, execute):
    """Each concurrent client owns both its local and remote request namespace."""
    import copy
    assert isinstance(index, int) and 0 <= index < 8, 'invalid fixture client index'
    caller = copy.copy(c)
    caller.label += f'-sender-{index}'
    caller.counter = 0
    caller.base = c.base+f'/client-{index}'
    execute(f'mkdir {caller.base}; chmod 700 {caller.base}', '1000:1000')
    return caller


def assert_process_held(c, pid, label):
    state = c.state(pid)
    assert state not in ('', 'Z'), f'{label}: expected live coordinator PID {pid}; proc state={state!r}'


def matrix_status(report):
    if report.get('acceptance_suite') == 'tls-admin':
        from systemd_tls_admin import check_operations
        expected = {('tls-admin',p,b) for p in selected_profiles(report) for b in (False,True)}
        actual = [(c['case'],c['profile'],c['production']) for c in report['cases']]
        assert len(actual)==len(expected) and set(actual)==expected, 'TLS/admin matrix coverage differs'
        assert not report.get('not_run'), 'TLS/admin subset cannot skip required checks'
        for case in report['cases']:
            assert case['passed'], 'TLS/admin manager case failed'
            check_operations(case['tls_admin_operations'])
        report['acceptance_evidence'] = False
        report['coverage_observations'] = [dict(id='SD-TLS-ADMIN-SUBSET',
            status='subset-observed',
            manager=report['manager_profile'],profiles=selected_profiles(report),
            limitation='TLS1.2/native HTTPS/admin-auth integration subset, not all ordinary Rust TLS fault tests or full systemd qualification')]
        gaps = report.setdefault('unapproved_coverage_gaps', [])
        if not any(gap['id'] == 'SD-GAP-TLS-ADMIN-SUITES' for gap in gaps):
            gaps.append(dict(PENDING_COVERAGE[0]))
        pending = ', '.join(gap['id'] for gap in gaps)
        return 'PARTIAL: SD-TLS-ADMIN-SUBSET observed; ' + pending + ' and full manager/watchdog qualification remain open'
    excluded = set(ABORT_KINDS) if report.get('exclude_watchdog_abort') else set()
    kinds = set(KINDS) - excluded
    expected = {(kind, profile, production) for production in (False, True)
                for profile in selected_profiles(report) for kind in kinds
                if not (production and kind in FAULTS)}
    actual = [(c['case'], c['profile'], c['production']) for c in report['cases']]
    assert len(actual) == len(expected) and set(actual) == expected, 'matrix case coverage differs'
    assert all(c['passed'] for c in report['cases']), 'ordinary matrix case failed'
    skipped = [r for r in report.get('not_run', []) if r.get('status') == 'not_run']
    wanted = {(k,p,b) for k in excluded for p in selected_profiles(report) for b in (False,True)}
    assert len(skipped) == len(wanted) and {(r['case'],r['profile'],r['production']) for r in skipped} == wanted, 'unexpected or missing not_run case'
    assert all(r['reason'] == ABORT_EXCLUSION_REASON for r in skipped)
    pending = ['watchdog abort'] if excluded else []
    pending.extend(gap['id'] for gap in report.get('unapproved_coverage_gaps', []))
    if selected_profiles(report) != ['debug','release']:
        pending.append('unselected artifact profile')
    if pending:
        report['acceptance_evidence'] = False
        return 'PARTIAL: ' + ' and '.join(pending) + ' unqualified'
    require_coverage_complete(report)
    return 'PASSED'


def duration(value, legacy=False):
    """Normalize systemctl's human time spans on both manager versions."""
    if value == '0':
        return 0
    if value == 'infinity':
        return float('inf')
    if legacy and value.isdigit():
        return int(value) / 1_000_000
    units = {'us': .000001, 'ms': .001, 's': 1, 'min': 60, 'h': 3600}
    assert re.fullmatch(r'\s*(?:\d+(?:\.\d+)?(?:us|ms|min|s|h)\s*)+', value), 'invalid effective duration'
    parts = re.findall(r'(\d+(?:\.\d+)?)(us|ms|min|s|h)', value)
    if not parts:
        raise ValueError('missing effective duration')
    return sum(float(n) * units[u] for n, u in parts)


def render(binary, config, envfile, *, watchdog=120, stop=75, canonical=False, pre_mounted_root=False):
    text = (ROOT/'scripts/bundle/file-mover.service.in').read_text(encoding='utf-8')
    text = text.replace('@SERVICE_USER@', 'mover').replace('@SERVICE_GROUP@', 'mover')
    text = text.replace('ExecStart=@INSTALL_ROOT@/bin/file-mover @CONFIG_PATH@', f'ExecStart={binary} {config}')
    text = text.replace('UMask=0077', f'UMask=0077\nRootDirectory=/sles\nEnvironmentFile={envfile}')
    text = text.replace('WatchdogSec=120', f'WatchdogSec={watchdog}').replace('TimeoutStopSec=75', f'TimeoutStopSec={stop}')
    if pre_mounted_root:
        # Modern RootDirectory defaults otherwise synthesize a subdirectory bind
        # root. The lab already mounted proc/dev/notify before unit installation.
        text = text.replace('RootDirectory=/sles\n', 'RootDirectory=/sles\nMountAPIVFS=no\nBindLogSockets=no\n')
    if canonical:
        text = text.replace('StartLimitInterval=300\nStartLimitBurst=3\nStartLimitAction=none\n', '')
        text = text.replace('[Unit]\n', '[Unit]\nStartLimitIntervalSec=300\nStartLimitBurst=3\nStartLimitAction=none\n')
    assert '@' not in text
    return text


def effective(p, watchdog=120, stop=75, legacy=False, notify=True, modern=False, running=False):
    for k, v in {'Type': 'notify' if notify else 'simple', 'NotifyAccess': 'main' if notify else 'none', 'Restart': 'on-failure',
                 'StartLimitBurst': '3', 'StartLimitAction': 'none', 'LimitCORE': '0',
                 'KillMode': 'control-group', 'SendSIGKILL': 'no'}.items():
        assert p.get(k) == v, (k, p)
    assert p.get('CapabilityBoundingSet') == ('0' if legacy else ''), ('CapabilityBoundingSet', p)
    # v262+ exposes saved/overridden runtime state, initially infinity. The
    # configured unit text is checked on install; enforce exact runtime value
    # once Running. Never accept infinity for a running enabled watchdog.
    if modern and not running:
        assert p.get('ActiveState') in ('inactive', 'failed'), p
        # After a previous exit it can also expose that run's saved value,
        # even when the installed unit was just changed. This is not the
        # configured-property check and is never accepted as runtime proof.
        duration(p['WatchdogUSec'])
    else:
        assert duration(p['WatchdogUSec'], legacy) == watchdog, ('WatchdogUSec', p)
    for k, seconds in [('RestartUSec', 5), ('TimeoutStopUSec', stop)]:
        assert duration(p[k], legacy) == seconds, (k, p)
    assert p['TimeoutStartUSec'] == 'infinity' or (legacy and p['TimeoutStartUSec'] == '0'), p
    interval = p.get('StartLimitIntervalUSec') or p.get('StartLimitInterval')
    assert duration(interval, legacy) == 300, p


def receipt_events(journal, pid=None):
    events = []
    statuses = {'Ready', 'Stopping', 'Stopping after service failure',
                'Critical loop progress stale', 'Supervised operation pending; supervisor live'}
    for line in journal.splitlines():
        if 'Got notification message from PID' not in line:
            continue
        match = re.search(r'Got notification message from PID ([1-9][0-9]*)(?: \((.*)\)|: (.*))$', line)
        assert match, 'unparsed manager receipt'
        fields = (match[2] if match[2] is not None else match[3]).split(', ')
        assert len(fields) == len(set(f.split('=', 1)[0] for f in fields)), 'duplicate notify field'
        assert all(f in ('READY=1', 'STOPPING=1', 'WATCHDOG=1')
                   or (f.startswith('STATUS=') and f[7:] in statuses) for f in fields), 'unapproved notification field'
        stamp = re.search(r'^\[\s*([0-9]+(?:\.[0-9]+)?)\]', line)
        event = dict(pid=match[1], fields=fields, manager_monotonic_seconds=float(stamp[1]) if stamp else None, line=line)
        if pid is None or event['pid'] == str(pid):
            events.append(event)
    return events


def receipts(journal, pid=None):
    return [e['line'] for e in receipt_events(journal, pid)]


def lifecycle_receipts(text, pid=None, *, ready=True, stopping=True, failed=False):
    events = receipt_events(text, pid)
    if pid is None:
        assert len({e['pid'] for e in events}) == 1, 'ambiguous action process'
    rs = [i for i, e in enumerate(events) if 'READY=1' in e['fields']]
    ss = [i for i, e in enumerate(events) if 'STOPPING=1' in e['fields']]
    assert len(rs) == int(ready), 'missing/duplicate/unexpected READY for action PID'
    assert len(ss) == int(stopping), f'missing/duplicate/unexpected STOPPING: pid={pid} expected={int(stopping)} found={len(ss)} captured_events={events}'
    if rs and ss:
        assert rs[0] < ss[0], 'STOPPING preceded READY'
    if ss:
        status = 'Stopping after service failure' if failed else 'Stopping'
        assert 'STATUS='+status in events[ss[0]]['fields'], 'incorrect stop STATUS'
        assert not any('WATCHDOG=1' in e['fields'] for e in events[ss[0]+1:]), 'heartbeat after STOPPING'
    return events


def capture_lifecycle(read, pid=None, *, timeout=5, **expected):
    """Wait only for journal visibility; exact count/order assertions stay strict."""
    end = time.monotonic()+timeout
    while True:
        text = read()
        try:
            return lifecycle_receipts(text, pid, **expected)
        except AssertionError:
            if time.monotonic() >= end:
                raise
            time.sleep(.1)


def watchdog_outcome(text, unit, pid, watchdog=8):
    """Durable manager evidence for one invocation, not transient show state.

    Read the target unit's boot journal, including its recorded main fork.
    Fork messages delimit invocations; another process's timeout/exit/restart
    can never satisfy this PID's proof. The action cursor is retained separately.
    """
    active = None
    events = {}
    for line in text.splitlines():
        match = re.search(r'\bsystemd\[1\]: '+re.escape(unit)+r': (.*)$', line)
        if not match:
            continue
        message = match[1]
        fork = re.search(r'\bForked .* as ([1-9][0-9]*)(?:[ .].*)?$', message)
        if fork:
            active = fork[1]
        if active != str(pid):
            continue
        kind = None
        timeout = re.fullmatch(r'Watchdog timeout \(limit (.+)\)!', message)
        exit_message = re.fullmatch(r'Main process exited, code=(dumped|killed), status=6/(ABRT|IOT)', message)
        if timeout:
            assert duration(timeout[1]) == watchdog, 'manager watchdog limit differs'
            kind = 'timeout'
        elif exit_message:
            kind = 'exit'
        elif message == "Failed with result 'watchdog'.":
            kind = 'result'
        elif re.fullmatch(r'Changed [a-z-]+ -> auto-restart', message):
            kind = 'eligible'
        if kind:
            assert kind not in events, 'duplicate watchdog outcome for action PID'
            stamp = re.match(r'^\[\s*([0-9]+(?:\.[0-9]+)?)\]', line)
            assert stamp, 'watchdog outcome lacks manager monotonic timestamp'
            events[kind] = dict(seconds=float(stamp[1]), line=line)
            if exit_message:
                events[kind].update(code=exit_message[1], signal=6)
    assert set(events) == {'timeout', 'exit', 'result', 'eligible'}, 'incomplete watchdog outcome for action PID'
    assert list(events) == ['timeout', 'exit', 'result', 'eligible'], 'watchdog outcome order changed'
    stamps = [event['seconds'] for event in events.values()]
    assert stamps == sorted(stamps), 'watchdog outcome timestamps out of order'
    return dict(basis='PID-scoped manager journal, not a systemctl property snapshot',
                pid=str(pid), result='watchdog', events=events,
                restart_eligible_monotonic_seconds=events['eligible']['seconds'])


def startup_timings(text, pid):
    found = {}
    for line in text.splitlines():
        if '['+str(pid)+']:' not in line:
            continue
        match = re.search(r'file-mover: lab_startup_timing (daemon_preflight|writer_full_validation|reader_pool_open)_us=([0-9]+)$', line)
        if match:
            assert match[1] not in found, 'duplicate startup phase timing'
            found[match[1]] = int(match[2]) / 1_000_000
    assert set(found) == {'daemon_preflight', 'writer_full_validation', 'reader_pool_open'}, 'separate startup timing records missing for main PID'
    return found


def exercise(Case, host, execute, spawn, popen, output, client, report, nfs_lab=None, copy=None, stdin_exec=None, core_prepare=None, core_check=None, checkpoint=None, no_core=None):
    assert nfs_lab is None
    from systemd_history import exercise as history
    from nfs_both import before, recovered

    def ctl(command, check=True):
        return host('systemctl ' + command, check=check, timeout=180)

    expected_settings = {}
    stop_policies = {}

    def props(unit):
        p = dict(line.split('=', 1) for line in ctl(f'show {unit} --property={PROPERTIES}').stdout.splitlines() if '=' in line)
        if unit in expected_settings and p.get('ActiveState') == 'active' and p.get('SubState') == 'running':
            effective(p, legacy=legacy, modern=report['manager_profile'] == 'modern',
                      running=True, **expected_settings[unit])
        return p

    def cursor():
        text = host('journalctl -b -n 1 --show-cursor --no-pager').stdout
        found = re.search(r'^-- cursor: (.+)$', text, re.M)
        assert found, 'journal action cursor unavailable'
        return found[1]

    def journal(unit, after=None):
        tail = '' if after is None else ' --after-cursor=' + shlex.quote(after)
        text = host(f'journalctl -b --no-pager -o short-monotonic{tail} _PID=1 + _SYSTEMD_UNIT={unit} + SYSLOG_IDENTIFIER={unit}', timeout=60).stdout
        return filter_unit_journal(text, unit)

    def check_lifecycle(c, pid=None, after=None, **expected):
        try:
            events = capture_lifecycle(lambda: journal(c.unit, after), pid, **expected)
            c.result.setdefault('lifecycle_actions', []).append(dict(pid=pid, after_cursor=after,
                expected=expected, events=events))
            return events
        except AssertionError:
            c.result.setdefault('lifecycle_failures', []).append(dict(pid=pid, after_cursor=after,
                expected=expected, unit_journal=journal(c.unit, after),
                manager_journal=host('journalctl -b --no-pager -o short-monotonic _PID=1' +
                    ('' if after is None else ' --after-cursor='+shlex.quote(after)), check=False).stdout))
            raise

    level = host('systemd-analyze set-log-level debug', check=False)
    if level.returncode:
        level = host('systemd-analyze log-level debug', check=False)
    assert level.returncode == 0, 'manager debug notification receipts unavailable'
    report['manager_debug_capture'] = True
    report['unapproved_coverage_gaps'] = PENDING_COVERAGE
    legacy = report['manager_profile'] == '228'
    report['candidate_sha256'] = report['driver_sha256']['bundle/file-mover.service.in']

    def install(c, *, pause=None, watchdog=120, stop=75, config=None, notify=True, reactor=False):
        env = f'/run/{c.unit}.env'
        environment = '' if pause is None else f'FILE_MOVER_QUALIFICATION_PAUSE={pause}\nFILE_MOVER_QUALIFICATION_RENDEZVOUS={c.rendezvous}\n'
        if notify:
            environment += 'FILE_MOVER_LAB_STARTUP_TIMINGS=1\n'
        if reactor:
            c.reactor_pause = c.base+'/reactor-pause'
            execute(f'mkdir {c.reactor_pause}; chmod 700 {c.reactor_pause}', '1000:1000')
            environment += f'FILE_MOVER_QUALIFICATION_REACTOR_RENDEZVOUS={c.reactor_pause}\n'
            c.result['qualification_rendezvous'] = dict(child=c.rendezvous, reactor=c.reactor_pause)
        host(f"umask 077; cat >{env} <<'ENV'\n{environment}ENV")
        pre_mounted_root = report['manager_profile'] == 'modern' and c.result.get('case') in ('large-history','tls-admin')
        text = render(c.binary, config or c.config_path, env, watchdog=watchdog, stop=stop, pre_mounted_root=pre_mounted_root)
        if not notify:
            text = text.replace('Type=notify', 'Type=simple').replace('NotifyAccess=main', 'NotifyAccess=none')
        c.notify = notify
        text = text.replace('Description=Background File Mover (Rust prototype)', f'Description={c.unit}')
        text = text.replace('StandardError=journal', f'StandardError=journal\nSyslogIdentifier={c.unit}')
        (output/c.unit).write_bytes(text.encode('utf-8'))
        host(f"cat >/etc/systemd/system/{c.unit} <<'UNIT'\n{text}UNIT")
        assert host(f'cat /etc/systemd/system/{c.unit}').stdout == text, 'installed unit differs'
        assert re.findall(r'^WatchdogSec=(.*)$', text, re.M) == [str(watchdog)], 'wrong configured watchdog'
        assert re.findall(r'^RestartPreventExitStatus=(.*)$', text, re.M) == ['0'], 'wrong clean-exit restart exception'
        expected_settings[c.unit] = dict(watchdog=watchdog, stop=stop, notify=notify)
        ctl('daemon-reload')
        from systemd_stop_timeout import install as stop_policy
        c.result['stop_timeout_policy'] = stop_policy(host, ctl, c.unit, stop_policies)
        assert c.result['stop_timeout_policy']['selected'] == (not legacy), 'manager profile/version mismatch'
        if not legacy and 'stop_timeout_precedence' not in report:
            from systemd_stop_timeout import precedence_cases
            report['stop_timeout_precedence'] = precedence_cases(host,ctl,c.unit,stop_policies)
        c.result['effective_unit_definition'] = ctl(f'cat {c.unit}').stdout
        if pre_mounted_root:
            raw = ctl(f'show {c.unit} --property=MountAPIVFS,BindLogSockets').stdout
            assert dict(line.split('=',1) for line in raw.splitlines()) == dict(MountAPIVFS='no',BindLogSockets='no'), 'history unit must use prepared chroot mounts'
            c.result['history_chroot_settings'] = raw
        verification = host(f'systemd-analyze verify /etc/systemd/system/{c.unit}', check=False)
        c.result['parser'] = dict(exit_code=verification.returncode, stdout=verification.stdout, stderr=verification.stderr)
        assert verification.returncode == 0
        assert not re.search(r'unknown|ignoring.*(startlimit|watchdog)|failed to parse', verification.stderr, re.I), verification.stderr
        p = props(c.unit)
        c.result['effective'] = p
        c.result['configured_watchdog_seconds'] = watchdog
        effective(p, watchdog, stop, legacy=legacy, notify=notify, modern=report['manager_profile'] == 'modern')
        c.result.setdefault('property_normalization', []).append(dict(profile=report['manager_profile'],
            raw_start_limit=p.get('StartLimitIntervalUSec') or p.get('StartLimitInterval'),
            raw_start_timeout=p['TimeoutStartUSec'], legacy_bare_microseconds=legacy,
            watchdog_runtime_deferred=report['manager_profile'] == 'modern', raw_watchdog=p['WatchdogUSec']))
        if report['manager_profile'] == 'modern':
            other = c.unit.replace('.service', '-canonical.service')
            canonical = render(c.binary, c.config_path, env, canonical=True, pre_mounted_root=pre_mounted_root)
            host(f"cat >/etc/systemd/system/{other} <<'UNIT'\n{canonical}UNIT")
            ctl('daemon-reload')
            verify = host(f'systemd-analyze verify /etc/systemd/system/{other}', check=False)
            assert verify.returncode == 0
            stop_policy(host, ctl, other, stop_policies)
            comparison = props(other)
            effective(comparison, modern=True)
            c.result['canonical_unit_comparison'] = dict(effective=comparison, parser=verify.stderr)
            # Never start the canonical comparison unit.

    def wait(c, predicate, budget=30, observation=None):
        end = time.monotonic() + budget
        while True:
            p = props(c.unit)
            if observation:
                observation.observe(p)
            if predicate(p):
                return p
            assert time.monotonic() < end, (p, journal(c.unit)[-16000:])
            time.sleep(.2)

    def start(c, reuse=False, **options):
        if not reuse:
            install(c, **options)
        c.start_cursor = cursor()
        ctl(f'start --no-block {c.unit}')
        observation = None
        if c.result.get('case') == 'large-history':
            from systemd_startup_probe import StartupProbe
            observation = StartupProbe(c.result, host, c.result.get('history_stage'), checkpoint)
        p = wait(c, lambda p: (p['ActiveState'] == 'active' and p['SubState'] == 'running') or p['ActiveState'] == 'failed', budget=1200, observation=observation)
        assert p['ActiveState'] == 'active' and p['MainPID'] != '0', p
        c.result.setdefault('running_effective_settings', []).append(p)
        execute(f"printf '%s' {p['MainPID']} >{c.marker}", '1000:1000')
        until = time.monotonic()+20
        while True:
            try:
                if startup_health(c, execute):
                    break
            except (RuntimeError, ValueError):
                pass
            assert time.monotonic()<until, f'service health unavailable: pid={p["MainPID"]} probe={"private --status" if c.config.get("native_ingress") or c.config.get("protected_ingress") else "GET /healthz"} properties={props(c.unit)}'
            time.sleep(.1)
        if c.notify:
            text = journal(c.unit, c.start_cursor)
            check_lifecycle(c, p['MainPID'], c.start_cursor, stopping=False)
            visible_until = time.monotonic()+5
            while True:
                try:
                    metrics = startup_timings(journal(c.unit, c.start_cursor), p['MainPID'])
                    break
                except AssertionError:
                    if time.monotonic() >= visible_until:
                        raise
                    time.sleep(.1)
            c.result.setdefault('startup_phase_timings', []).append(dict(pid=p['MainPID'], **metrics))
        else:
            assert not receipts(journal(c.unit, c.start_cursor), p['MainPID'])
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

    def clean_exit(c, pid):
        until = time.monotonic()+5
        while True:
            try:
                proof = clean_exit_evidence(journal(c.unit), c.unit, pid)
                c.last_clean_exit = proof
                c.result.setdefault('clean_exit_evidence', []).append(proof)
                return proof
            except AssertionError:
                if time.monotonic() >= until:
                    raise
                time.sleep(.1)

    def stop(c, operator=False):
        pid = props(c.unit)['MainPID']
        action = cursor()
        if operator:
            reply = execute(f'{c.binary} --stop {c.config_path}', '1000:1000')
            assert json.loads(reply.stdout)['phase'] == 'Stopped'
        else:
            ctl(f'stop {c.unit}')
        p = wait(c, lambda p: p['MainPID'] == '0')
        proof = clean_exit(c, pid)
        assert proof['result'] == 'success', f'Running clean stop failed: {proof}'
        stopped_invocation_unchanged(p, p, proof=proof)
        if c.notify:
            check_lifecycle(c, pid, action, ready=False)
            check_lifecycle(c, pid)
        else:
            assert not receipts(journal(c.unit, action), pid)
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
        r = receipts(journal(c.unit), pid)
        assert sum('WATCHDOG=1' in line for line in r) >= 3, r
        assert not any('Critical loop progress stale' in line for line in r), r
        c.result['stable_samples'] = samples

    def no_restart(c, seconds=6):
        before = props(c.unit)
        forks_before = invocation_forks(journal(c.unit))
        assert forks_before, 'missing invocation journal baseline'
        last = re.search(r'\bas ([1-9][0-9]*)(?:[ .].*)?$', forks_before[-1])
        assert last and last[1] == c.last_clean_exit['pid'], 'a new invocation preceded the no-restart observation window'
        time.sleep(seconds) # More than effective RestartSec=5 on both managers.
        after = props(c.unit)
        forks_after = invocation_forks(journal(c.unit))
        assert forks_before == forks_after, 'clean exit restarted: new invocation in manager journal'
        stopped_invocation_unchanged(before, after, proof=c.last_clean_exit)
        c.result.setdefault('no_restart_evidence', []).append(dict(before=before, after=after, seconds=seconds, forks_before=forks_before, forks_after=forks_after))
        return after

    def pre_ready(c):
        bad = dict(c.config, source_root=c.base+'/absent-source')
        path = c.base+'/bad.json'
        execute(f"cat >{path} <<'JSON'\n{json.dumps(bad)}\nJSON", '1000:1000')
        install(c, config=path)
        mark = cursor()
        ctl(f'start --no-block {c.unit}')
        def two_error_exits(p):
            failures={e['pid'] for e in receipt_events(journal(c.unit, mark))
                      if 'STATUS=Stopping after service failure' in e['fields']}
            return p['MainPID'] == '0' and p['ExecMainStatus'] == '1' and len(failures) >= 2
        p = wait(c, two_error_exits, budget=30)
        ctl(f'stop {c.unit}', check=False) # Cancel further retries only AFTER proving exit1 restarts.
        visible_until=time.monotonic()+5
        while True:
            try:
                proof=startup_error_restarts(journal(c.unit),c.unit)
                break
            except AssertionError:
                if time.monotonic() >= visible_until: raise
                time.sleep(.1)
        c.result['pre_ready_error_restart'] = proof
        c.result['failure'] = p
        reset = ctl(f'reset-failed {c.unit}', check=False)
        c.result['reset_failed'] = dict(exit_code=reset.returncode, stdout=reset.stdout, stderr=reset.stderr)
        c.result['pre_ready_stops'] = []
        for operator in (False, True):
            execute(f'rm -f {c.rendezvous}/ready {c.rendezvous}/go', '1000:1000')
            install(c, pause='enrollment_read')
            mark = cursor()
            ctl(f'start --no-block {c.unit}')
            end = time.monotonic()+20
            while execute(f'test -f {c.rendezvous}/ready', '1000:1000', check=False).returncode:
                assert time.monotonic()<end
                time.sleep(.1)
            held = props(c.unit)
            old = held['MainPID']
            assert old != '0' and held['ActiveState'] == 'activating', held
            time.sleep(1)
            assert props(c.unit)['ActiveState'] == 'activating'
            assert not any('READY=1' in r for r in receipts(journal(c.unit, mark), old))
            if operator:
                reply = execute(f'{c.binary} --stop {c.config_path}', '1000:1000', check=False)
                assert reply.returncode in (0, 2)
                controller = json.loads(reply.stdout)
            else:
                ctl(f'stop --no-block {c.unit}')
                controller = None
            execute(f': >{c.rendezvous}/go', '1000:1000')
            p = wait(c, lambda p: p['MainPID'] == '0')
            proof=clean_exit(c, old)
            outcome=pre_ready_clean_result(p,modern=report['manager_profile']=='modern',operator=operator,proof=proof)
            check_lifecycle(c, old, mark, ready=False)
            c.result['pre_ready_stops'].append(dict(operator=operator, pid=old,
                paused=held, controller=controller, process_result=outcome, after=no_restart(c)))

    def stop_restart(c):
        pid = start(c)
        c.recover(restart=False)
        c.verify()
        # Tie the error action to its live MainPID without depending on v228
        # cursor/match visibility. Prove this invocation has no STOPPING before
        # the action, then require exactly one failure STOPPING afterwards.
        before_error = props(c.unit)
        assert before_error['MainPID'] == pid and before_error['ActiveState'] == 'active', f'error-stop action lost its running PID: {before_error}'
        check_lifecycle(c, pid, stopping=False)
        action = cursor()
        c.result['error_stop_action'] = dict(pid=pid, cursor=action, before=before_error)
        execute(f'mv {c.base}/state/instance.lock {c.base}/state/instance.lock.saved', '1000:1000')
        failed = wait(c, lambda p: p['MainPID'] == '0' and p['ExecMainStatus'] == '1', budget=30)
        c.result['error_stop'] = failed
        # Restore before journal inspection: visibility retries/remote calls can
        # consume RestartSec=5 and make the next invocation fail on our fixture.
        # Preserve the original lock inode; never unlink/recreate a lock.
        execute(f'mv {c.base}/state/instance.lock.saved {c.base}/state/instance.lock', '1000:1000')
        check_lifecycle(c, pid, failed=True)
        new = wait(c, lambda p: p['MainPID'] not in ('0', pid) and p['ActiveState'] == 'active')['MainPID']
        c.result['restart_pid'] = new
        check_lifecycle(c, new, action, stopping=False)
        c.verify()
        c.result['operator_clean_stop'] = stop(c, operator=True)
        no_restart(c)
        start(c)
        c.result['signal_clean_stop'] = stop(c)
        no_restart(c)
        c.result['first_deadline_check'] = 'paired incomplete-stop case repeats private stop and manager signal after expiry; remaining stays zero'


    def await_watchdog(c, pid, action):
        end = time.monotonic()+30
        while True:
            snapshot = props(c.unit)
            c.result.setdefault('watchdog_observed_properties', []).append(snapshot)
            text = journal(c.unit)
            try:
                outcome = watchdog_outcome(text, c.unit, pid)
                outcome['action_cursor'] = action
                c.result['watchdog_abort'] = outcome
                return outcome
            except AssertionError:
                if time.monotonic() >= end:
                    c.result['watchdog_outcome_journal'] = text
                    raise
                time.sleep(.2)

    def restart_timing(c, outcome, replacement):
        eligible = outcome['restart_eligible_monotonic_seconds']
        began = int(replacement['ExecMainStartTimestampMonotonic']) / 1_000_000
        delay = began-eligible
        # The debug transition and timer arming use separate instructions;
        # allow 10 ms of logging/bookkeeping, not a different RestartSec policy.
        assert eligible > 0 and began > eligible and delay >= 4.99, (outcome, replacement)
        c.result.setdefault('restart_timing', []).append(dict(eligible_evidence=outcome,
            replacement=replacement, seconds=delay, required_seconds=5, bookkeeping_tolerance_seconds=.01))

    def critical_hang(c):
        point = 'watchdog_writer' if c.result['case'] == 'critical-writer' else 'watchdog_claim_loop'
        pid = start(c, pause=point, watchdog=8)
        c.recover(restart=False); c.verify()
        wait(c, lambda p: any('WATCHDOG=1' in r for r in receipts(journal(c.unit), pid)))
        host(f': >/run/{c.unit}.env')
        mark = cursor()
        context = core_prepare([pid], c.unit)
        execute(f': >{c.rendezvous}/arm', '1000:1000')
        if point == 'watchdog_writer':
            body = dict(c.body, recording_id='12345678-1234-1234-1234-123456789abc', files=['missing'], expected_sizes_bytes={'missing':'1'})
            c.request('POST', '/api/v2/jobs', body, asynchronous=True)
        end = time.monotonic()+15
        while execute(f'test -f {c.rendezvous}/ready', '1000:1000', check=False).returncode:
            assert time.monotonic()<end, 'critical loop never paused'
            time.sleep(.1)
        assert c.request('GET', '/healthz')[0] == 200, 'reactor/notifier must stay live'
        wait(c, lambda p: any('STATUS=Critical loop progress stale' in r for r in receipts(journal(c.unit, mark), pid)), budget=15)
        events = receipt_events(journal(c.unit, mark), pid)
        stale = next(i for i, e in enumerate(events) if 'STATUS=Critical loop progress stale' in e['fields'])
        assert not any('WATCHDOG=1' in e['fields'] for e in events[stale+1:])
        abort = await_watchdog(c, pid, mark)
        c.await_exit(pid)
        core_check(context, c.result)
        replacement = wait(c, lambda p: p['MainPID'] not in ('0', pid) and p['ActiveState'] == 'active', budget=45)
        restart_timing(c, abort, replacement)
        new = replacement['MainPID']
        check_lifecycle(c, new, mark, stopping=False)
        events = receipt_events(journal(c.unit, mark), pid)
        stale = next(i for i, e in enumerate(events) if 'STATUS=Critical loop progress stale' in e['fields'])
        assert not any('WATCHDOG=1' in e['fields'] for e in events[stale+1:])
        c.result['live_notifier_stale_events'] = events
        c.verify(); stop(c)

    def watchdog_recovery(c):
        # Short manager interval is a declared fixture override, not a changed
        # candidate/API deadline. The full 120-second profile runs in live/load.
        point = {'crash-claim': 'claim_apply', 'crash-publish': 'publish', 'crash-publish-receipt': 'publish_receipt'}.get(c.result['case'], 'copy_chunk')
        c.point = point
        pid = start(c, pause=point, watchdog=8, reactor=True)
        if point == 'claim_apply':
            c.request('POST', '/api/v2/jobs', c.body, asynchronous=True)
        else:
            assert c.request('POST', '/api/v2/jobs', c.body)[0] == 202
        c.await_pause(point)
        before(c, execute)
        if point == 'publish_receipt':
            code, status = c.request('GET', '/api/v2/jobs/1')
            assert code == 200 and status['details']['files'][0]['transfer_phase'] == 'PublishIntent'
            final = c.destination+'/'+c.body['recording_id']+'/nested/data.bin'
            c.result['published_without_receipt'] = execute(f'stat -c %d:%i:%s {final}; sha256sum {final}', '1000:1000').stdout
            assert c.result['source_payload_before'][1].split()[0] in c.result['published_without_receipt']
        worker = c.worker
        old_epoch = execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout
        host(f': >/run/{c.unit}.env') # Next start must not pause again.
        action = cursor()
        core_context = core_prepare([pid, worker], c.unit)
        execute(f': >{c.reactor_pause}/arm', '1000:1000')
        end = time.monotonic()+15
        while execute(f'test -f {c.reactor_pause}/ready', '1000:1000', check=False).returncode:
            assert time.monotonic()<end, 'reactor did not enter independently armed hang'
            time.sleep(.1)
        wait(c, lambda p: any('STATUS=Critical loop progress stale' in r for r in receipts(journal(c.unit, action), pid)), budget=15)
        abort = await_watchdog(c, pid, action)
        events = receipt_events(journal(c.unit, action), pid)
        stale = next(i for i, e in enumerate(events) if 'STATUS=Critical loop progress stale' in e['fields'])
        assert not any('WATCHDOG=1' in e['fields'] for e in events[stale+1:])
        c.result['live_notifier_boundary_events'] = events
        c.await_exit(pid)
        c.await_exit(worker)
        core_check(core_context, c.result)
        replacement = wait(c, lambda p: p['MainPID'] not in ('0', pid) and p['ActiveState'] == 'active', budget=45)
        restart_timing(c, abort, replacement)
        new = replacement['MainPID']
        check_lifecycle(c, new, stopping=False)
        c.result['old_main_exit'] = c.state(pid)
        c.result['old_worker_exit'] = c.state(worker)
        assert c.state(pid) in ('', 'Z') and c.state(worker) in ('', 'Z')
        assert execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout != old_epoch
        c.worker = None
        if point != 'claim_apply':
            execute(f"printf 'next recording' >{c.source}/current/nested/data.bin", '1000:1000')
        c.recover(restart=False)
        expected_attempt = 2 if point == 'copy_chunk' else 1
        assert c.result['recovered_status']['details']['files'][0]['attempt'] == expected_attempt
        c.verify()
        if point != 'claim_apply':
            recovered(c, execute)
        else:
            after = execute(f"stat -c '%d:%i:%s' {c.source}/.file-mover/1-0/data; sha256sum {c.source}/.file-mover/1-0/data", '1000:1000').stdout.splitlines()
            assert after[0] == c.result['source_payload_before'][0]
            assert after[1].split()[0] == c.result['source_payload_before'][1].split()[0]
            execute(f"printf 'next recording' >{c.source}/current/nested/data.bin", '1000:1000')
            c.result['claim_recovered_from_original_state'] = True
        c.result['restart_pid'] = new
        stop(c)

    def live_child(c):
        pid = start(c, pause='copy_chunk')
        assert c.request('POST', '/api/v2/jobs', c.body)[0] == 202
        c.await_pause()
        c.signal(c.worker, 'STOP')
        stable(c, pid, 150, request=True)
        assert any('Supervised operation pending; supervisor live' in r for r in receipts(journal(c.unit), pid))
        held = execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout
        ctl(f'stop --no-block {c.unit}')
        wait(c, lambda p: p['SubState'].startswith('stop') or p['MainPID'] == '0', budget=10)
        before_start = props(c.unit)
        host(f': >/run/{c.unit}.env')
        contender = ctl(f'start --no-block {c.unit}', check=False)
        time.sleep(1)
        after_start = props(c.unit)
        current_epoch = execute(f'cat {c.base}/state/workers.json', '1000:1000').stdout
        old_main, old_child = c.state(pid), c.state(c.worker)
        if current_epoch != held:
            assert old_main in ('', 'Z') and old_child in ('', 'Z'), 'replacement while old ownership survived'
        else:
            assert after_start['MainPID'] in ('0', pid)
        c.result['frozen_stop_contender'] = dict(request_exit=contender.returncode,
            before=before_start, after=after_start, original_pid_state=old_main,
            child_state=old_child, epoch_changed=current_epoch != held)
        execute(f': >{c.rendezvous}/go', '1000:1000')
        c.signal(c.worker, 'CONT')
        c.await_exit(c.worker); c.worker = None
        c.await_exit(pid)
        ctl(f'stop {c.unit}', check=False) # cancel queued explicit restart after observation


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
        failed_pids = {e['pid'] for e in receipt_events(text) if 'STATUS=Stopping after service failure' in e['fields']}
        assert len(failed_pids) == 3
        for failed_pid in failed_pids:
            lifecycle_receipts(text, failed_pid, ready=False, failed=True)
        time.sleep(6)
        assert len([r for r in receipts(journal(c.unit)) if 'Stopping after service failure' in r]) == 3
        c.result['start_limit'] = p
        # Remove cause; operator reset, then same original state can start.
        install(c); ctl(f'reset-failed {c.unit}')
        ctl(f'start --no-block {c.unit}')
        wait(c, lambda p: p['ActiveState'] == 'active')
        stop(c)

    def long_window(c):
        pid = start(c)
        c.recover(restart=False); c.verify()
        stable(c, pid, 301, request=True)
        stop(c)
        c.result['starts_after_aged_out_success'] = []
        for _ in range(3):
            new = start(c, reuse=True) # no reload/reset; old start must be outside 300 s
            c.result['starts_after_aged_out_success'].append(props(c.unit))
            stop(c)

    def transfer_compare(c):
        c.result['comparison'] = []
        for enabled in (False, True):
            pid = start(c, notify=enabled, watchdog=120 if enabled else 0)
            c.recover(restart=False)
            began = time.monotonic()
            jobs = []
            for index in range(3):
                label = ('on' if enabled else 'off')+f'-fixed-{index}'
                execute(f'dd if=/dev/zero of={c.source}/current/{label} bs=1048576 count=1 2>/dev/null', '1000:1000')
                body = dict(c.body, recording_id=str(uuid.uuid5(uuid.NAMESPACE_URL, c.label+label)), files=[label], expected_sizes_bytes={label:'1048576'})
                code, reply = c.request('POST', '/api/v2/jobs', body)
                assert code == 202
                jobs.append(reply['job_id'])
            end = time.monotonic()+60
            for job in jobs:
                while True:
                    code, status = c.request('GET', '/api/v2/jobs/'+job)
                    assert code == 200
                    if status['state'] == 'Committed':
                        break
                    assert time.monotonic()<end
                    time.sleep(.1)
            c.result['comparison'].append(dict(notifier=enabled, jobs=jobs, bytes=3*1048576, seconds=time.monotonic()-began))
            stop(c)
        c.result['comparison_scope'] = 'one fixed-work pair, not a statistical performance bound'

    def load(c):
        from concurrent.futures import ThreadPoolExecutor
        pid = start(c)
        c.recover(restart=False); c.verify()
        end = time.monotonic()+150
        def sender(index):
            caller = request_client(c, index, execute)
            counts = {'accepted': 0, 'service_busy': 0, 'handoff_pending': 0, 'rate_limited': 0}
            import uuid
            made, pending = [], None
            while time.monotonic()<end or pending is not None:
                if pending is None and len(made)<4 and time.monotonic()<end:
                    name = f'new-{index}-{len(made)}'
                    execute(f'dd if=/dev/zero of={c.source}/current/{name} bs=4096 count=32 2>/dev/null', '1000:1000')
                    pending = dict(c.body, recording_id=str(uuid.uuid5(uuid.NAMESPACE_URL, c.label+name)),
                                   files=[name], expected_sizes_bytes={name:'131072'})
                submitted = pending if pending is not None else c.body
                code, body = caller.request('POST', '/api/v2/jobs', submitted)
                if code == 202:
                    assert body['source_paths_released'], f'load sender {index}: 202 did not release paths'
                    if pending is not None:
                        made.append(dict(job_id=body['job_id'], recording_id=pending['recording_id']))
                        pending = None
                    else:
                        assert body['job_id'] == '1', f'load sender {index}: seed replay mapped to job {body["job_id"]}'
                    counts['accepted'] += 1
                else:
                    assert (code == 503 and body['error'] in ('service_busy', 'handoff_pending')) or (code == 429 and body['error'] == 'rate_limited'), (code, body)
                    counts[body['error']] += 1
                    time.sleep(.03)
                assert time.monotonic()<end+30, 'pending new load job failed to settle after pressure ended'
            return dict(counts=counts, new_jobs=made)
        latencies = []
        with ThreadPoolExecutor(max_workers=6) as workers:
            futures = [workers.submit(sender, i) for i in range(6)]
            while time.monotonic()<end:
                began = time.monotonic()
                assert c.request('GET', '/api/v2/jobs/1')[0] == 200, 'load: seed status read failed'
                latencies.append(time.monotonic()-began)
                assert c.request('GET', '/healthz')[0] == 200, 'load: health read failed'
                assert props(c.unit)['MainPID'] == pid, 'load: manager replaced the original coordinator'
                time.sleep(1)
            c.result['load_senders'] = [f.result() for f in futures]
        jobs = [job for sender in c.result['load_senders'] for job in sender['new_jobs']]
        assert jobs and all(j['job_id'] != '1' for j in jobs) and len({j['job_id'] for j in jobs}) == len(jobs), 'no new transfers or duplicate IDs'
        drain = time.monotonic()+60
        for job in jobs:
            while True:
                code, status = c.request('GET', '/api/v2/jobs/'+job['job_id'])
                assert code == 200 and status['details']['recording_id'] == job['recording_id'], f'load: status identity changed for {job}'
                if status['state'] == 'Committed':
                    break
                assert time.monotonic()<drain, 'new load job did not commit'
                time.sleep(.1)
        c.result['status_latency_seconds'] = latencies
        stable(c, pid, 1)
        stop(c)

    def incomplete(c):
        from systemd_stop_timeout import timeout_evidence
        from systemd_core_scope import capture
        mode = {'incomplete-stop':'operator','incomplete-stop-manager':'manager',
                'incomplete-stop-error':'error'}[c.result['case']]
        pid = start(c, pause='shutdown_drain', stop=8)
        policy = c.result['stop_timeout_policy']
        assert (policy.get('verified_absent') if legacy else policy.get('effective') == 'terminate'), 'unsafe stop-timeout policy'
        assert no_core is not None, 'no-crash VM observations unavailable; do not induce timeout'
        baseline = no_core()
        c.result['no_core_before'] = baseline
        c.result['stop_cgroup_before'] = capture(host,c.unit,legacy)
        epoch = execute(f'cat {c.base}/state/workers.json','1000:1000').stdout
        mark = cursor()
        c.result['stop_origin'] = mode
        if mode == 'manager':
            ctl(f'stop --no-block {c.unit}')
        elif mode == 'error':
            execute(f'mv {c.base}/state/instance.lock {c.base}/state/instance.lock.saved','1000:1000')
            try:
                wait(c,lambda p:any('STATUS=Stopping after service failure' in r for r in receipts(journal(c.unit),pid)))
            finally:
                execute(f'mv {c.base}/state/instance.lock.saved {c.base}/state/instance.lock','1000:1000')
        else:
            reply = execute(f'{c.binary} --stop {c.config_path}','1000:1000',check=False)
            assert reply.returncode == 2, 'paused operator stop must return incomplete'
        # First application deadline is 2 s; status after it and each later
        # signal must remain expired. No second stop extends the budget.
        def expired():
            def probe(p):
                response = execute(f'{c.binary} --status {c.config_path}','1000:1000',check=False)
                value = json.loads(response.stdout)
                if value.get('shutdown_remaining_ms') != 0: return False
                assert response.returncode == 2 and value['shutdown_wait_seconds'] == 2, value
                c.result.setdefault('deadline_snapshots',[]).append(value)
                return True
            wait(c,probe,budget=10)
            value = c.result['deadline_snapshots'][-1]
            assert value['instance_id'] == c.result['deadline_snapshots'][0]['instance_id'], 'deadline identity changed'
            return value
        expired()
        wait(c,lambda p:p['SubState'] in ('final-sigterm','failed'),budget=30)
        expired()
        began = time.monotonic()
        repeated = execute(f'{c.binary} --stop {c.config_path}','1000:1000',check=False)
        assert repeated.returncode == 2 and time.monotonic()-began < 1.5, 'second SIGTERM/repeated stop reset app deadline'
        assert json.loads(repeated.stdout)['shutdown_remaining_ms'] == 0
        failed = wait(c,lambda p:p['ActiveState']=='failed' and p['Result']=='timeout',budget=30)
        assert_process_held(c,pid,'survived both stop timers')
        expired()
        c.result['timeout_evidence'] = timeout_evidence(journal(c.unit),c.unit,pid,mode,8)
        check_lifecycle(c,pid,failed=mode=='error')
        forks = invocation_forks(journal(c.unit))
        time.sleep(6) # RestartSec=5 plus observation slack, AFTER final failure
        after = props(c.unit)
        assert after['Result']=='timeout' and after.get('NRestarts')==failed.get('NRestarts'), 'automatic restart after final timeout'
        assert invocation_forks(journal(c.unit)) == forks, 'automatic ExecStart while original survives'
        assert_process_held(c,pid,'after restart observation window')
        c.result['timeout_failed_manager'] = after
        ctl(f'start --no-block {c.unit}',check=False)
        time.sleep(2)
        assert_process_held(c,pid,'manual start contender')
        text = journal(c.unit)
        if not legacy:
            assert invocation_forks(text)==forks, 'modern manager executed contender with leftover process'
        else:
            for event in receipt_events(text):
                if event['pid'] != pid: assert 'READY=1' not in event['fields'], '228 contender acquired custody'
        assert execute(f'cat {c.base}/state/workers.json','1000:1000').stdout == epoch, 'contender changed worker epoch'
        c.result['manual_contender'] = dict(manager=props(c.unit),forks=invocation_forks(text))
        expired()
        c.result['no_core_after'] = no_core(baseline)
        # Cancel any 228 contender's failure restart; never kill/adopt workers.
        ctl(f'stop --no-block {c.unit}',check=False)
        execute(f': >{c.rendezvous}/go','1000:1000')
        c.await_exit(pid)
        ctl(f'reset-failed {c.unit}',check=False)
        new = start(c)
        assert new != pid, 'recovery adopted original process'
        assert execute(f'cat {c.base}/state/workers.json','1000:1000').stdout != epoch, 'recovery reused old epoch'
        c.result['explicit_recovery_pid'] = new
        stop(c)

    def tls_admin(c):
        from systemd_tls_admin import exercise as run_tls_admin
        run_tls_admin(c,host,execute,stdin_exec,start=start,stop=stop,props=props)

    handlers = {'tls-admin': tls_admin, 'pre-ready': pre_ready, 'stop-restart': stop_restart, 'watchdog-recovery': watchdog_recovery,
                'live-child': live_child, 'rate-limit': rate_limit, 'long-window': long_window, 'transfer-compare': transfer_compare,
                'crash-claim': watchdog_recovery, 'crash-publish': watchdog_recovery, 'crash-publish-receipt': watchdog_recovery,
                'critical-claim': critical_hang, 'critical-writer': critical_hang,
                'load': load, 'incomplete-stop': incomplete, 'incomplete-stop-manager': incomplete, 'incomplete-stop-error': incomplete}
    for production in (False, True):
        for profile in selected_profiles(report):
            for kind in (('tls-admin',) if report.get('acceptance_suite') == 'tls-admin' else KINDS):
                if excluded_abort(kind, report.get('exclude_watchdog_abort', False)):
                    report.setdefault('not_run', []).append(dict(case=kind, profile=profile,
                        production=production, status='not_run', reason=ABORT_EXCLUSION_REASON))
                    continue
                if production and kind in FAULTS:
                    report.setdefault('not_run', []).append(dict(case=kind, profile=profile, production=True,
                        reason='fault requires qualification artifact; exercised in both qualification profiles, never count production no-op as PASS'))
                    continue
                c = None
                case_began = time.monotonic()
                try:
                    point = {'crash-claim': 'claim_apply', 'crash-publish': 'publish', 'crash-publish-receipt': 'publish_receipt'}.get(kind, 'copy_chunk')
                    c = Case(profile, point, production=production, local_only=True,
                             shutdown=kind.startswith('incomplete-stop'), shutdown_wait=2 if kind.startswith('incomplete-stop') else None,
                             suffix=f'-notify-{kind}')
                    c.unit = f'fm-notify-{len(report["cases"])}.service'
                    c.result['case'] = kind
                    report['active_case'] = c.result
                    if checkpoint:
                        checkpoint()
                    c.result['evidence_label'] = 'pinned-manager-profile qualification candidate; NOT a deployment approval'
                    if kind == 'large-history':
                        history(c, host, execute, output, client, install=install, ctl=ctl,
                                props=props, start=start, stop=stop, journal=journal, receipts=receipts,
                                copy=copy, stdin_exec=stdin_exec, cursor=cursor, check_lifecycle=check_lifecycle, checkpoint=checkpoint)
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
                            if hasattr(c, 'reactor_pause'):
                                execute(f': >{c.reactor_pause}/go', '1000:1000', check=False)
                            if c.worker:
                                c.signal(c.worker, 'CONT')
                            if not c.result.get('not_applicable'):
                                pid = props(c.unit).get('MainPID', '0')
                                if pid != '0':
                                    c.signal(pid, 'CONT')
                                ctl(f'stop {c.unit}', check=False)
                                c.result['final_manager'] = props(c.unit)
                                text = journal(c.unit)
                                (output/(c.unit+'.journal')).write_bytes(text.encode('utf-8'))
                                c.result['journal_file'] = c.unit+'.journal'
                                c.result['cleanup_properties'] = props(c.unit)
                                if report.get('exclude_watchdog_abort') and re.search(
                                        r'(?:code=dumped|status=(?:6/ABRT|11/SEGV|4/ILL|7/BUS|8/FPE|5/TRAP)\b)', text):
                                    report['retain_core_evidence'] = True
                                    c.result['unexpected_abort_journal'] = text
                                    report['retained_resources'] = dict(container=client,
                                        reason='unexpected SIGABRT reported by manager, not deliberate arming; collector outcome unverified',
                                        case=c.result['case'], journal_file=c.unit+'.journal')
                                    raise RuntimeError('unexpected SIGABRT in partial matrix; core outcome unverified; preserve owned fixture')
                                c.result['notify_receipts'] = receipts(text)
                                c.result['notify_events'] = receipt_events(text)
                                aborted = {e['container_pid'] for e in c.result.get('vm_coredump_checks', []) if e.get('signal') == 6}
                                for sender_pid in {e['pid'] for e in c.result['notify_events']}:
                                    own = receipt_events(text, sender_pid)
                                    has_ready = any('READY=1' in e['fields'] for e in own)
                                    failed = any('STATUS=Stopping after service failure' in e['fields'] for e in own)
                                    check_lifecycle(c, sender_pid, ready=has_ready,
                                                    stopping=sender_pid not in aborted, failed=failed)
                                text = journal(c.unit)
                                c.result['notify_receipts'] = receipts(text)
                                c.result['notify_events'] = receipt_events(text)
                                (output/(c.unit+'.journal')).write_bytes(text.encode('utf-8'))
                                c.result['journal_file'] = c.unit+'.journal'
                            c.cleanup()
                        except Exception as error:
                            c.result.update(passed=False, cleanup_error=str(error))
                        report['cases'].append(c.result)
                    else:
                        report['cases'].append(result)
                    report.pop('active_case', None)
                    report['cases'][-1]['elapsed_seconds'] = round(time.monotonic()-case_began, 3)
                    if checkpoint:
                        checkpoint()
                    (output/'cases-progress.json').write_text(json.dumps(report['cases'], indent=2)+'\n')
                if report.get('retain_core_evidence'):
                    raise RuntimeError('matrix stopped; VM core evidence and owned resources retained')
