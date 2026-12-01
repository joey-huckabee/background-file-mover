"""Synthetic lab-only no-core proof from a failed kernel pipe-helper exec.

This is distinct from collector Storage:none. No command writes or clears the
kernel log, starts a collector, changes a sysctl or removes a file.
"""
import json
import re
from decimal import Decimal

from systemd_core import PATTERN, PATTERN_SHA256, policy, proc_pattern, core_record_query

KERNEL_FIELDS = 'MESSAGE,_BOOT_ID,__REALTIME_TIMESTAMP,_SOURCE_BOOTTIME_TIMESTAMP,_SOURCE_MONOTONIC_TIMESTAMP'
KERNEL_GREP = r'^(coredump: |Core dump )'
KERNEL_READ = 'mover-kernel-pipe-failures'
STORE_READ = 'mover-core-store-check'
ENTRY_STORE_READ = 'mover-entry-core-store-check'

KERNEL_SCRIPT = r'''messages=$(dmesg --color=never --time-format=raw) || exit 78
printf '%s\n' "$messages" | grep -E '(coredump: |Core dump )'
r=$?; test "$r" = 0 || test "$r" = 1
'''
STORE_SCRIPT = r'''parent=/
for component in var lib systemd coredump; do
    if test "$parent" = /; then child=/$component; else child=$parent/$component; fi
    named=$(find "$parent" -mindepth 1 -maxdepth 1 -name "$component" -print) || exit 78
    if test -z "$named"; then echo absent; exit 0; fi
    test "$named" = "$child" && test ! -L "$child" && test -d "$child" || exit 78
    parent=$child
done
entry=$(find "$parent" -mindepth 1 -maxdepth 1 -print -quit) || exit 78
test -z "$entry" || exit 79
echo empty
'''


def command(arguments):
    if arguments == [KERNEL_READ]:
        return ['sh', '-c', KERNEL_SCRIPT], True
    if arguments in ([STORE_READ], [ENTRY_STORE_READ]):
        return ['sh', '-c', STORE_SCRIPT], arguments == [ENTRY_STORE_READ]
    return None, False


def journal_query(context):
    base = core_record_query(context)
    return ['journalctl', '--no-pager', base[2], base[3], '--output=json',
            '--output-fields='+KERNEL_FIELDS, '_TRANSPORT=kernel', base[7], '--grep='+KERNEL_GREP]


def unique_fields(pairs):
    values = {}
    for key, value in pairs:
        if key in values:
            raise ValueError('duplicate kernel evidence field')
        values[key] = value
    return values


def match_failure(dmesg, journal, context, pid, terminal):
    """Tie a namespace-local PID's exact printk line to real armed-window time.

    printk time is not assumed equal to journal CLOCK_MONOTONIC (suspend/time
    namespaces differ). journald retains the printk source boot timestamp;
    require that exact timestamp plus journal realtime inside the armed window.
    """
    if terminal.get('status') != 6 or terminal.get('classification') != 'core audit required':
        raise ValueError('kernel proof requires an independently confirmed SIGABRT')
    if len(dmesg) > 1048576 or len(journal) > 1048576:
        raise ValueError('kernel proof exceeds bound')
    from systemd_core_scope import validate
    scope = validate(context)
    expected = scope['members'][str(pid)]['comm']
    if terminal.get('code') != 'killed':
        raise ValueError('dumped/unknown terminal code contradicts a kernel pipe failure')
    main = context.get('systemd_main_exit', {})
    if main.get('ExecMainCode') != 2 or main.get('ExecMainStatus') != 6 or main.get('main_pid') != scope['main_pid']:
        raise ValueError('kernel proof requires systemd ExecMainCode=2, ExecMainStatus=6')
    baseline = context.get('kernel_before_hashes')
    if not isinstance(baseline, list) or any(not re.fullmatch(r'[0-9a-f]{64}', v) for v in baseline):
        raise ValueError('missing/invalid arm-time kernel log baseline')
    rows = []
    try:
        for line in journal.splitlines():
            if line.strip():
                row = json.loads(line, object_pairs_hook=unique_fields)
                if not isinstance(row, dict) or any(not isinstance(v, str) for v in row.values()):
                    raise ValueError()
                rows.append(row)
                if len(rows) > 256:
                    raise ValueError()
    except (ValueError, TypeError):
        raise ValueError('invalid kernel journal evidence (raw data withheld)') from None
    message = 'coredump: '+str(pid)+'('+expected+'): |/usr/lib/systemd/systemd-coredump pipe failed'
    import hashlib
    candidates = []
    for line in dmesg.splitlines():
        if hashlib.sha256(line.encode()).hexdigest() in baseline:
            continue
        entry = re.fullmatch(r'\[\s*([0-9]+\.[0-9]{1,6})\]\s*(.*)', line)
        if not entry:
            if 'coredump:' in line or 'Core dump ' in line:
                raise ValueError('kernel coredump format cannot be attributed')
            continue
        body = entry[2]
        if body.startswith('Core dump '):
            raise ValueError('old kernel coredump format lacks PID; proof refused')
        header = re.match(r'coredump: ([1-9][0-9]*)\(', body)
        if body.startswith('coredump: ') and not header:
            raise ValueError('kernel coredump message lacks a usable PID')
        if not header or header[1] != str(pid):
            continue
        if body != message:
            raise ValueError('another coredump message/comm contradicts the required exact text')
        candidates.append((line, int(Decimal(entry[1])*1000000)))
    if len(candidates) != 1:
        raise LookupError('missing/duplicate kernel line for an arm-time PID; proof refused')
    line, raw_usec = candidates[0]
    matches = []
    for row in rows:
        if row.get('_BOOT_ID') != context['boot_id']:
            continue
        realtime = row.get('__REALTIME_TIMESTAMP', '')
        if not re.fullmatch(r'[0-9]+', realtime):
            continue
        if not context['since']*1000000 <= int(realtime) <= (context['since']+300)*1000000:
            continue
        body = row.get('MESSAGE', '')
        if body.startswith('Core dump '):
            raise ValueError('old kernel coredump format in armed window')
        header = re.match(r'coredump: ([1-9][0-9]*)\(', body)
        if body.startswith('coredump: ') and not header:
            raise ValueError('kernel journal coredump message lacks a usable PID')
        if header and header[1] == str(pid) and body != message:
            raise ValueError('conflicting kernel coredump message in armed window')
        if body != message:
            continue
        stamps = [row[k] for k in ('_SOURCE_BOOTTIME_TIMESTAMP', '_SOURCE_MONOTONIC_TIMESTAMP') if k in row]
        if not stamps or any(not re.fullmatch(r'[0-9]+', v) or int(v) != raw_usec for v in stamps):
            continue
        matches.append(dict(line=line, message=message, kernel_pid=str(pid), comm=expected,
            printk_source_microseconds=raw_usec, journal_realtime_microseconds=int(realtime),
            pid_basis='task_tgid_vnr(current): crashing task namespace/container PID, not observer HPID'))
    if len(matches) != 1:
        raise LookupError('missing/ambiguous armed-window kernel pipe-failure proof; nothing removed')
    return matches[0]


