"""Read-only, lab-VM-only crash collector policy and sanitized metadata parsing."""
import re
import os
import hashlib
import json

VM = 'podman-machine-default'
CONNECTION = 'podman-machine-default-root'
PATTERN = '|/usr/lib/systemd/systemd-coredump %P %u %g %s %t %c %h %d %F'
DECISION = 'SD-LAB-CORE-20261201'
PATTERN_SHA256 = hashlib.sha256(PATTERN.encode()).hexdigest()
APPROVAL = DECISION + ':' + PATTERN_SHA256
CORE_FIELDS = '_BOOT_ID,COREDUMP_PID,COREDUMP_SIGNAL,COREDUMP_UID,COREDUMP_GID,COREDUMP_COMM,COREDUMP_TIMESTAMP,COREDUMP_PROC_STATUS,COREDUMP_CGROUP,COREDUMP_PROC_CGROUP'
CORE_MESSAGE = 'MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1'


def vm_read_command(arguments, transport='auto', platform=None, systemd_pid=None):
    """Fixed read-only VM queries; never dispatch a shell or arbitrary command.

    Windows uses the existing WSL root entry point, without SSH/config ACL
    changes. SSH remains available for clients whose VM is not a WSL distro.
    """
    arguments = list(arguments)
    from systemd_kernel_settings import SETTINGS
    fixed = (['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'],
             ['cat', '/proc/sys/kernel/random/boot_id'], ['uname', '-r'], ['date', '+%s'],
             ['systemctl', 'is-active', 'systemd-journald.service'],
             ['systemctl', 'is-active', 'systemd-coredump.socket'],
             ['test', '-S', '/run/systemd/journal/socket'])
    coredump = (len(arguments) == 6 and arguments[:2] == ['coredumpctl', '--no-pager']
                and re.fullmatch(r'--since=@[0-9]+', arguments[2])
                and arguments[3] == 'info'
                and re.fullmatch(r'COREDUMP_PID=[1-9][0-9]*', arguments[4])
                and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[5]))
    bounded_info = (len(arguments) == 8 and arguments[:2] == ['coredumpctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2]) and re.fullmatch(r'--until=@[0-9]+', arguments[3])
        and arguments[4] == 'info' and re.fullmatch(r'COREDUMP_PID=[1-9][0-9]*', arguments[5])
        and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[6])
        and re.fullmatch(r'COREDUMP_TIMESTAMP=[0-9]+', arguments[7]))
    bounded_list = (len(arguments) == 6 and arguments[:2] == ['coredumpctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2]) and re.fullmatch(r'--until=@[0-9]+', arguments[3])
        and arguments[4] == 'list' and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[5]))
    retirement_list = (len(arguments) == 5 and arguments[:2] == ['coredumpctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2]) and arguments[3] == 'list'
        and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[4]))
    retirement_journal = (len(arguments) == 8 and arguments[:2] == ['journalctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2])
        and arguments[3:7] == ['--lines=1', '--output=json', '--output-fields='+CORE_FIELDS, CORE_MESSAGE]
        and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[7]))
    public_records = (len(arguments) == 8 and arguments[:2] == ['journalctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2]) and re.fullmatch(r'--until=@[0-9]+', arguments[3])
        and arguments[4:7] == ['--output=json', '--output-fields='+CORE_FIELDS, CORE_MESSAGE]
        and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[7]))
    proc_read = (len(arguments) == 2 and arguments[0] == 'cat'
        and re.fullmatch(r'/proc/[1-9][0-9]*/(?:status|cgroup)', arguments[1]))
    from systemd_kernel_core import command as kernel_command, KERNEL_FIELDS, KERNEL_GREP
    special, entry_only = kernel_command(arguments)
    kernel_records = (len(arguments) == 9 and arguments[:2] == ['journalctl', '--no-pager']
        and re.fullmatch(r'--since=@[0-9]+', arguments[2]) and re.fullmatch(r'--until=@[0-9]+', arguments[3])
        and arguments[4:7] == ['--output=json', '--output-fields='+KERNEL_FIELDS, '_TRANSPORT=kernel']
        and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[7]) and arguments[8] == '--grep='+KERNEL_GREP)
    if arguments not in fixed and arguments not in [["od", "-An", "-v", "-tx1", path] for path in SETTINGS] and not (coredump or bounded_info or bounded_list or retirement_list or retirement_journal or public_records or proc_read or kernel_records or special):
        raise ValueError('VM query is outside the fixed read-only lab commands')
    platform = os.name if platform is None else platform
    if transport == 'auto':
        transport = 'wsl' if platform == 'nt' else 'ssh'
    environment = ['env', 'LC_ALL=C', 'SYSTEMD_COLORS=0', 'SYSTEMD_PAGER=cat']
    payload = [*environment, *(special if special is not None else arguments)]
    if systemd_pid is not None and not entry_only:
        assert type(systemd_pid) is int and systemd_pid > 0, 'positive VM systemd PID required'
        # Fixed read-only guard. Reject lab/other container managers; choosing
        # one of those could misattribute collector evidence to the test target.
        guard = ("p=$1; shift; test \"$(cat /proc/$p/comm)\" = systemd || exit 78; "
                 "test \"$(awk '/^NSpid:/ {print $NF}' /proc/$p/status)\" = 1 || exit 78; "
                 "test \"$(awk '/^Uid:/ {print $2}' /proc/$p/status)\" = 0 || exit 78; "
                 "test ! -e /proc/$p/root/run/.containerenv || exit 78; "
                 "test ! -e /proc/$p/root/.dockerenv || exit 78; "
                 "grep -Eq '(libpod|docker|kubepods|file-mover-owned)' /proc/$p/cgroup; r=$?; "
                 "test $r = 1 || exit 78; "
                 "exec nsenter --target \"$p\" --mount --pid --root --wd -- \"$@\"")
        payload = ['sh', '-c', guard, 'vm-read-namespace', str(systemd_pid), *payload]
    if transport == 'wsl':
        return ['wsl.exe', '-d', VM, '-u', 'root', '--exec', *payload]
    if transport == 'ssh':
        return ['podman', 'machine', 'ssh', VM, 'sudo', '-n', *payload]
    raise ValueError('invalid VM read transport')


