"""Read-only arm-time unit cgroup/comm capture and crash-consistency checks."""
import re
import time


def capture(host, unit, legacy):
    assert re.fullmatch(r'fm-notify-[0-9]+\.service', unit), 'unexpected fixture unit'
    response = host('systemctl show '+unit+' --property=ControlGroup,MainPID')
    values = dict(line.split('=', 1) for line in response.stdout.splitlines() if '=' in line)
    group, main = values.get('ControlGroup'), values.get('MainPID')
    assert group == '/system.slice/'+unit and re.fullmatch(r'[1-9][0-9]*', main or ''), 'unit is not live in its expected cgroup'
    root = ('/sys/fs/cgroup/systemd' if legacy else '/sys/fs/cgroup')+group
    # No files created. Include descendants because control-group killing is
    # recursive. Compare memberships/files before and after reading every comm.
    script = r'''set -eu
root=REPLACE_ROOT
raw_files=$(find "$root" -type f -name cgroup.procs -print) || exit 78
files=$(printf '%s\n' "$raw_files" | sort)
test -n "$files"; test "$(printf '%s\n' "$files" | wc -l)" -le 64
members() {
    rows=
    for file in $files; do one=$(cat "$file") || return 78; rows="$rows
$one"; done
    printf '%s\n' "$rows" | sort -nu
}
first=$(members); test -n "$first"; test "$(printf '%s\n' "$first" | wc -l)" -le 256
comms=
for pid in $first; do
    comm=$(cat /proc/$pid/comm) || exit 79
    comms="$comms
$(printf 'PID\t%s\t%s' "$pid" "$comm")"
done
second=$(members)
raw_after=$(find "$root" -type f -name cgroup.procs -print) || exit 78
files_after=$(printf '%s\n' "$raw_after" | sort)
test "$first" = "$second" && test "$files" = "$files_after" || exit 79
printf 'GROUP\t%s\nMAIN\t%s\n' REPLACE_GROUP REPLACE_MAIN
for file in $files; do printf 'FILE\t%s\n' "$file"; done
printf '%s\n' "$comms"
'''.replace('REPLACE_ROOT', root).replace('REPLACE_GROUP', group).replace('REPLACE_MAIN', main)
    for attempt in range(3):
        captured = host(script, check=False)
        if captured.returncode == 0:
            return parse(captured.stdout, unit, legacy)
        if captured.returncode != 79 or attempt == 2:
            raise RuntimeError('arm-time cgroup/comm capture failed or changed; no fault armed')
        time.sleep(.1)


def parse(text, unit, legacy):
    assert len(text) <= 32768, 'cgroup snapshot exceeds bound'
    group, main, members, files = None, None, {}, []
    root = ('/sys/fs/cgroup/systemd' if legacy else '/sys/fs/cgroup')+'/system.slice/'+unit
    for line in text.splitlines():
        if not line:
            continue
        fields = line.split('\t')
        if fields[0] == 'GROUP' and len(fields) == 2:
            assert group is None and fields[1] == '/system.slice/'+unit, 'duplicate/wrong group'
            group = fields[1]
        elif fields[0] == 'MAIN' and len(fields) == 2:
            assert main is None and re.fullmatch(r'[1-9][0-9]*', fields[1]), 'duplicate/wrong main PID'
            main = fields[1]
        elif fields[0] == 'FILE' and len(fields) == 2:
            path = fields[1]
            assert path.startswith(root+'/') and path.endswith('/cgroup.procs') and '..' not in path.split('/'), 'unsafe cgroup source'
            assert path not in files, 'duplicate cgroup file'
            files.append(path)
        elif fields[0] == 'PID' and len(fields) == 3:
            pid, comm = fields[1:]
            assert re.fullmatch(r'[1-9][0-9]*', pid) and pid not in members, 'invalid/duplicate member'
            assert re.fullmatch(r'[ -~]{1,15}', comm), 'invalid public comm'
            members[pid] = dict(comm=comm, comm_source='/proc/'+pid+'/comm')
        else:
            raise AssertionError('invalid cgroup snapshot record')
    assert group and main in members and root+'/cgroup.procs' in files, 'incomplete cgroup snapshot'
    assert 0 < len(members) <= 256 and len(files) <= 64, 'cgroup snapshot exceeds process budget'
    return dict(unit=unit, control_group=group, main_pid=main, procs_files=files, members=members,
                method='stable recursive unit cgroup.procs and explicit /proc/PID/comm before arming')


def validate(context):
    scope = context.get('cgroup_at_arm')
    assert isinstance(scope, dict), 'complete arm-time cgroup.procs roster missing; historical evidence cannot be invented'
    members = scope.get('members', {})
    assert members and set(members) == set(context['processes']), 'audit does not cover every arm-time cgroup member'
    assert scope.get('main_pid') in members and scope.get('procs_files'), 'incomplete cgroup provenance'
    unit = scope.get('unit', '')
    assert re.fullmatch(r'fm-notify-[0-9]+\.service', unit), 'invalid source unit'
    assert scope.get('control_group') == '/system.slice/'+unit, 'invalid source control group'
    roots = ['/sys/fs/cgroup/systemd/system.slice/'+unit, '/sys/fs/cgroup/system.slice/'+unit]
    paths = scope['procs_files']
    root = next((p for p in roots if p+'/cgroup.procs' in paths), None)
    assert root and len(paths) <= 64 and len(set(paths)) == len(paths), 'incomplete cgroup.procs sources'
    assert all(p.startswith(root+'/') and p.endswith('/cgroup.procs') and '..' not in p.split('/') for p in paths), 'unsafe cgroup.procs source'
    assert len(members) <= 256, 'too many group members'
    for pid, identity in members.items():
        assert re.fullmatch(r'[1-9][0-9]*', pid), 'invalid member PID'
        assert identity.get('comm_source') == '/proc/'+pid+'/comm', 'comm not captured from proc before arming'
        assert re.fullmatch(r'[ -~]{1,15}', identity.get('comm', '')), 'missing frozen comm'
        frozen = context.get('pid_identities', {}).get(pid)
        assert not frozen or frozen.get('comm') == identity['comm'], 'conflicting frozen process identity'
    return scope


def main_exit(context, terminals):
    scope = validate(context)
    terminal = terminals[scope['main_pid']]
    code = {'killed': 2, 'dumped': 3}.get(terminal.get('code'))
    assert code is not None and terminal.get('status') == 6, 'main SIGABRT exit is not established'
    result = dict(ExecMainCode=code, ExecMainStatus=6, main_pid=scope['main_pid'],
                  basis='durable systemd main-PID SIGCHLD record; CLD_KILLED=2 / CLD_DUMPED=3', terminal=terminal)
    previous = context.get('systemd_main_exit')
    assert not previous or (previous.get('ExecMainCode') == code and previous.get('ExecMainStatus') == 6), 'conflicting systemd exit evidence'
    context['systemd_main_exit'] = result
    return result


def untracked_aborts(text, members):
    """Never silently drop a later member killed by recursive group teardown."""
    seen = set()
    for line in text.splitlines():
        if 'systemd[1]:' not in line:
            continue
        death = re.search(r'Child ([1-9][0-9]*) \([^\r\n]*\) died \(code=(killed|dumped), status=([0-9]+)/', line)
        sent = re.search(r'Killing process ([1-9][0-9]*) \([^\r\n]*\) with signal SIG(?:ABRT|IOT)\.', line)
        if death and (death[2] == 'dumped' or death[3] == '6'):
            seen.add(death[1])
        if sent:
            seen.add(sent[1])
    return sorted(seen-set(members), key=int)
