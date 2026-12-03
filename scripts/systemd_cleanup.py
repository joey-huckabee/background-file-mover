"""Report-bound cleanup of one already-owned 228 notify fixture; no repair mode."""
import hashlib
from pathlib import Path
import re

from systemd_core import CONNECTION, VM, metadata, policy, terminal_outcomes, audit_coredump

ROOT = Path(__file__).resolve().parents[1]
HELPERS = ('boot-228-approved.sh', 'boot-228-inner.sh', 'enter-228.sh', 'cleanup-228.sh')


def image_id(value):
    """Podman inspect may return the same immutable ID with or without prefix."""
    assert isinstance(value, str) and re.fullmatch(r'(?:sha256:)?[0-9a-f]{64}', value), 'immutable image ID required'
    return value.removeprefix('sha256:')


def cleanup_identity(report):
    assert report['manager_profile'] == '228' and report['suite'] == 'notify', 'only 228 notify reports are supported'
    assert report['broader_bootstrap_acknowledged'] is True and not report['nfs_requested'], 'wrong fixture boundary'
    container, nonce, image = report['container'], report['cgroup_owner_nonce'], report['image']['Id']
    assert re.fullmatch(r'[0-9a-f]{64}', container), 'full owned container ID required'
    assert re.fullmatch(r'[0-9a-f]{32}', nonce), 'invalid owner nonce'
    image = image_id(image)
    assert report['bootstrap_ownership_attested'] is True, 'missing original bootstrap attestation'
    for name in HELPERS:
        digest = hashlib.sha256((ROOT/'scripts/systemd'/name).read_bytes()).hexdigest()
        assert report['driver_sha256']['systemd/'+name] == digest, 'bootstrap helper source changed'
        assert report['executed_helper_sha256'][name] == digest, 'original executed helper mismatch'
    return container, nonce, image


def require_no_core_termination(text):
    # A checkpoint taken before interruption cannot predict a later crash.
    # Positive evidence of any core-producing termination always blocks cleanup.
    assert text.strip() and 'systemd[1]' in text, 'live manager journal unavailable; nothing removed'
    assert not re.search(r'code=dumped|status=(?:4|5|6|7|8|11|31)/(?:ILL|TRAP|ABRT|IOT|BUS|FPE|SEGV|SYS)\b|with signal SIG(?:ABRT|IOT|ILL|TRAP|BUS|FPE|SEGV|SYS)\b', text), 'core-producing termination observed after checkpoint; accepted collector proof required; nothing removed'