def proc_pattern(hex_text):
    # od's ASCII hex avoids subprocess universal-newline normalization changing
    # policy bytes. Remove exactly the procfs framing newline, never whitespace.
    if len(hex_text) > 32768:
        raise ValueError('core pattern byte read exceeds bound')
    try:
        raw = bytes.fromhex(hex_text)
        if not raw.endswith(b'\n'):
            raise ValueError('missing procfs pattern newline')
        return raw[:-1].decode('utf-8')
    except (ValueError, UnicodeError):
        raise ValueError('invalid procfs core pattern byte read') from None


def policy(pattern, approved=None):
    if not pattern or len(pattern) > 4096 or any(c in pattern for c in '\n\r\0'):
        raise ValueError('invalid core collector pattern')
    result = dict(pattern=pattern, limit_core=0, changed=False)
    if approved is not None and (approved != APPROVAL or pattern != PATTERN):
        raise ValueError('live pattern hash or approval token differs from the recorded lab decision')
    if pattern.startswith('|'):
        if approved != APPROVAL:
            raise ValueError('piped collector requires the exact recorded lab decision/hash approval')
        if pattern != PATTERN or hashlib.sha256(pattern.encode()).hexdigest() != PATTERN_SHA256:
            raise ValueError('live collector pattern differs from the exact approved pattern hash')
        result['approval'] = dict(scope='disposable Podman lab VM only', approved_by='user',
                                  date='2026-12-01', collector=pattern)
        result.update(decision_id=DECISION, pattern_sha256=PATTERN_SHA256,
                      evidence_label='lab collector observed; not target core-privacy policy')
    return result


def host_pids(text, container_pids):
    rows = text.splitlines()
    if not rows or rows[0].split() != ['HPID', 'PID']:
        raise ValueError('VM PID mapping header unavailable')
    wanted = set(map(str, container_pids))
    mapped = {}
    for line in rows[1:]:
        parts = line.split()
        if len(parts) != 2 or not all(p.isdigit() and int(p) > 0 for p in parts):
            raise ValueError('VM PID mapping invalid')
        hpid, pid = parts
        if pid in wanted:
            if pid in mapped:
                raise ValueError('ambiguous VM PID mapping')
            mapped[pid] = hpid
    if set(mapped) != wanted:
        raise ValueError('owned process missing from VM PID mapping')
    return mapped


def metadata(text, expected_pid):
    """Keep no backtrace, command line, environment or memory from info output.

    Only Storage: none proves metadata-only. Missing/inaccessible/truncated
    files still fail: missing does not mean a core was never stored.
    """
    fields = {}
    for line in text.splitlines():
        match = re.match(r'^\s*(PID|Signal|Storage):\s*(.*?)\s*$', line)
        if match:
            key, value = match.groups()
            if key in fields:
                raise ValueError('ambiguous coredump metadata')
            fields[key] = value
    pid = re.fullmatch(r'([1-9][0-9]*)(?:\s+\([^\r\n]*\))?', fields.get('PID', ''))
    signal = re.fullmatch(r'6(?:\s+\(ABRT\))?', fields.get('Signal', ''))
    if not pid or pid[1] != str(expected_pid) or not signal or 'Storage' not in fields:
        raise ValueError('matching SIGABRT coredump metadata unavailable')
    storage = fields['Storage']
    if (not storage or len(storage) > 4096 or any(c in storage for c in '\0\r\n')
            or not (storage in ('none', 'journal')
                    or re.fullmatch(r'/[^\r\n]+ \((?:present|missing|truncated|error)\)', storage))):
        raise ValueError('invalid coredump storage metadata')
    return dict(vm_pid=pid[1], signal=6, storage=storage,
                stored_core=storage != 'none', metadata_only=storage == 'none')