def audit(read, context, pid, terminal, approved, pattern_at_arm):
    policy(PATTERN, approved)
    if pattern_at_arm != PATTERN_SHA256:
        raise ValueError('missing exact approved pattern hash at arming')
    if context.get('pattern_before_hex') != PATTERN.encode().hex():
        raise ValueError('byte-for-byte core_pattern snapshot before arming is missing or changed')
    queries = []
    after_pattern_hex = None
    def checked(query):
        queries.append(query)
        result = read(query)
        if result.returncode:
            raise RuntimeError('read-only kernel no-core evidence query failed; nothing removed')
        return result.stdout
    def check_policy():
        nonlocal after_pattern_hex
        actual = proc_pattern(checked(['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern']))
        after_pattern_hex = actual.encode().hex()
        if actual != PATTERN:
            raise ValueError('approved core pattern changed; nothing removed')
        boot = checked(['cat', '/proc/sys/kernel/random/boot_id']).strip().replace('-', '')
        if boot != context['boot_id']:
            raise ValueError('VM boot changed; nothing removed')
    check_policy()
    dmesg = checked([KERNEL_READ]) # always the WSL-entry view, never nsentered
    journal = checked(journal_query(context)) # selected real VM manager view
    proof = match_failure(dmesg, journal, context, pid, terminal)
    directories = {}
    for marker in (STORE_READ, ENTRY_STORE_READ):
        state = checked([marker]).strip()
        if state not in ('empty', 'absent'):
            raise ValueError('core directory is not verified empty/absent; nothing removed')
        directories['systemd_namespace' if marker == STORE_READ else 'entry_namespace'] = state
    if checked(core_record_query(context)).strip():
        raise ValueError('coredump journal records exist in armed window; kernel fallback refused')
    base = core_record_query(context)
    absent_query = ['coredumpctl', '--no-pager', base[2], base[3], 'list', base[7]]
    queries.append(absent_query)
    absent = read(absent_query)
    combined = (absent.stdout+getattr(absent, 'stderr', '')).strip()
    if not ((absent.returncode in (0,1) and re.fullmatch(r'No coredumps found\.?', combined))
            or (absent.returncode == 0 and absent.stdout.strip() == '[]' and not getattr(absent,'stderr','').strip())):
        raise ValueError('coredumpctl absence is not established; proof refused')
    check_policy()
    return dict(evidence_kind='kernel_pipe_failure',
        label='collector not invoked (kernel pipe failure); no core or metadata collected',
        storage='not applicable: no collector record', stored_core=False, metadata_only=False, signal=6,
        identity=dict(container_pid=str(pid), observer_pid=str(context['processes'][str(pid)]), collector_pid=None),
        kernel_evidence=proof, core_directories=directories, collector_records='none in armed window',
        pattern_before_hex=context['pattern_before_hex'], pattern_after_hex=after_pattern_hex,
        approved_pattern_sha256=PATTERN_SHA256, pattern_in_kernel_line='executable only; arguments are not printed',
        kernel_read_view='VM entry namespace; no nsenter',
        time_corroboration_view='selected real VM systemd kernel journal',
        changed=False, review_status='reviewer accepted method subject to six mandatory conditions; implementation validation pending', queries=queries)
