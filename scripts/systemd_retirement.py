"""Explicit retirement of known pre-snapshot fixtures. Never acceptance evidence."""
import re

from systemd_core import PATTERN, PATTERN_SHA256, policy, proc_pattern, terminal_outcomes, CORE_FIELDS, CORE_MESSAGE
from systemd_kernel_core import KERNEL_READ, STORE_READ, ENTRY_STORE_READ

LABEL = 'pre-snapshot fixture retired; NOT acceptance evidence; arm-time roster unavailable'
# Published driver bytes before 7995a5d introduced arm-time cgroup capture.
# SHA membership, not merely a missing field, prevents a current failed run
# from masquerading as an old report. No Git/network access needed at runtime.
PRE_SNAPSHOT = {
    'e3c4490f7369896ae78ea11f9d846e0fa9ef0d69e60734c7dd66872c6aeddb66': '4c4f32b4',
    '7de85dcd7edc56ad991da06c39d38a73f33440029e7e04347077f9b736b3772a': '4b6ecfc2/d6a75655/3bfa3fac',
    '6fcbe6ad85bb14dc27198b4e1c9e206c7da1551a1cf836ad04d3b04af7949167': '14293251',
    '05b117d95b87f1ae864a5fe9c9d8039c68da7bb4fe38b4a5b70d45ed42c8dbeb': 'b35e2cee',
    '5b61fe06fc57c34f89e3494b4f947638989207e2ea628bc1a78365864cbcc5ab': '0938a66b',
}


def has_roster(value):
    if isinstance(value, dict):
        return 'cgroup_at_arm' in value or any(has_roster(v) for v in value.values())
    if isinstance(value, list):
        return any(has_roster(v) for v in value)
    return False


def eligibility(report):
    assert report.get('status') == 'FAILED', 'retirement is only for failed retained fixtures'
    assert not has_roster(report), 'arm-time roster field exists; pre-snapshot retirement refused'
    digest = report.get('driver_sha256', {}).get('check-systemd-boundaries.py')
    assert digest in PRE_SNAPSHOT, 'driver is not a recognized published pre-snapshot version'
    assert report.get('retain_core_evidence') is True, 'report does not retain an unresolved fixture'
    context = report.get('armed_core_audit') or report.get('pending_core_audit')
    assert isinstance(context, dict) and context.get('processes'), 'missing original audit identity'
    assert isinstance(context['processes'], dict) and len(context['processes']) <= 256, 'invalid original process map'
    assert all(re.fullmatch(r'[1-9][0-9]*', pid) and isinstance(hpid, str) and re.fullmatch(r'[1-9][0-9]*', hpid)
               for pid, hpid in context['processes'].items()), 'invalid original process identifiers'
    assert context.get('vm') == 'podman-machine-default', 'wrong original VM'
    assert isinstance(context.get('since'), int) and context['since'] > 0, 'invalid original since'
    assert re.fullmatch(r'[0-9a-f]{32}', context.get('boot_id', '')), 'invalid original boot'
    journal = report.get('final_journal')
    assert isinstance(journal, str) and journal and len(journal) <= 16777216, 'original manager journal missing or exceeds bound'
    pids = set()
    for line in journal.splitlines():
        if 'systemd[1]:' not in line:
            continue
        match = re.search(r'Child ([1-9][0-9]*) \([^\r\n]*\) died \(code=(killed|dumped), status=([0-9]+)/', line)
        if not match:
            continue
        assert match[2] != 'dumped', 'original journal contains a dumped process; retirement refused'
        if match[3] == '6':
            pids.add(match[1])
    assert pids and len(pids) <= 256, 'no bounded reported SIGABRT process set'
    # The original pending processes must each have a known terminal outcome;
    # extra reported aborts are included even if the old mapper missed them.
    from systemd_core_scope import untracked_aborts
    assert not untracked_aborts(journal, pids), 'unresolved abort/dump signals outside the reported killed-ABRT set'
    terminals = terminal_outcomes(journal, pids | set(context['processes']))
    for pid in context['processes']:
        assert terminals[pid]['classification'] != 'unknown', 'original pending PID outcome is unknown'
        assert terminals[pid]['classification'] == 'terminal non-core exit' or pid in pids, 'pending PID has an unresolved core outcome'
    aborted = {}
    for pid in sorted(pids, key=int):
        row = terminals[pid]
        assert row.get('code') == 'killed' and row.get('status') == 6, 'ambiguous original SIGABRT outcome'
        assert re.fullmatch(r'[ -~]{1,15}', row.get('comm', '')), 'missing original terminal comm'
        aborted[pid] = row
    return context, aborted, PRE_SNAPSHOT[digest]


