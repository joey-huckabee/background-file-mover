"""Fixed read-only kernel evidence; never writes or restores sysctls."""
import re

READ_ONLY_PROC_SYS = '--mount=type=bind,source=/proc/sys,destination=/proc/sys,readonly'
MASK_CHECK = ('test "$(readlink /etc/systemd/system/systemd-sysctl.service)" = /dev/null; '
              'test "$(readlink /etc/systemd/system/systemd-modules-load.service)" = /dev/null')
SETTINGS = tuple('/proc/sys/' + name for name in (
    'kernel/core_pattern', 'kernel/core_pipe_limit', 'kernel/core_uses_pid',
    'kernel/printk', 'kernel/sysrq', 'kernel/panic', 'kernel/panic_on_oops',
    'kernel/randomize_va_space', 'fs/suid_dumpable', 'fs/protected_hardlinks',
    'fs/protected_symlinks', 'vm/overcommit_memory', 'vm/swappiness',
    'vm/max_map_count', 'vm/dirty_ratio', 'vm/dirty_background_ratio',
    'net/ipv4/ip_forward', 'net/core/somaxconn'))


def snapshot(read):
    boot = read(['cat', '/proc/sys/kernel/random/boot_id'])
    if boot.returncode or not re.fullmatch(r'[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\n?', boot.stdout):
        raise RuntimeError('kernel settings boot identity unavailable')
    result = {'boot_id': boot.stdout.strip(), 'bytes': {}}
    for path in SETTINGS:
        reply = read(['od', '-An', '-v', '-tx1', path])
        words = reply.stdout.split()
        if reply.returncode or not words or len(words) > 4096 or any(
                not re.fullmatch(r'[0-9a-f]{2}', word) for word in words):
            raise RuntimeError('kernel setting unavailable: ' + path)
        result['bytes'][path] = ' '.join(words)
    return result


def compare(before, after):
    if set(before.get('bytes', {})) != set(SETTINGS) or set(after.get('bytes', {})) != set(SETTINGS):
        raise RuntimeError('kernel settings snapshot incomplete')
    if before != after:
        raise RuntimeError('kernel settings or VM boot identity changed; no restore attempted')
