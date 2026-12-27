"""Read-only WSL VM namespace/journal probe, or offline armed-audit diagnosis."""

from gate_python_mode import require_assertions
require_assertions()
import argparse
import json
from pathlib import Path
import subprocess

from systemd_core import VM, terminal_outcomes

# Fixed ASCII script, sent as binary stdin: no PowerShell quoting/CRLF pipeline.
# Read procfs/socket state and manager status only; never send a notification,
# generate a core, start a service, change a mount/sysctl/config, or read secrets.
PROBE = r'''set -u
printf 'entry_pid1_comm='; cat /proc/1/comm
printf 'entry_pid_namespace='; readlink /proc/1/ns/pid
printf 'entry_mount_namespace='; readlink /proc/1/ns/mnt
printf 'entry_NSpid='; awk '/^NSpid:/ {print}' /proc/1/status
printf 'collector_executable='; if test -x /usr/lib/systemd/systemd-coredump; then echo present; else echo absent; fi
printf 'core_pipe_limit='; cat /proc/sys/kernel/core_pipe_limit
printf 'journal_socket='; if test -S /run/systemd/journal/socket; then echo yes; else echo no; fi
for name in systemd-journald.service systemd-coredump.socket; do
    printf 'entry_%s=' "$name"; systemctl is-active "$name" 2>&1 || true
done
n=0
for file in /proc/[0-9]*/comm; do
    comm=$(cat "$file" 2>/dev/null) || continue
    case "$comm" in systemd|systemd-journal*) ;; *) continue ;; esac
    n=$((n+1)); test "$n" -le 128 || { echo too_many_candidates; exit 78; }
    p=${file#/proc/}; p=${p%/comm}
    printf '\nprocess_pid=%s comm=%s\n' "$p" "$comm"
    printf 'UID='; awk '/^Uid:/ {print $2}' /proc/$p/status
    printf 'NSpid='; awk '/^NSpid:/ {for(i=2;i<=NF;i++) printf "%s ",$i; print ""}' /proc/$p/status
    printf 'pid_namespace='; readlink /proc/$p/ns/pid
    printf 'mount_namespace='; readlink /proc/$p/ns/mnt
    container=no
    if test -e /proc/$p/root/run/.containerenv || test -e /proc/$p/root/.dockerenv; then container=yes; fi
    if grep -Eq '(libpod|docker|kubepods|file-mover-owned)' /proc/$p/cgroup; then container=yes; fi
    printf 'container_marker=%s\n' "$container"
    last=$(awk '/^NSpid:/ {print $NF}' /proc/$p/status)
    uid=$(awk '/^Uid:/ {print $2}' /proc/$p/status)
    if test "$uid" != 0 || test "$comm" != systemd || test "$last" != 1 || test "$container" != no; then
        echo namespace_probe=excluded_not_a_noncontainer_systemd_pid1
        continue
    fi
    printf 'namespace_probe_target=%s\n' "$p"
    nsenter --target "$p" --mount --pid --root --wd -- env LC_ALL=C SYSTEMD_COLORS=0 SYSTEMD_PAGER=cat sh -c '
        printf "entered_pid1_comm="; cat /proc/1/comm
        printf "entered_journal_socket="; if test -S /run/systemd/journal/socket; then echo yes; else echo no; fi
        for name in systemd-journald.service systemd-coredump.socket; do
            printf "entered_%s=" "$name"; systemctl is-active "$name" 2>&1 || true
        done
        if journalctl -b -n 0 --no-pager >/dev/null 2>&1; then echo entered_journal_readable=yes; else echo entered_journal_readable=no; fi
    ' || echo namespace_probe=unreachable
 done
'''


def diagnose(report):
    context = report.get('pending_core_audit') or report.get('armed_core_audit')
    if not context:
        return dict(audit='no armed/pending context in report')
    # Inspect only public terminal records, not arbitrary report/journal payload.
    records = terminal_outcomes(report.get('final_journal', ''), context['processes'])
    return dict(vm=context['vm'], boot_id=context['boot_id'], since=context['since'],
                original_audit_kind='pending' if report.get('pending_core_audit') else 'armed',
                processes={pid: dict(vm_pid=hpid, **records[pid]) for pid, hpid in context['processes'].items()},
                caveat='Offline report evidence only; unknown is never proof of no abort. Cleanup re-queries the armed time window.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--report', type=Path, help='Read only the original JSON, without accessing the VM')
    args = parser.parse_args()
    if args.report:
        print(json.dumps(diagnose(json.loads(args.report.read_text(encoding='utf-8'))), indent=2))
        return 0
    result = subprocess.run(['wsl.exe', '-d', VM, '-u', 'root', '--exec', 'env', 'LC_ALL=C',
                             'SYSTEMD_COLORS=0', 'SYSTEMD_PAGER=cat', 'sh', '-s'],
                            input=PROBE.encode('ascii'), capture_output=True, timeout=60)
    if len(result.stdout)+len(result.stderr) > 131072:
        raise RuntimeError('namespace probe output exceeds bound')
    print(json.dumps(dict(vm=VM, read_only=True, exit_code=result.returncode,
                         probe=result.stdout.decode('utf-8', errors='replace'),
                         stderr=result.stderr.decode('utf-8', errors='replace')), indent=2))
    return result.returncode


if __name__ == '__main__':
    raise SystemExit(main())