def terminal_outcomes(text, processes):
    """Classify exact manager SIGCHLD records; missing means unknown, not clean.

    These are global manager debug records, not unit-filtered receipts. The
    caller scopes the journal to the armed audit's boot/time window.
    """
    found = {str(pid): [] for pid in processes}
    abort_sends = {str(pid): [] for pid in processes}
    pattern = re.compile(r'\bsystemd\[1\]: Child ([1-9][0-9]*) \([^\r\n]*\) died '
                         r'\(code=(exited|killed|dumped), status=([0-9]+)/([^\r\n)]*)\)\.?$')
    for line in text.splitlines():
        if 'systemd[1]:' in line:
            sent = re.search(r'Killing process ([1-9][0-9]*) \([^\r\n]*\) with signal SIG(?:ABRT|IOT)\.', line)
            if not sent:
                sent = re.search(r'Sent signal SIG(?:ABRT|IOT) to .* process ([1-9][0-9]*) \(', line)
            if sent and sent[1] in abort_sends:
                abort_sends[sent[1]].append(line)
        match = pattern.search(line)
        if match and match[1] in found:
            code, status = match[2], int(match[3])
            if (code == 'exited' and status > 255) or (code != 'exited' and not 1 <= status <= 64):
                continue
            if code == 'dumped' or (code == 'killed' and status == 6):
                kind = 'core audit required'
            elif code == 'exited' or (code == 'killed' and status in (1, 2, 9, 15)):
                kind = 'terminal non-core exit'
            else:
                kind = 'unknown'
            comm = re.search(r'Child '+match[1]+r' \(([^)]*)\) died', line)[1]
            found[match[1]].append(dict(code=code, status=status, comm=comm, classification=kind, line=line))
    result = {}
    for pid, rows in found.items():
        if len(rows) == 1:
            result[pid] = rows[0]
            if abort_sends[pid]:
                result[pid]['manager_abort_signal_records'] = abort_sends[pid]
                if result[pid]['classification'] == 'terminal non-core exit':
                    result[pid]['classification'] = 'core audit required'
                    result[pid]['reason'] = 'manager sent ABRT before a different terminal outcome; do not infer no core'
        else:
            result[pid] = dict(classification='unknown', reason='missing or duplicate terminal record',
                               manager_abort_signal_records=abort_sends[pid])
    return result


def proc_identity(status, cgroup, pid, observer_pid, container, nonce):
    """Freeze the live process mapping in the selected VM observer namespace."""
    assert len(status) <= 32768 and len(cgroup) <= 32768, 'process identity exceeds bound'
    names = re.findall(r'^Name:\s*(.+)$', status, re.M)
    spaces = re.findall(r'^NSpid:\s*([0-9 \t]+)$', status, re.M)
    assert len(names) == len(spaces) == 1, 'missing/duplicate proc identity'
    nspid = spaces[0].split()
    assert nspid and all(re.fullmatch(r'[1-9][0-9]*', n) for n in nspid), 'invalid NSpid chain'
    assert nspid[0] == str(observer_pid) and nspid[-1] == str(pid), 'Podman HPID is not mapped to the owned container PID in this observer namespace'
    assert owned_cgroup(cgroup, container, nonce), 'process is outside owned fixture'
    assert re.fullmatch(r'[ -~]{1,15}', names[0]), 'invalid public process comm'
    return dict(observer_pid=str(observer_pid), nspid=nspid, comm=names[0], owned_fixture=True)


def owned_cgroup(value, container, nonce):
    if not isinstance(value, str) or len(value) > 32768:
        return False
    assert re.fullmatch(r'[0-9a-f]{64}', container) and (nonce is None or re.fullmatch(r'[0-9a-f]{32}', nonce)), 'invalid fixture identity'
    components = value.replace('\n', '/').split('/')
    owners = [container, 'libpod-'+container, 'libpod-'+container+'.scope']
    if nonce is not None:
        owners.append('file-mover-owned-'+nonce)
    return any(c in owners for c in components)


def core_record_query(context):
    assert type(context['since']) is int and context['since'] > 0, 'invalid armed time'
    assert re.fullmatch(r'[0-9a-f]{32}', context['boot_id']), 'invalid armed boot'
    # Finite synthetic fault window, not a protocol/service timeout. Each
    # deliberate watchdog fault already has a bounded 30-second observation.
    return ['journalctl', '--no-pager', '--since=@'+str(context['since']),
            '--until=@'+str(context['since']+300), '--output=json',
            '--output-fields='+CORE_FIELDS, CORE_MESSAGE, '_BOOT_ID='+context['boot_id']]


