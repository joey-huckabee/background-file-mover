"""Finite private-manager lifecycle matrices with exact gated SLES artifacts."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import time
import traceback
import uuid
from systemd_kernel_settings import READ_ONLY_PROC_SYS, MASK_CHECK, snapshot as kernel_snapshot, compare as compare_kernel

ROOT = Path(__file__).resolve().parents[1]
CONFIG = json.loads((ROOT / 'scripts/rust-platform.json').read_text())


def warm_up_connection(connection, report):
    """One read-only cold-connection handshake, outside normal call budgets."""
    command = ['podman', '--connection', connection, 'info', '--format', '{{.Host.Arch}}']
    details = dict(command=command, timeout_seconds=180, stdin='DEVNULL', status='started')
    report['connection_warmup'] = details
    started = time.monotonic()
    try:
        result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True,
            text=True, encoding='utf-8', errors='replace', timeout=180)
        details['returncode'] = result.returncode
        if result.returncode:
            details['status'] = 'failed'
            raise RuntimeError('Podman connection warm-up info failed')
        import re
        architecture = result.stdout.strip()
        if not re.fullmatch(r'[A-Za-z0-9_-]{1,32}', architecture):
            details['status'] = 'failed'
            raise RuntimeError('Podman connection warm-up returned no valid architecture')
        details.update(status='ready', architecture=architecture)
    except subprocess.TimeoutExpired:
        details['status'] = 'timeout'
        raise RuntimeError('Podman connection warm-up exceeded 180 seconds') from None
    except OSError:
        details['status'] = 'failed'
        raise
    finally:
        details['duration_seconds'] = round(time.monotonic()-started, 3)


def checkpoint_run(output, record):
    """Durable recovery evidence, never a finalized passing report."""
    target = output/'run-progress.json'
    temporary = output/('run-progress-'+uuid.uuid4().hex+'.tmp')
    try:
        with temporary.open('x', encoding='utf-8') as stream:
            json.dump(record, stream, indent=2)
            stream.write('\n')
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, target)
    finally:
        if temporary.exists():
            temporary.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('gate', type=Path, nargs='?')
    parser.add_argument('--qualification-gate', type=Path)
    parser.add_argument('--cleanup', type=Path, metavar='REPORT',
                        help='Verify core evidence, then remove only the report-owned 228 container and empty nonce subtree')
    parser.add_argument('--cleanup-interrupted', type=Path, metavar='RUN_DIRECTORY',
                        help='Recover and clean only the named interrupted 228 fixture using user-supplied immutable identity')
    parser.add_argument('--retire-modern', metavar='DECISION_ID',
                        help='User-authorized exact report/container retirement, preserving evidence first; NOT acceptance')
    parser.add_argument('--retire-pre-snapshot', action='store_true',
                        help='Explicitly retire a recognized pre-snapshot failed fixture; NOT acceptance evidence; requires --cleanup')
    parser.add_argument('--connection', default='podman-machine-default-root')
    parser.add_argument('--vm-read', choices=['auto', 'wsl', 'ssh'], default='auto',
                        help='Read-only VM inspection: auto uses wsl.exe on Windows, Podman machine SSH elsewhere')
    parser.add_argument('--vm-systemd-pid', type=int,
                        help='Explicit non-container VM systemd PID from the read-only probe; enter its mount/PID/root view for collector reads')
    parser.add_argument('--manager', choices=['252', '228', 'modern'], default='252')
    parser.add_argument('--allow-host-cgroup-bootstrap', action='store_true')
    parser.add_argument('--nfs', action='store_true', help='Enable qualification-only actual hard-NFS/systemd cases')
    parser.add_argument('--nfs-suite', choices=['stop-death', 'restart'], default='stop-death',
                        help='Select the finite hard-NFS lifecycle matrix; restart has two cases')
    parser.add_argument('--profiles', choices=['debug','release','both'], default='both',
                        help='Notify matrix artifact profiles; default both; separate runs never imply unrun profiles passed')
    parser.add_argument('--suite', choices=['historical', 'notify', 'tls-admin'], default='historical')
    parser.add_argument('--exclude-watchdog-abort', action='store_true',
                        help='User-approved partial notify matrix: no deliberate SIGABRT/watchdog-abort cases; never PASSED')
    parser.add_argument('--approved-lab-core-collector', metavar='DECISION_ID:SHA256',
                        help='User approval 2026-12-01; disposable podman-machine-default VM only; never changes sysctls')
    parser.add_argument('--build-modern-fixture', action='store_true', help='Build/freeze only the new pinned-base manager fixture; never Rust')
    args = parser.parse_args()
    tls_admin = args.suite == 'tls-admin'
    if tls_admin:
        if not args.exclude_watchdog_abort:
            parser.error('--suite tls-admin requires --exclude-watchdog-abort; this subset never arms a crash')
        if args.cleanup or args.cleanup_interrupted or args.retire_modern or args.retire_pre_snapshot:
            parser.error('use the existing --suite notify cleanup path for retained TLS/admin fixtures')
        # Reuse the exact notify lab boundary/transport/cleanup, but retain the
        # explicit subset selection in the report and matrix accounting.
        args.suite = 'notify'
    if args.cleanup_interrupted and (args.cleanup or args.retire_modern or args.retire_pre_snapshot or args.manager != '228'):
        parser.error('--cleanup-interrupted is a separate --manager 228 cleanup; no report/retirement flags')
    if args.profiles != 'both' and (args.suite != 'notify' or args.cleanup or args.cleanup_interrupted):
        parser.error('--profiles is only valid for notify runs, not cleanup')
    if args.exclude_watchdog_abort and (args.suite != 'notify' or args.cleanup or args.cleanup_interrupted):
        parser.error('--exclude-watchdog-abort requires --suite notify and cannot be used for cleanup')
    if args.retire_modern and (not args.cleanup or args.manager != 'modern' or args.retire_pre_snapshot or args.allow_host_cgroup_bootstrap):
        parser.error('--retire-modern needs --cleanup REPORT --manager modern, no bootstrap/pre-snapshot flag')
    if args.retire_pre_snapshot and not args.cleanup:
        parser.error('--retire-pre-snapshot requires --cleanup REPORT')
    if args.vm_systemd_pid is not None and (args.vm_systemd_pid <= 0 or args.suite != 'notify'):
        parser.error('--vm-systemd-pid must be positive and is only valid for --suite notify')
    if args.cleanup or args.cleanup_interrupted:
        if (args.gate or args.qualification_gate or args.suite != 'notify' or args.nfs
                or args.build_modern_fixture or (not args.retire_modern and not args.allow_host_cgroup_bootstrap)
                or args.connection != 'podman-machine-default-root'):
            parser.error('--cleanup needs --suite notify --allow-host-cgroup-bootstrap, the original rootful connection, and no gates/build/NFS')
        from systemd_cleanup import cleanup
        from systemd_core import vm_read_command
        report_path = (args.cleanup_interrupted/'cases-progress.json').resolve() if args.cleanup_interrupted else args.cleanup.resolve()
        source_bytes = report_path.read_bytes()
        original = json.loads(source_bytes.decode('utf-8'))
        evidence = dict(status='FAILED', source_report=str(report_path),
                        driver_sha256={name: hashlib.sha256((ROOT/'scripts'/name).read_bytes()).hexdigest()
                            for name in ('check-systemd-boundaries.py','systemd_cleanup.py','systemd_core.py','systemd_kernel_core.py','systemd_core_scope.py','systemd_retirement.py','systemd_modern_retirement.py','systemd_interrupted_cleanup.py')},
                        source_report_sha256=hashlib.sha256(source_bytes).hexdigest(),
                        retirement_requested=bool(args.retire_pre_snapshot or args.retire_modern), acceptance_evidence=False,
                        vm_systemd_pid=args.vm_systemd_pid,
                        vm_read_transport=('wsl' if os.name == 'nt' else 'ssh') if args.vm_read == 'auto' else args.vm_read)
        def cleanup_raw(arguments, check=True, timeout=45):
            response = subprocess.run(['podman', '--connection', args.connection, *arguments],
                stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=timeout)
            if check and response.returncode:
                raise RuntimeError('owned fixture cleanup command failed: '+response.stderr)
            return response
        def cleanup_vm(arguments):
            command = vm_read_command(arguments, evidence['vm_read_transport'], systemd_pid=args.vm_systemd_pid)
            evidence.setdefault('read_only_vm_commands', []).append(command)
            return subprocess.run(command,
                capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=30)
        result_path = report_path.parent/('cleanup-'+datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')+'-'+uuid.uuid4().hex[:8]+'.json')
        # Reserve exactly one new ledger. Later checkpoints atomically replace
        # only this owned file; the source report is never opened for writing.
        with result_path.open('x', encoding='utf-8'):
            pass
        def checkpoint():
            assert hashlib.sha256(report_path.read_bytes()).hexdigest() == evidence['source_report_sha256'], 'original report changed during cleanup; refusing further actions'
            temporary = result_path.with_name(result_path.name+'.'+uuid.uuid4().hex+'.tmp')
            try:
                with temporary.open('x', encoding='utf-8') as stream:
                    stream.write(json.dumps(evidence, indent=2)+'\n')
                    stream.flush()
                    os.fsync(stream.fileno())
                os.replace(temporary, result_path)
            finally:
                if temporary.exists():
                    temporary.unlink() # Only our uniquely named ledger temp, never VM evidence.
        try:
            checkpoint()
            warm_up_connection(args.connection, evidence)
            checkpoint()
            if args.cleanup_interrupted:
                from systemd_interrupted_cleanup import cleanup as cleanup_interrupted
                cleanup_interrupted(report_path.parent, original, cleanup_raw, cleanup_vm,
                                    args.approved_lab_core_collector, evidence, checkpoint)
            elif args.retire_modern:
                from systemd_modern_retirement import retire
                retire(original, cleanup_raw, cleanup_vm, args.retire_modern, evidence, checkpoint)
            else:
                cleanup(original, cleanup_raw, cleanup_vm, args.approved_lab_core_collector, evidence,
                        retire_pre_snapshot=args.retire_pre_snapshot, checkpoint=checkpoint)
            evidence['status'] = 'RETIRED' if args.retire_pre_snapshot or args.retire_modern else 'CLEANED'
        except Exception as error:
            evidence['status'] = 'FAILED'
            evidence['error'] = f'{type(error).__name__}: {error}'
        checkpoint()
        print(evidence['status']+': '+str(result_path), flush=True)
        if 'error' in evidence:
            print(evidence['error'], flush=True)
        if evidence['status'] == 'RETIRED' or (evidence['status'] == 'CLEANED' and args.cleanup_interrupted):
            print(evidence['label'], flush=True)
        return 0 if evidence['status'] in ('CLEANED','RETIRED') else 1
    if args.gate is None or args.qualification_gate is None:
        parser.error('gate and --qualification-gate are required unless --cleanup is used')
    legacy = args.manager == '228'
    if args.approved_lab_core_collector and args.suite != 'notify':
        parser.error('--approved-lab-core-collector is only valid for --suite notify')
    if args.suite == 'notify' and args.connection != 'podman-machine-default-root':
        parser.error('notify core inspection is scoped to the disposable podman-machine-default rootful VM')
    if args.manager == 'modern' and args.suite != 'notify':
        parser.error('modern is reserved for --suite notify')
    if args.suite == 'notify' and (args.manager == '252' or args.nfs):
        parser.error('notify requires 228 or modern, with local disposable storage only')
    if args.build_modern_fixture and args.manager != 'modern':
        parser.error('--build-modern-fixture requires --manager modern')
    if legacy and not args.allow_host_cgroup_bootstrap:
        parser.error('228 bootstrap requires explicit approval and --allow-host-cgroup-bootstrap')
    if args.allow_host_cgroup_bootstrap and not legacy:
        parser.error('the broader bootstrap is available only for --manager 228')
    if args.nfs and not legacy:
        parser.error('--nfs requires --manager 228 and its approved bootstrap')
    if args.nfs_suite != 'stop-death' and not args.nfs:
        parser.error('--nfs-suite restart requires --nfs')
    gates = [args.gate.resolve(), args.qualification_gate.resolve()]
    inventory = {p.relative_to(ROOT / 'rust').as_posix() for child in (ROOT / 'rust').iterdir()
                 if child.name not in {'validation', 'target'}
                 for p in (child.rglob('*') if child.is_dir() else [child]) if p.is_file()}
    reports = []
    for gate, mode in zip(gates, ['production', 'nfs-qualification']):
        report = json.loads((gate / 'report.json').read_text())
        assert report['status'] == 'PASSED' and report['config'] == CONFIG and report['build_mode'] == mode
        with tarfile.open(gate / 'source.tar.gz') as archive:
            assert {m.name for m in archive.getmembers() if m.isfile()} == inventory
            for m in archive.getmembers():
                if m.isfile():
                    target = (ROOT / 'rust' / m.name).resolve()
                    assert target.is_relative_to(ROOT / 'rust') and target.read_bytes() == archive.extractfile(m).read()
        reports.append(report)
    stamp = datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ') + '-' + uuid.uuid4().hex[:8]
    output = ROOT / 'rust/validation' / ('systemd-' + stamp)
    output.mkdir()
    record = dict(status='FAILED', run_id=output.name, gate=gates[0].name,
                  qualification_gate=gates[1].name, cases=[], cleanup_errors=[],
                  scope='systemd 252 manager outside pinned SLES root; local payload/state only; no native SLES-systemd, hard-NFS/systemd, reboot, persistence or authorization-policy approval')
    record['manager_profile'] = args.manager
    record['suite'] = args.suite
    record['acceptance_suite'] = 'tls-admin' if tls_admin else args.suite
    record['profiles'] = ['debug','release'] if args.profiles == 'both' else [args.profiles]
    record['unselected_profiles'] = [p for p in ('debug','release') if p not in record['profiles']]
    record['recovery_checkpoint_version'] = 1
    def checkpoint():
        checkpoint_run(output, record)
    checkpoint()
    record['vm_read_transport'] = ('wsl' if os.name == 'nt' else 'ssh') if args.vm_read == 'auto' else args.vm_read
    record['controller_platform'] = os.name
    record['vm_systemd_pid'] = args.vm_systemd_pid
    record['qualification_basis'] = 'pinned-profile-only; acceptance pending until all mandatory records pass'
    record['broader_bootstrap_acknowledged'] = args.allow_host_cgroup_bootstrap
    record['nfs_requested'] = args.nfs
    record['nfs_suite'] = args.nfs_suite if args.nfs else None
    if legacy:
        record['scope'] = 'Approved broader bootstrap; Leap 42.3 systemd 228 equivalent; pinned SLES service root; local payload/state only; no exact SLES RPM, native old kernel, hard-NFS/systemd, reboot, persistence or host account-policy qualification'
    engine = ['podman', '--connection', args.connection]
    client = None
    tasks = []
    lab = None

    def raw(arguments, check=True, timeout=45):
        result = subprocess.run(engine + arguments, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                encoding='utf-8', errors='replace', timeout=timeout)
        if check and result.returncode:
            raise RuntimeError(f'{arguments}: {result.stdout}{result.stderr}')
        return result

    def run(arguments, check=True, timeout=45):
        # Existing Case paths are absolute inside the SLES root, including cp.
        mapped = [a.replace(client + ':/', client + ':/sles/', 1)
                  if client and a.startswith(client + ':/') else a for a in arguments]
        return raw(mapped, check, timeout)

    def prefix(user=None):
        if legacy:
            base = ['exec', client, '/usr/local/libexec/enter-228.sh']
            if user:
                uid, gid = user.split(':')
                base += ['setpriv', '--no-new-privs', '--reuid=' + uid,
                         '--regid=' + gid, '--clear-groups']
            return base
        return ['exec', *(['--user', user] if user else []), client]

    def host(script, check=True, user=None, timeout=45):
        return raw(prefix(user) + ['/bin/sh', '-eu', '-c', script], check, timeout)

    def execute(script, user=None, check=True, target=None):
        assert target in {None, client}
        return raw(prefix() + ['setpriv', '--no-new-privs', 'chroot',
                    '--userspec=' + (user or '0:0'), '/sles', '/bin/sh', '-eu', '-c', script], check)

    def stdin_exec(script, payload, user='1000:1000', manager=False, *, phase='private-input', timeout=60, record_operation=True):
        # Secrets are stdin only; never interpolate payload into argv/logs.
        command = (prefix(user) + ['/bin/sh', '-eu', '-c', script] if manager else
                   prefix() + ['setpriv', '--no-new-privs', 'chroot', '--userspec=' + user,
                               '/sles', '/bin/sh', '-eu', '-c', script])
        # podman exec does not forward stdin unless explicitly requested.
        # Keep binary input (HTTP/secret JSON) byte-exact on Windows too.
        command.insert(1, '--interactive')
        assert phase and all(c.isalnum() or c in '-_' for c in phase), 'invalid private-input phase'
        began = time.monotonic()
        entry = dict(phase=phase, timeout_seconds=timeout, status='running')
        # Background history polls return their own bounded diagnostics after
        # join; never checkpoint the shared report from that concurrent thread.
        if record_operation:
            record.setdefault('private_input_operations', []).append(entry)
            checkpoint()
        try:
            result = subprocess.run(engine + command, input=payload, capture_output=True, timeout=timeout)
            entry.update(returncode=result.returncode, stdout_bytes=len(result.stdout), stderr_bytes=len(result.stderr))
            if result.returncode:
                entry['status'] = 'failed'
                raise RuntimeError(f'private fixture input failed: phase={phase} exit={result.returncode} (output withheld)')
            entry['status'] = 'completed'
            return result.stdout
        except subprocess.TimeoutExpired:
            entry['status'] = 'timeout'
            raise RuntimeError(f'private fixture input timed out: phase={phase} budget={timeout}s (output withheld)') from None
        finally:
            entry['elapsed_seconds'] = round(time.monotonic()-began, 3)
            if record_operation:
                checkpoint()

    def vm_read(arguments):
        # Fixed read-only queries only. Windows WSL needs no SSH config/ACL
        # changes; neither transport grants extra container capabilities.
        from systemd_core import vm_read_command
        command = vm_read_command(arguments, record['vm_read_transport'], systemd_pid=args.vm_systemd_pid)
        return subprocess.run(command, capture_output=True, text=True, encoding='utf-8',
                              errors='replace', timeout=30)

    def collector_readiness():
        collector = {}
        for query in (['test', '-S', '/run/systemd/journal/socket'],
                      ['systemctl', 'is-active', 'systemd-journald.service'],
                      ['systemctl', 'is-active', 'systemd-coredump.socket']):
            response = vm_read(query)
            collector[' '.join(query)] = dict(exit_code=response.returncode, stdout=response.stdout, stderr=response.stderr)
            record['core_collector_readiness'] = collector
            if response.returncode or (query[0] == 'systemctl' and response.stdout.strip() != 'active'):
                raise RuntimeError('VM collector/journald unobservable or inactive; refusing watchdog-enabled lab execution; probe the VM namespace first')

    def no_core(before=None):
        from systemd_stop_timeout import noncrash_observation
        try:
            return noncrash_observation(vm_read,before)
        except Exception:
            if before is not None:
                record['retain_core_evidence'] = True
                record['retained_resources'] = dict(container=client,
                    reason='non-crash stop audit failed/unobservable after timeout; preserve owned fixture',
                    no_core_before=before)
                checkpoint()
            raise

    def core_prepare(container_pids, unit):
        if args.exclude_watchdog_abort:
            raise RuntimeError('abort arming forbidden by --exclude-watchdog-abort')
        from systemd_core import host_pids, policy, proc_pattern, proc_identity
        current = vm_read(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'])
        if current.returncode:
            raise RuntimeError('read-only VM core policy query failed')
        actual = proc_pattern(current.stdout)
        checked_policy = policy(actual, args.approved_lab_core_collector)
        if checked_policy.get('pattern_sha256') != record['core_policy'].get('pattern_sha256'):
            raise RuntimeError('VM core pattern approval hash changed; no abort permitted')
        if actual != record['core_policy']['pattern']:
            raise RuntimeError('VM core policy changed since preflight; no abort permitted')
        boot = vm_read(['cat', '/proc/sys/kernel/random/boot_id'])
        import re
        if boot.returncode or not re.fullmatch(r'[0-9a-f-]{36}', boot.stdout.strip()):
            raise RuntimeError('read-only VM boot identity unavailable')
        clock = vm_read(['date', '+%s'])
        if clock.returncode or not clock.stdout.strip().isdigit():
            raise RuntimeError('read-only VM clock query failed')
        collector_readiness()
        from systemd_core_scope import capture
        scope = capture(host, unit, legacy)
        if scope['main_pid'] != str(container_pids[0]) or not set(map(str, container_pids)) <= set(scope['members']):
            raise RuntimeError('expected main/worker is absent from unit cgroup; no fault armed')
        context = dict(vm='podman-machine-default', boot_id=boot.stdout.strip().replace('-', ''),
                       since=int(clock.stdout.strip())-1,
                       processes=host_pids(raw(['top', client, 'hpid', 'pid']).stdout, scope['members']))
        context['cgroup_at_arm'] = scope
        context['observer_systemd_pid'] = args.vm_systemd_pid
        context['pid_identities'] = {}
        for pid, observer_pid in context['processes'].items():
            status = vm_read(['cat', '/proc/'+observer_pid+'/status'])
            cgroup = vm_read(['cat', '/proc/'+observer_pid+'/cgroup'])
            if status.returncode or cgroup.returncode:
                raise RuntimeError('live observer PID mapping unavailable; refusing to arm abort')
            context['pid_identities'][pid] = proc_identity(status.stdout, cgroup.stdout,
                pid, observer_pid, client, owner)
            if context['pid_identities'][pid]['comm'] != scope['members'][pid]['comm']:
                raise RuntimeError('comm changed during arm-time capture; no fault armed')
        final_scope = capture(host, unit, legacy)
        if final_scope != scope:
            raise RuntimeError('unit cgroup changed before arming; no fault armed')
        # Explicit byte-for-byte snapshot immediately before the caller arms.
        final_pattern = vm_read(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'])
        if final_pattern.returncode or proc_pattern(final_pattern.stdout) != actual:
            raise RuntimeError('shared kernel pattern changed before arming')
        context['pattern_before_hex'] = actual.encode('utf-8').hex()
        before_kernel = vm_read(['mover-kernel-pipe-failures'])
        if before_kernel.returncode or len(before_kernel.stdout) > 1048576:
            raise RuntimeError('kernel log arm-time baseline unavailable')
        context['kernel_before_hashes'] = [hashlib.sha256(line.encode()).hexdigest()
            for line in before_kernel.stdout.splitlines() if line]
        # From the moment a crash is armed, an interrupted audit must retain
        # resources too, not just a successfully detected stored core.
        record['retain_core_evidence'] = True
        record['armed_core_audit'] = context
        record['retained_resources'] = dict(container=client, vm=context['vm'],
            processes=context['processes'], reason='watchdog fault armed, outcome not yet classified; this is not evidence of SIGABRT')
        return context

    def core_check(context, case_result):
        from systemd_core import metadata
        checks = case_result.setdefault('vm_coredump_checks', [])
        # Default to retention before querying: a timeout/parser/SSH failure is
        # not evidence that no core was stored, and must not trigger cleanup.
        record['retain_core_evidence'] = True
        record['retained_resources'] = dict(container=client, vm=context['vm'], processes=context['processes'],
            reason='stored core or unverified core privacy; nothing removed; inspect recorded read-only command')
        from systemd_core import terminal_outcomes, proc_pattern
        after_pattern = vm_read(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'])
        if after_pattern.returncode or proc_pattern(after_pattern.stdout).encode().hex() != context.get('pattern_before_hex'):
            raise RuntimeError('shared kernel core_pattern changed or cannot be verified after abort')
        context['pattern_after_hex'] = proc_pattern(after_pattern.stdout).encode().hex()
        terminal_text = host('journalctl -b --no-pager -o short-monotonic _PID=1 --since=@'+str(context['since'])).stdout
        from systemd_core_scope import untracked_aborts
        extra = untracked_aborts(terminal_text, context['processes'])
        case_result['untracked_abort_pids'] = extra
        if extra:
            raise RuntimeError('an aborted process was outside the arm-time cgroup roster; proof incomplete')
        terminals = terminal_outcomes(terminal_text, context['processes'])
        # A main-PID proof may be available even if a manager's global SIGCHLD
        # record was not retained. Never infer a worker signal from KillMode.
        proof = case_result.get('watchdog_abort')
        if proof and proof.get('events', {}).get('exit', {}).get('signal') == 6:
            terminals[proof['pid']] = dict(classification='core audit required', status=6,
                code=proof['events']['exit']['code'], comm=terminals[proof['pid']].get('comm'), basis=proof)
        case_result['core_terminal_outcomes'] = terminals
        from systemd_core_scope import main_exit
        context['systemd_main_exit'] = main_exit(context, terminals)
        case_result['systemd_main_exit'] = context['systemd_main_exit']
        confirmed = {}
        for pid, outcome in terminals.items():
            if outcome['classification'] == 'core audit required' and outcome.get('status') == 6:
                confirmed[pid] = context['processes'][pid]
        if confirmed:
            record['pending_core_audit'] = dict(context, processes=dict(confirmed))
        for container_pid, vm_pid in context['processes'].items():
            terminal = terminals[container_pid]
            if terminal['classification'] == 'terminal non-core exit':
                checks.append(dict(container_pid=container_pid, vm_pid=vm_pid,
                    audit='not required: proven terminal non-core exit', terminal=terminal))
                continue
            evidence = dict(container_pid=container_pid, vm_pid=vm_pid,
                            boot_id=context['boot_id'], vm=context['vm'], changed=False,
                            stored_core=None, metadata_only=False)
            checks.append(evidence) # Preserve even an interrupted/failed query.
            from systemd_core import audit_coredump, vm_read_command
            until = time.monotonic()+30
            while True:
                try:
                    result = audit_coredump(vm_read, context, container_pid, client, owner, terminal,
                        kernel_approval=args.approved_lab_core_collector,
                        pattern_at_arm=record['core_policy'].get('pattern_sha256'))
                    evidence.update(result)
                    evidence['observer_pid'] = vm_pid
                    evidence['collector_pid'] = result['identity']['collector_pid']
                    evidence['read_only_vm_commands'] = [vm_read_command(query,
                        record['vm_read_transport'], systemd_pid=args.vm_systemd_pid) for query in result['queries']]
                    confirmed[container_pid] = vm_pid # observer PID, not collector PID
                    record['pending_core_audit'] = dict(context, processes=dict(confirmed))
                    break
                except LookupError as error:
                    if hasattr(error, 'diagnostic'):
                        evidence['kernel_diagnostic'] = error.diagnostic
                    if time.monotonic() >= until:
                        reason = str(error)
                        evidence['verification_error'] = reason if len(reason) <= 240 and all(32 <= ord(c) <= 126 for c in reason) else 'core proof incomplete after bounded wait; raw fields withheld'
                        break
                    time.sleep(.5)
                except (ValueError, RuntimeError, AssertionError) as error:
                    reason = str(error)
                    evidence['verification_error'] = reason if len(reason) <= 240 and all(32 <= ord(c) <= 126 for c in reason) else 'core identity/storage proof invalid; raw fields withheld'
                    break
        if any(e.get('stored_core') is not False for e in checks if 'terminal' not in e):
            raise RuntimeError('core storage outcome is unverified or a core was stored; all evidence retained, nothing deleted')
        record.pop('retain_core_evidence', None)
        record.pop('retained_resources', None)
        record.pop('pending_core_audit', None)
        record.pop('armed_core_audit', None)

    def popen(arguments, name):
        if legacy and arguments[:2] == ['exec', client] and arguments[2] != '/usr/local/libexec/enter-228.sh':
            arguments = prefix() + arguments[2:]
        log = (output / (name + '.log')).open('w', encoding='utf-8')
        process = subprocess.Popen(engine + arguments, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        tasks.append((process, log))
        return process

    def spawn(script, name, target=None):
        assert target in {None, client}
        if legacy:
            return popen(prefix() + ['env', 'LD_BIND_NOW=1', 'setpriv', '--no-new-privs',
                         'chroot', '--userspec=1000:1000', '/sles', '/bin/sh', '-eu', '-c', script], name)
        return popen(['exec', '--env', 'LD_BIND_NOW=1', client, 'setpriv', '--no-new-privs',
                      'chroot', '--userspec=1000:1000', '/sles', '/bin/sh', '-eu', '-c', script], name)

    try:
        warm_up_connection(args.connection, record)
        record['kernel_settings'] = {'before': kernel_snapshot(vm_read), 'verified_unchanged': False}
        record['driver_sha256'] = {name: hashlib.sha256((ROOT / 'scripts' / name).read_bytes()).hexdigest()
                                  for name in ['check-systemd-boundaries.py', 'systemd_kernel_settings.py', 'systemd_core.py', 'systemd_runtime.py', 'nfs_runtime.py',
                                               'nfs_binding.py', 'nfs_both.py', 'nfs_bootstrap_state.py',
                                               'systemd/Containerfile', 'systemd/file-mover.service.in']}
        if legacy:
            for name in ['systemd/Containerfile.228', 'systemd/Containerfile.228-approved',
                         'systemd/boot-228-approved.sh', 'systemd/boot-228-inner.sh',
                         'systemd/enter-228.sh', 'systemd/cleanup-228.sh', 'systemd/file-mover-228.service.in']:
                record['driver_sha256'][name] = hashlib.sha256((ROOT / 'scripts' / name).read_bytes()).hexdigest()
        if args.nfs:
            for name in ['systemd_nfs.py', 'nfs_exports.py']:
                record['driver_sha256'][name] = hashlib.sha256((ROOT / 'scripts' / name).read_bytes()).hexdigest()
            record['scope'] = 'Approved 228-equivalent bootstrap; four selected managed stop/death hard-NFS copy cases; distinct tmpfs-backed exports on one controlled server; local state; pinned SLES service userspace. No exact SLES RPM/kernel, independent NAS, RPC settlement, power loss, actual account policy or production NFS/deletion qualification.'
            if args.nfs_suite == 'restart':
                record['scope'] = 'Approved 228-equivalent bootstrap; two selected incomplete-stop/repeated-start/quiet-window/restoration cases at hard-NFS mid-copy; distinct exports on one controlled server, local state and pinned SLES service userspace. Finite restart observations only; no exact SLES RPM/kernel, independent NAS, RPC settlement, power loss, actual account/persistence or production NFS/deletion qualification.'
        if args.build_modern_fixture:
            raw(['build', '--platform=linux/amd64', '-t', 'localhost/background-file-mover-systemd-modern',
                 '-f', str(ROOT / 'scripts/systemd/Containerfile.modern'), str(ROOT / 'scripts/systemd')], timeout=1200)
        image = ('localhost/background-file-mover-systemd228-approved' if legacy else
                 'localhost/background-file-mover-systemd-modern' if args.manager == 'modern' else
                 'localhost/background-file-mover-systemd')
        record['image'] = json.loads(raw(['image', 'inspect', image]).stdout)[0]
        # All executions use the immutable local image ID, never the mutable tag.
        image = record['image']['Id']
        raw(['run', '--rm', '--systemd=false', '--network=none', '--cap-drop=all',
             READ_ONLY_PROC_SYS, image, '/bin/sh', '-eu', '-c', MASK_CHECK])
        record['kernel_boot_helpers_masked'] = True
        if args.manager == 'modern':
            pin = 'quay.io/fedora/fedora@sha256:b2c3801cd30486a10b95a6cc8e1de0d4b5f41d0bca5527569ddc76638551f838'
            assert record['image']['Config']['Labels']['file-mover.manager-base'] == pin
            record['official_manager_base'] = pin
            record['scope'] = 'Pinned modern Fedora manager image ID with recorded RPMs; gated SLES application root; private PID/cgroup namespace and local fixture storage; not vendor SLES/kernel or host deployment qualification'
        if args.suite == 'notify':
            names = ['systemd_runtime.py', 'systemd_acceptance.py', 'systemd_stop_timeout.py', 'bundle/stage-unit.sh', 'bundle/verify-unit.sh', 'bundle/file-mover.service.d/99-file-mover-stop-timeout.conf', 'systemd_history.py', 'systemd_tls_admin.py', 'systemd_core.py', 'systemd_kernel_core.py', 'systemd_cleanup.py', 'probe-systemd-vm.py', 'nfs_fixture_contract.py',
                     'systemd/Containerfile.modern', 'bundle/file-mover.service.in']
            for name in names:
                record['driver_sha256'][name] = hashlib.sha256((ROOT/'scripts'/name).read_bytes()).hexdigest()
        if args.suite == 'notify':
            pattern = raw(['run', '--rm', '--network=none', '--cap-drop=all', '--cgroupns=private',
                           image, '/usr/bin/od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern']).stdout
            from systemd_core import policy, proc_pattern
            pattern = proc_pattern(pattern)
            record['core_policy'] = dict(pattern=pattern, limit_core=0, changed=False)
            record['exclude_watchdog_abort'] = args.exclude_watchdog_abort
            if args.exclude_watchdog_abort:
                record['core_policy'].update(abort_armed=False, approval_required=False,
                    reason='user decision 2026-12-01: deliberate abort cases excluded; collector storage unverified')
            else:
                record['core_policy'].update(policy(pattern, args.approved_lab_core_collector))
            record['core_policy']['vm'] = 'podman-machine-default'
            record['core_policy']['vm_read_transport'] = record['vm_read_transport']
            record['core_policy']['vm_systemd_pid'] = args.vm_systemd_pid
            record['core_policy']['podman_connection'] = args.connection
            boot = vm_read(['cat', '/proc/sys/kernel/random/boot_id'])
            kernel = vm_read(['uname', '-r'])
            if boot.returncode or kernel.returncode:
                raise RuntimeError('VM collector kernel/boot identity unavailable')
            record['core_policy']['vm_boot_id'] = boot.stdout.strip().replace('-', '')
            record['core_policy']['vm_kernel'] = kernel.stdout.strip()
            record['core_policy']['kernel_setting_scope'] = 'shared WSL2 kernel, including other WSL distributions; no sysctl changed'
            record['core_policy']['collector_owner'] = 'Podman VM systemd-coredump shared by both manager profiles'
            record['core_policy']['evidence_label'] = ('collector storage unverified; no deliberate abort armed'
                if args.exclude_watchdog_abort else 'lab collector observed; not target core-privacy policy')
            if not args.exclude_watchdog_abort:
                collector_readiness() # Before any deliberately armed abort fixture.
        if legacy:
            base = json.loads(raw(['image', 'inspect', 'localhost/background-file-mover-systemd228']).stdout)[0]
            record['fixture_base_image'] = base
            layers = base['RootFS']['Layers']
            assert record['image']['RootFS']['Layers'][:len(layers)] == layers
            assert record['image']['Config']['Cmd'] == ['/usr/local/libexec/boot-228-approved.sh']
            before = raw(['run', '--rm', '--network=none', '--cap-drop=all', '--cgroupns=host',
                          'localhost/background-file-mover-systemd228', '/bin/cat', '/proc/self/cgroup'])
            record['pre_bootstrap_cgroups'] = before.stdout
            if 'name=systemd' in before.stdout:
                raise RuntimeError('Refusing existing legacy hierarchy before creating a fixture')
        record['container_arguments'] = ['--systemd=always', '--cgroupns=' + ('host' if legacy else 'private'), '--privileged', '--network=none']
        # Every suite boots against the same read-only kernel boundary.
        record['container_arguments'].append(READ_ONLY_PROC_SYS)
        if args.nfs:
            from systemd_nfs import Lab
            lab = Lab(raw, record)
            lab.create()
            record['container_arguments'] = [('--network=' + lab.network) if a == '--network=none' else a
                                             for a in record['container_arguments']]
        owner = uuid.uuid4().hex if legacy else None
        if legacy:
            record['cgroup_owner_nonce'] = owner
        client = raw(['create', *record['container_arguments'], *(['--env=FILE_MOVER_CGROUP_OWNER=' + owner] if legacy else []), image]).stdout.strip()
        record['container'] = client
        checkpoint() # Exact immutable image/container/nonce before starting fixture.
        raw(['start', client])
        boot_until = time.monotonic() + (120 if args.suite == 'notify' else 60)
        for _ in range(480 if args.suite == 'notify' else 40):
            assert time.monotonic() < boot_until, 'manager boot deadline expired'
            ready = host('systemctl show --property=Version' + ('' if legacy else ' --value'), check=False,
                         timeout=5 if args.suite == 'notify' else 45)
            if ready.returncode == 0:
                break
            time.sleep(.25)
        else:
            raise RuntimeError('systemd manager did not start')
        record['manager_version'] = ready.stdout.strip().removeprefix('Version=')
        if args.manager == 'modern':
            import re
            assert int(re.match(r'^[0-9]+', record['manager_version'])[0]) >= 262
        else:
            assert record['manager_version'].startswith('228' if legacy else '252')
        record['manager_os'] = host('cat /etc/os-release').stdout
        record['manager_packages'] = host('rpm -qa | sort' if legacy or args.manager == 'modern' else 'dpkg-query -W').stdout.splitlines()
        record['manager_glibc'] = host('getconf GNU_LIBC_VERSION').stdout.strip()
        if legacy:
            assert 'VERSION_ID="42.3"' in record['manager_os']
            assert 'systemd-228-71.1.x86_64' in record['manager_packages']
            record['service_account'] = host('getent passwd mover; getent group mover; id mover').stdout
            assert host('id -u mover; id -g mover').stdout.splitlines() == ['1000', '1000']
        record['kernel'] = host('uname -r').stdout.strip()
        if args.suite == 'notify':
            record['machine'] = host('uname -m').stdout.strip()
            assert record['machine'] == 'x86_64', 'native x86_64 Podman VM required for pinned SLES artifacts'
        record['cgroups'] = host('cat /proc/1/cgroup; stat -f -c %t /sys/fs/cgroup' + (' /sys/fs/cgroup/systemd' if legacy else '')).stdout.splitlines()
        assert record['cgroups'][-1] == ('27e0eb' if legacy else '63677270')
        assert host('cat /proc/1/comm').stdout.strip() == 'systemd'
        if legacy:
            outer = host('cat /run/fm-outer-cgroup-namespace').stdout.strip()
            inner = host('readlink /proc/1/ns/cgroup').stdout.strip()
            helper = host('readlink /proc/self/ns/cgroup').stdout.strip()
            assert inner == helper and inner != outer
            assert host('test ! -d /sys/fs/cgroup/systemd/$(cat /run/fm-owned-cgroup-name); test ! -e /run/fm-cgroup-bootstrap/cgroup.procs', check=False).returncode == 0
            assert record['manager_glibc'] == 'glibc 2.22'
            record['cgroup_namespaces'] = dict(bootstrap_outer=outer, manager=inner, helper=helper)
            record['namespace_root_view'] = host('cat /proc/self/cgroup').stdout
            record['executed_helper_sha256'] = {}
            for helper_name in ['boot-228-approved.sh', 'boot-228-inner.sh', 'enter-228.sh', 'cleanup-228.sh']:
                digest = host('sha256sum /usr/local/libexec/' + helper_name).stdout.split()[0]
                assert digest == record['driver_sha256']['systemd/' + helper_name]
                record['executed_helper_sha256'][helper_name] = digest
        host('mount -t proc proc /sles/proc; mount --rbind /dev /sles/dev')
        if args.suite == 'notify':
            # RootDirectory must see this manager's real borrowed notify socket.
            # This bind is confined to the disposable container's mount namespace.
            host('mkdir -p /sles/run/systemd; test -S /run/systemd/notify; touch /sles/run/systemd/notify; mount --bind /run/systemd/notify /sles/run/systemd/notify')
            record['notify_socket_bind'] = '/run/systemd/notify -> /sles/run/systemd/notify (fixture only)'
        record['service_os'] = execute('cat /etc/os-release').stdout
        record['service_glibc'] = execute('getconf GNU_LIBC_VERSION').stdout.strip()
        assert record['service_glibc'] == 'glibc 2.22' and 'VERSION_ID="12.5"' in record['service_os']
        assert execute('readlink /proc/self/ns/pid').stdout == host('readlink /proc/self/ns/pid').stdout
        hashes = {}
        for gate, report in zip(gates, reports):
            for profile, details in report['profiles'].items():
                artifact = next(a for a in details['artifacts'] if not a['test'])
                local = gate / artifact['name']
                assert hashlib.sha256(local.read_bytes()).hexdigest() == artifact['sha256']
                key = ('' if report['build_mode'] == 'production' else 'qualification-') + profile
                hashes[key] = artifact['sha256']
                run(['cp', str(local), client + ':/tmp/' + key])
                execute('chmod 755 /tmp/' + key)
                # v252 verify checks executable existence in the manager root.
                # Execution still uses RootDirectory; mapped libc is asserted.
                host(f'test ! -e /tmp/{key}; ln -s /sles/tmp/{key} /tmp/{key}')
        record['artifacts'] = hashes
        if lab:
            lab.mount(client, prefix, execute)
        if legacy:
            boot_logs = raw(['logs', client]).stdout
            assert ('FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+owner) in boot_logs.splitlines(), 'missing owned bootstrap attestation'
            record['bootstrap_ownership_attested'] = True
        checkpoint() # All executed helper hashes and ownership attestation before cases.
        from nfs_runtime import run_runtime
        from systemd_runtime import exercise
        run_runtime(run, execute, spawn, lab.restore if lab else lambda: None, lab.server if lab else None,
                    output, client, hashes, record['cases'],
                    case_runner=lambda Case: exercise(Case, host, execute, spawn, popen, output, client, record, nfs_lab=lab,
                        **({'copy': run, 'stdin_exec': stdin_exec, 'core_prepare': core_prepare, 'core_check': core_check, 'checkpoint': checkpoint, 'no_core': no_core} if args.suite == 'notify' else {})))
        if args.suite == 'notify':
            from systemd_acceptance import matrix_status
            record['status'] = matrix_status(record)
        else:
            expected = (2 if args.nfs_suite == 'restart' else 4) if lab else 10
            assert len(record['cases']) == expected and all(c['passed'] for c in record['cases'])
            record['status'] = 'PASSED'
    except Exception as error:
        record.update(error=f'{type(error).__name__}: {error}', traceback=traceback.format_exc())
    finally:
        if client:
            can_remove = not record.get('retain_core_evidence', False)
            if lab:
                try:
                    lab.unmount(host)
                    record['nfs_unmounted'] = True
                except Exception as error:
                    can_remove = False
                    record['cleanup_errors'].append('NFS teardown unconfirmed; retaining resources: ' + str(error))
            try:
                record['final_journal'] = host('journalctl -b --no-pager -o short-monotonic', check=False, timeout=15).stdout
            except Exception as error:
                record['journal_capture_error'] = str(error)
            try:
                logs = raw(['logs', client], check=False, timeout=10)
                record['boot_logs'] = logs.stdout + logs.stderr
                if legacy:
                    record['bootstrap_ownership_attested'] = ('FILE_MOVER_OWNED_CGROUP=file-mover-owned-' + owner) in record['boot_logs'].splitlines()
            except Exception as error:
                record['boot_log_capture_error'] = str(error)
            try:
                if can_remove:
                    result = raw(['rm', '--force', client], check=False, timeout=60)
                    if result.returncode:
                        can_remove = False
                        record['cleanup_errors'].append(result.stderr)
            except Exception as error:
                record['cleanup_errors'].append(str(error))
                can_remove = False
            if lab:
                if can_remove:
                    try:
                        lab.remove()
                    except Exception as error:
                        record['cleanup_errors'].append(str(error))
                else:
                    record['recovery_resources'] = dict(client=client, **record.get('nfs_resources', {}))
            if legacy and can_remove:
                try:
                    if record.get('bootstrap_ownership_attested'):
                        cleanup = raw(['run', '--rm', '--network=none', '--privileged', '--cgroupns=host',
                                       image, '/usr/local/libexec/cleanup-228.sh', record['cgroup_owner_nonce']], check=False)
                        record['owned_cgroup_cleanup'] = dict(exit_code=cleanup.returncode, stdout=cleanup.stdout, stderr=cleanup.stderr)
                        if cleanup.returncode:
                            record['cleanup_errors'].append(cleanup.stderr or cleanup.stdout)
                    else:
                        record['owned_cgroup_cleanup'] = dict(exit_code=None, stdout='Not attached: bootstrap did not attest creation of its owned subtree', stderr='')
                    probe = raw(['run', '--rm', '--network=none', '--cap-drop=all', '--cgroupns=host',
                                 'localhost/background-file-mover-systemd228', '/bin/cat', '/proc/self/cgroup'])
                    record['post_cleanup_cgroups'] = probe.stdout
                    if 'name=systemd' in probe.stdout:
                        record['cleanup_errors'].append('Legacy hierarchy remains after fixture cleanup')
                except Exception as error:
                    record['cleanup_errors'].append(str(error))
        elif lab:
            try:
                lab.remove()
            except Exception as error:
                record['cleanup_errors'].append(str(error))
        for process, log in tasks:
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill(); process.wait(timeout=5)
            log.close()
        if 'kernel_settings' in record:
            try:
                record['kernel_settings']['after'] = kernel_snapshot(vm_read)
                compare_kernel(record['kernel_settings']['before'], record['kernel_settings']['after'])
                record['kernel_settings']['verified_unchanged'] = True
            except Exception as error:
                record['cleanup_errors'].append('kernel settings verification failed: ' + str(error))
        if record['cleanup_errors']:
            record['status'] = 'FAILED'
        (output / 'report.json').write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8')
        print(f"{record['status']}: {output}", flush=True)
        if 'error' in record:
            print(record['error'], flush=True)
    return 0 if record['status'] == 'PASSED' else 1


if __name__ == '__main__':
    raise SystemExit(main())