def kernel_lines(text, aborted):
    assert len(text) <= 1048576, 'kernel retirement evidence exceeds bound'
    found = {pid: [] for pid in aborted}
    for line in text.splitlines():
        if not line:
            continue
        entry = re.fullmatch(r'\[\s*([0-9]+\.[0-9]{1,6})\]\s*(.*)', line)
        assert entry, 'unrecognized kernel evidence format'
        body = entry[2]
        assert not body.startswith('Core dump '), 'PID-less kernel coredump format is ambiguous'
        header = re.match(r'coredump: ([1-9][0-9]*)\(', body)
        assert header, 'kernel coredump message has no usable PID'
        pid = header[1]
        if pid not in aborted:
            continue
        expected = 'coredump: '+pid+'('+aborted[pid]['comm']+'): |/usr/lib/systemd/systemd-coredump pipe failed'
        assert body == expected, 'kernel text/comm differs for a reported aborted PID'
        found[pid].append(dict(line=line, kernel_timestamp=entry[1], container_pid=pid,
                              comm=aborted[pid]['comm'], reported_terminal=aborted[pid]))
    assert all(len(rows) == 1 for rows in found.values()), 'missing or ambiguous kernel proof for a reported aborted PID'
    return [found[pid][0] for pid in sorted(found, key=int)]


def verify(report, read, approved, evidence):
    context, aborted, revision = eligibility(report)
    policy(report['core_policy']['pattern'], approved)
    assert report['core_policy'].get('pattern_sha256') == PATTERN_SHA256, 'original approved pattern hash differs'
    assert context['boot_id'] == report['core_policy']['vm_boot_id'], 'original boot identities differ'
    evidence.update(retirement_requested=True, acceptance_evidence=False, retirement_complete=False,
        retirement_label=LABEL, pre_snapshot_revision=revision,
        retirement_limitations=['arm-time roster unavailable', 'no frozen arm-time proc comm or kernel baseline',
            'known reported terminal PIDs only; no acceptance claim; printk timestamps not converted to historical realtime'])
    proof = evidence.setdefault('retirement_verification', dict(queries=[]))
    def checked(query):
        proof['queries'].append(query)
        response = read(query)
        assert response.returncode == 0, 'read-only retirement verification failed; nothing removed'
        return response.stdout
    def check_policy():
        actual = proc_pattern(checked(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern']))
        assert actual == PATTERN == report['core_policy']['pattern'], 'core_pattern bytes changed; nothing removed'
        boot = checked(['cat', '/proc/sys/kernel/random/boot_id']).strip().replace('-', '')
        assert boot == context['boot_id'], 'VM boot changed; nothing removed'
        return dict(pattern_hex=actual.encode().hex(), boot_id=boot)
    proof['before'] = check_policy()
    proof['reported_aborts'] = aborted
    proof['kernel'] = kernel_lines(checked([KERNEL_READ]), aborted)
    proof['kernel_view'] = 'VM entry namespace; current boot; exact unique local-PID/comm lines; not acceptance timing evidence'
    # Retirement intentionally checks *all time since the old since*, without
    # the five-minute acceptance cutoff. A later stored core also blocks it.
    since, boot = '--since=@'+str(context['since']), '_BOOT_ID='+context['boot_id']
    query = ['journalctl','--no-pager',since,'--lines=1','--output=json','--output-fields='+CORE_FIELDS,CORE_MESSAGE,boot]
    assert not checked(query).strip(), 'coredump journal records exist since original report; retirement refused'
    proof['collector_records_since'] = 'none'
    query = ['coredumpctl', '--no-pager', since, 'list', boot]
    proof['queries'].append(query)
    absent = read(query)
    text = (absent.stdout+getattr(absent, 'stderr', '')).strip()
    assert ((absent.returncode in (0,1) and re.fullmatch(r'No coredumps found\.?', text))
            or (absent.returncode == 0 and absent.stdout.strip() == '[]' and not getattr(absent,'stderr','').strip())), 'coredumpctl records/access error since original report; retirement refused'
    proof['coredumpctl'] = dict(since=context['since'], boot_id=context['boot_id'], records='none',
                                exit_code=absent.returncode, output=text)
    proof['directories'] = {}
    for marker in (STORE_READ, ENTRY_STORE_READ):
        value = checked([marker]).strip()
        assert value in ('empty','absent'), 'core directory not verified empty/absent; retirement refused'
        proof['directories'][marker] = value
    proof['after'] = check_policy()
    proof['verified'] = True