def match_core_record(text, context, pid, container, nonce, terminal):
    """Resolve a dead process across namespaces using retained public identity.

    Never retain raw JSON/status, backtraces, environment or core payloads.
    Timestamp/comm alone cannot distinguish two simultaneous worker aborts.
    """
    if len(text) > 1048576 or len(text.splitlines()) > 256:
        raise ValueError('public coredump inventory exceeds bound')
    observer = str(context['processes'][str(pid)])
    expected = context.get('pid_identities', {}).get(str(pid), {}).get('comm') or terminal.get('comm')
    if not expected or not re.fullmatch(r'[ -~]{1,15}', expected):
        raise ValueError('missing frozen/terminal public process identity')
    found = []
    for line in text.splitlines():
        if not line.strip():
            continue
        try:
            def unique_fields(pairs):
                value = {}
                for key, item in pairs:
                    if key in value:
                        raise ValueError()
                    value[key] = item
                return value
            row = json.loads(line, object_pairs_hook=unique_fields)
            if not isinstance(row, dict):
                raise ValueError()
            def field(name):
                value = row.get(name, '')
                if not isinstance(value, str):
                    raise ValueError()
                return value
            if (field('_BOOT_ID') != context['boot_id'] or field('COREDUMP_SIGNAL') != '6'
                    or field('COREDUMP_UID') != '1000' or field('COREDUMP_GID') != '1000'
                    or field('COREDUMP_COMM') != expected):
                continue
            stamp = field('COREDUMP_TIMESTAMP')
            if not stamp.isascii() or not stamp.isdigit() or not context['since']*1000000 <= int(stamp) <= (context['since']+300)*1000000:
                continue
            collector = field('COREDUMP_PID')
            if not re.fullmatch(r'[1-9][0-9]*', collector):
                continue
            groups = field('COREDUMP_CGROUP')+'\n'+field('COREDUMP_PROC_CGROUP')
            if not owned_cgroup(groups, container, nonce):
                continue
            status = field('COREDUMP_PROC_STATUS')
            if len(status) > 32768:
                raise ValueError()
            spaces = re.findall(r'^NSpid:\s*([0-9 \t]+)$', status, re.M)
            if len(spaces) != 1:
                continue
            chain = spaces[0].split()
            if (not chain or not all(re.fullmatch(r'[1-9][0-9]*', n) for n in chain)
                    or chain[-1] != str(pid) or observer not in chain):
                continue
            frozen = context.get('pid_identities', {}).get(str(pid), {}).get('nspid')
            if frozen and chain[-len(frozen):] != frozen:
                continue
            found.append(dict(container_pid=str(pid), observer_pid=observer, collector_pid=collector,
                nspid=chain, comm=expected, timestamp=stamp, signal=6, uid=1000, gid=1000,
                owned_fixture=True, basis='unique boot/time/owner/comm/NSpid-linked collector record'))
        except (ValueError, TypeError, KeyError, OverflowError):
            raise ValueError('invalid public coredump inventory (raw fields withheld)') from None
    if not found:
        raise LookupError('no namespace-linked public coredump record; nothing removed')
    if len(found) != 1:
        raise ValueError('ambiguous namespace-linked coredump records; nothing removed')
    return found[0]


def audit_coredump(read, context, pid, container, nonce, terminal, kernel_approval=None, pattern_at_arm=None):
    query = core_record_query(context)
    public = read(query)
    if public.returncode:
        raise RuntimeError('read-only public coredump inventory query failed')
    try:
        identity = match_core_record(public.stdout, context, pid, container, nonce, terminal)
    except LookupError:
        # Kernel pipe-failure messages are diagnostics, never no-core proof.
        # Preserve optional diagnostics on the exception for reports; strict
        # cleanup and acceptance must still refuse without collector evidence.
        error = LookupError('collector storage unverifiable; kernel evidence is diagnostic only (user declined 2026-12-01)')
        if not public.stdout.strip() and kernel_approval is not None:
            from systemd_kernel_core import audit
            try:
                error.diagnostic = audit(read, context, pid, terminal, kernel_approval, pattern_at_arm)
            except (LookupError, ValueError, RuntimeError, AssertionError):
                pass
        raise error
    query_info = ['coredumpctl', '--no-pager', query[2], query[3], 'info',
                  'COREDUMP_PID='+identity['collector_pid'], '_BOOT_ID='+context['boot_id'],
                  'COREDUMP_TIMESTAMP='+identity['timestamp']]
    info = read(query_info)
    if info.returncode:
        raise LookupError('namespace-linked coredump storage record is unavailable; nothing removed')
    check = metadata(info.stdout, identity['collector_pid'])
    return dict(check, identity=identity, queries=[query, query_info])
