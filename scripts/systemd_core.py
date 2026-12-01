"""Read-only, lab-VM-only crash collector policy and sanitized metadata parsing."""
import re
import os
import hashlib

VM = 'podman-machine-default'
CONNECTION = 'podman-machine-default-root'
PATTERN = '|/usr/lib/systemd/systemd-coredump %P %u %g %s %t %c %h %d %F'
DECISION = 'SD-LAB-CORE-20261201'
PATTERN_SHA256 = hashlib.sha256(PATTERN.encode()).hexdigest()
APPROVAL = DECISION + ':' + PATTERN_SHA256


def vm_read_command(arguments, transport='auto', platform=None):
    """Fixed read-only VM queries; never dispatch a shell or arbitrary command.

    Windows uses the existing WSL root entry point, without SSH/config ACL
    changes. SSH remains available for clients whose VM is not a WSL distro.
    """
    arguments = list(arguments)
    fixed = (['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern'],
             ['cat', '/proc/sys/kernel/random/boot_id'], ['uname', '-r'], ['date', '+%s'])
    coredump = (len(arguments) == 6 and arguments[:2] == ['coredumpctl', '--no-pager']
                and re.fullmatch(r'--since=@[0-9]+', arguments[2])
                and arguments[3] == 'info'
                and re.fullmatch(r'COREDUMP_PID=[1-9][0-9]*', arguments[4])
                and re.fullmatch(r'_BOOT_ID=[0-9a-f]{32}', arguments[5]))
    if arguments not in fixed and not coredump:
        raise ValueError('VM query is outside the fixed read-only lab commands')
    platform = os.name if platform is None else platform
    if transport == 'auto':
        transport = 'wsl' if platform == 'nt' else 'ssh'
    environment = ['env', 'LC_ALL=C', 'SYSTEMD_COLORS=0', 'SYSTEMD_PAGER=cat']
    if transport == 'wsl':
        return ['wsl.exe', '-d', VM, '-u', 'root', '--exec', *environment, *arguments]
    if transport == 'ssh':
        return ['podman', 'machine', 'ssh', VM, 'sudo', '-n', *environment, *arguments]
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