def cleanup(report, raw, vm_read, approved, evidence, *, retire_pre_snapshot=False, checkpoint=None):
    """Verify pending core audits before removing anything; preserve old report."""
    container, nonce, image = cleanup_identity(report)
    if retire_pre_snapshot:
        from systemd_retirement import eligibility
        eligibility(report) # Reject new/post-snapshot reports before any VM query.
    p = report['core_policy']
    assert p['vm'] == VM and p['podman_connection'] == CONNECTION, 'wrong VM connection'
    policy(p['pattern'], approved)
    evidence.update(container=container, owner_nonce=nonce, image=image, changed_sysctls=False)
    from systemd_core import proc_pattern
    pattern = vm_read(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'])
    assert pattern.returncode == 0 and proc_pattern(pattern.stdout) == p['pattern'], 'live collector changed'
    policy(proc_pattern(pattern.stdout), approved)
    boot = vm_read(['cat', '/proc/sys/kernel/random/boot_id'])
    assert boot.returncode == 0 and boot.stdout.strip().replace('-', '') == p['vm_boot_id'], 'VM boot identity changed'
    import json
    actual = json.loads(raw(['inspect', container]).stdout)[0]
    assert actual['Id'] == container and image_id(actual['Image']) == image, 'container identity differs from report'
    assert 'FILE_MOVER_CGROUP_OWNER='+nonce in actual['Config']['Env'], 'container nonce differs'
    evidence['container_before'] = actual
    captured_logs = raw(['logs', container])
    logs = captured_logs.stdout+captured_logs.stderr
    assert 'FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+nonce in logs.splitlines(), 'live bootstrap attestation absent'
    evidence['boot_logs'] = logs
    if report.get('recovery_checkpoint_version') == 1:
        assert report.get('exclude_watchdog_abort') is True, 'interrupted checkpoint cleanup requires explicit partial mode'
        assert actual['State']['Running'], 'interrupted checkpoint needs a live manager journal; nothing removed'
        current_journal = raw(['exec', container, '/usr/local/libexec/enter-228.sh',
            'journalctl', '-b', '--no-pager', '-o', 'short-monotonic', '_PID=1', '+', '_TRANSPORT=kernel'], timeout=60).stdout
        evidence['post_checkpoint_journal'] = current_journal
        require_no_core_termination(current_journal)
    pending = report.get('armed_core_audit') or report.get('pending_core_audit')
    if retire_pre_snapshot:
        from systemd_retirement import verify
        verify(report, vm_read, approved, evidence)
    elif report.get('retain_core_evidence'):
        assert pending, 'retention has no verifiable pending core audit; nothing removed'
        assert pending['vm'] == VM and pending['boot_id'] == p['vm_boot_id'], 'pending core VM differs'
        assert isinstance(pending['since'], int) and pending['since'] > 0, 'invalid core audit window'
        assert pending['processes'], 'missing pending process set'
        from systemd_core_scope import validate
        evidence['cgroup_at_arm'] = validate(pending)
        evidence['core_audit'] = []
        terminals = terminal_outcomes('', pending['processes'])
        if actual['State']['Running']:
            scoped = raw(['exec', container, '/usr/local/libexec/enter-228.sh',
                'journalctl', '-b', '--no-pager', '-o', 'short-monotonic', '_PID=1',
                '--since=@'+str(pending['since'])]).stdout
            from systemd_core_scope import untracked_aborts
            extra = untracked_aborts(scoped, pending['processes'])
            evidence['untracked_abort_pids'] = extra
            assert not extra, 'untracked aborted processes; complete proof unavailable; nothing removed'
            terminals = terminal_outcomes(scoped, pending['processes'])
        evidence['core_terminal_outcomes'] = terminals
        from systemd_core_scope import main_exit
        # Preserve the exit evidence even if no coredump/pipe proof can pass.
        if terminals[pending['cgroup_at_arm']['main_pid']].get('status') == 6:
            evidence['systemd_main_exit'] = main_exit(pending, terminals)
        for pid, hpid in pending['processes'].items():
            assert re.fullmatch(r'[1-9][0-9]*', pid) and re.fullmatch(r'[1-9][0-9]*', hpid), 'invalid owned PID'
            if terminals[pid]['classification'] == 'terminal non-core exit':
                evidence['core_audit'].append(dict(container_pid=pid, vm_pid=hpid,
                    audit='not required: proven terminal non-core exit', terminal=terminals[pid]))
                continue
            check = audit_coredump(vm_read, pending, pid, container, nonce, terminals[pid],
                kernel_approval=approved, pattern_at_arm=p.get('pattern_sha256'))
            evidence['core_audit'].append(dict(container_pid=pid, observer_pid=hpid,
                collector_pid=check['identity']['collector_pid'], **check))
            assert check['stored_core'] is False, 'stored core: nothing removed'
    # No sysctls, no PID signalling outside the owned disposable container, no
    # deletion of VM coredump records/files or original report. Force-removal
    # ends only this nonce-attested container, as in the ordinary runner cleanup.
    if actual['State']['Running']:
        evidence['journal'] = raw(['exec', container, '/usr/local/libexec/enter-228.sh',
            'journalctl', '-b', '--no-pager', '-o', 'short-monotonic']).stdout
    evidence['stage'] = 'verified; owned teardown pending'
    evidence['status'] = 'RETIREMENT_VERIFIED_PENDING_TEARDOWN' if retire_pre_snapshot else 'CLEANUP_VERIFIED_PENDING_TEARDOWN'
    if checkpoint:
        checkpoint() # Durable new JSON before the first destructive action.
    raw(['rm', '--force', container], timeout=60)
    evidence['owned_container_removed'] = True
    evidence['stage'] = 'owned container removed; empty-cgroup release pending'
    if checkpoint:
        checkpoint()
    result = raw(['run', '--rm', '--pull=never', '--network=none', '--privileged', '--cgroupns=host',
                  image, '/usr/local/libexec/cleanup-228.sh', nonce], check=False, timeout=60)
    evidence['owned_cgroup_cleanup'] = dict(exit_code=result.returncode, stdout=result.stdout, stderr=result.stderr)
    assert result.returncode == 0, 'owned cgroup cleanup refused; see bounded helper result'
    probe = raw(['run', '--rm', '--pull=never', '--network=none', '--cap-drop=all', '--cgroupns=host',
                 image, '/bin/cat', '/proc/self/cgroup'])
    evidence['post_cleanup_cgroups'] = probe.stdout
    assert 'name=systemd' not in probe.stdout, 'legacy hierarchy remains; no broader cleanup attempted'

    evidence['stage'] = 'owned teardown and hierarchy-release verified'
    if retire_pre_snapshot:
        from systemd_retirement import LABEL
        evidence['retirement_complete'] = True
        evidence['label'] = LABEL
