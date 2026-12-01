"""Read-only, lab-VM-only crash collector policy and sanitized metadata parsing."""
import re

VM = 'podman-machine-default'
CONNECTION = 'podman-machine-default-root'
PREFIX = '|/usr/lib/systemd/systemd-coredump '


def policy(pattern, approved=None):
    if not pattern or len(pattern) > 4096 or any(c in pattern for c in '\n\r\0'):
        raise ValueError('invalid core collector pattern')
    result = dict(pattern=pattern, limit_core=0, changed=False)
    if pattern.startswith('|'):
        if approved != 'systemd-coredump':
            raise ValueError('piped core collector requires explicit lab-only approval')
        if not pattern.startswith(PREFIX) or '%c' not in pattern[len(PREFIX):].split():
            raise ValueError('collector is outside the approved systemd-coredump/RLIMIT_CORE pattern')
        result['approval'] = dict(scope='disposable Podman lab VM only', approved_by='user',
                                  date='2026-12-01', collector=pattern)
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
