"""One user-authorized modern fixture retirement, never a core-privacy proof."""
from datetime import datetime, timezone
import json
import re
import subprocess

from systemd_cleanup import image_id
from systemd_core import VM, CONNECTION, proc_pattern, core_record_query

DECISION = 'SD-LAB-RETIRE-MODERN-20261202'
RUN = 'systemd-20261201T131823Z-61f1753a'
PREFIX = '1e902042b9b3'
LABEL = 'resource retirement, NOT acceptance evidence'


def timeout_origin(cat, show):
    """Keep attribution explicit: missing source is never called a default."""
    source, section, assignments = None, None, []
    for line in cat.splitlines():
        line = line.strip()
        if line.startswith('# /'):
            source = line[2:].strip()
        elif line.startswith('[') and line.endswith(']'):
            section = line
        elif section == '[Service]' and line.startswith('TimeoutStopFailureMode='):
            assignments.append(dict(source=source, value=line.split('=',1)[1].strip()))
    effective = dict(line.split('=',1) for line in show.splitlines() if '=' in line).get('TimeoutStopFailureMode')
    last = assignments[-1] if assignments else None
    resolved = bool(last and last['source'] and last['value'] == effective)
    return dict(effective=effective, assignments=assignments, resolved=resolved,
        source=last['source'] if resolved else None,
        attribution='last unit/drop-in assignment agrees with effective value' if resolved else
                    'unresolved: inspect preserved unit/drop-ins and manager/package defaults; no default inferred')


def retire(report, raw, vm_read, decision, evidence, checkpoint):
    assert decision == DECISION, 'wrong retirement decision'
    assert report.get('run_id') == RUN and report.get('manager_profile') == 'modern' and report.get('suite') == 'notify', 'decision is bound to one modern report'
    assert report.get('status') == 'FAILED' and report.get('retain_core_evidence') is True, 'wrong incident state'
    container = report.get('container','')
    assert re.fullmatch(r'[0-9a-f]{64}',container) and container.startswith(PREFIX), 'wrong full container identity'
    expected_image = image_id(report['image']['Id'])
    p = report['core_policy']
    assert p['vm'] == VM and p['podman_connection'] == CONNECTION, 'wrong original VM connection'
    evidence.update(decision=dict(id=DECISION, date='2026-12-02', approved_by='user',
        scope='exact modern container and report only; no image, volume or other resource'),
        container=container, image=expected_image, acceptance_evidence=False, label=LABEL,
        core_outcome_verified=False, kernel_evidence_label='diagnostic only; not an accepted no-core proof (user declined 2026-12-01)',
        changed_sysctls=False, stage='capturing evidence; nothing removed')
    evidence['captures'] = {}
    def capture(name, args, *, required=True, vm=False):
        try:
            r = vm_read(args) if vm else raw(args, check=False, timeout=120)
            evidence['captures'][name] = dict(arguments=args, returncode=r.returncode, stdout=r.stdout, stderr=r.stderr)
            checkpoint()
            if required:
                assert r.returncode == 0, 'required retirement capture failed: '+name
            return r
        except (OSError, TimeoutError, subprocess.TimeoutExpired) as error:
            evidence['captures'][name] = dict(arguments=args, error=type(error).__name__)
            checkpoint()
            if required:
                raise
            return None
    actual = json.loads(capture('container-inspect', ['inspect',container]).stdout)[0]
    assert actual['Id'] == container and image_id(actual['Image']) == expected_image, 'live container/image differs from report'
    assert actual['State']['Running'], 'live evidence capture requires the still-running owned container'
    boot = capture('vm-boot', ['cat','/proc/sys/kernel/random/boot_id'], vm=True).stdout.strip().replace('-','')
    assert boot == p['vm_boot_id'], 'VM boot identity changed; nothing removed'
    pattern = capture('core-pattern',['od','-An','-v','-tx1','/proc/sys/kernel/core_pattern'],vm=True)
    assert proc_pattern(pattern.stdout) == p['pattern'], 'core pattern differs; nothing removed'
    def host(name, *args, required=True):
        return capture(name,['exec',container,*args],required=required)
    host('journal','journalctl','-b','--no-pager','-o','short-monotonic')
    capture('container-logs',['logs',container])
    units = host('unit-list','systemctl','list-units','--all','--plain','--no-legend','fm-notify-*').stdout
    names = set(re.findall(r'\bfm-notify-[0-9]+(?:-canonical)?\.service\b',units))
    names.update('fm-notify-'+str(i)+'.service' for i in range(len(report['cases'])))
    assert 0 < len(names) <= 64 and 'fm-notify-7.service' in names, 'unexpected unit inventory'
    for unit in sorted(names):
        cat = host(unit+'-cat','systemctl','cat',unit).stdout
        show = host(unit+'-show','systemctl','show',unit,
            '--property=MainPID,ControlPID,ActiveState,SubState,Result,ExecMainCode,ExecMainStatus,FragmentPath,DropInPaths,TimeoutStopFailureMode,TimeoutStartFailureMode,TimeoutStopUSec,TimeoutAbortUSec,KillMode,SendSIGKILL,KillSignal,RestartKillSignal,WatchdogUSec,WatchdogSignal,FinalKillSignal').stdout
        values = dict(line.split('=',1) for line in show.splitlines() if '=' in line)
        assert values.get('MainPID') == '0' and values.get('ControlPID') == '0', 'unit still has a live main/control process; preserve fixture: '+unit
        if unit == 'fm-notify-7.service':
            evidence['timeout_policy_origin'] = timeout_origin(cat,show)
    host('manager-config','systemd-analyze','cat-config','systemd/system.conf',required=False)
    host('manager-version','/usr/lib/systemd/systemd','--version')
    host('manager-package','rpm','-q','systemd')
    origin = evidence['timeout_policy_origin']
    if origin['resolved']:
        host('timeout-source-package','rpm','-qf','--',origin['source'],required=False)
    since = int(datetime(2026,12,1,13,18,23,tzinfo=timezone.utc).timestamp())
    now = capture('vm-time',['date','+%s'],vm=True)
    assert now.stdout.strip().isdigit(), 'VM time unavailable'
    context = dict(boot_id=boot,since=since,until=int(now.stdout.strip()))
    assert context['until'] >= since, 'VM time predates incident'
    # Preserve collector outputs even if the collector is unobservable. This
    # authorization is resource retirement, never a successful Storage:none audit.
    capture('collector-list',['coredumpctl','--no-pager','--since=@'+str(since),'list','_BOOT_ID='+boot],vm=True,required=False)
    capture('collector-journal',core_record_query(context),vm=True,required=False)
    for name in ('mover-core-store-check','mover-entry-core-store-check','mover-kernel-pipe-failures'):
        capture(name,[name],vm=True,required=False)
    # Recheck immutable ownership after all slow captures, before the sole mutation.
    final = json.loads(capture('container-recheck',['inspect',container]).stdout)[0]
    assert final['Id'] == container and image_id(final['Image']) == expected_image, 'identity changed during capture'
    # MainPID/ControlPID=0 do not enumerate leftover cgroup workers. Preserve
    # every container process (comm only, never command arguments/environment).
    roster = host('process-roster','ps','-e','-o','pid,ppid,uid,gid,stat,comm').stdout
    assert roster.strip() and 'PID' in roster.splitlines()[0], 'required process roster unavailable'
    evidence['process_roster_scope'] = 'all processes inside this exact container, including leftover workers and the read-only ps capture'
    evidence['stage'] = 'all evidence preserved; exact container retirement pending'
    checkpoint() # CLI fsyncs a NEW JSON, and verifies original report unchanged.
    raw(['rm','--force',container],timeout=60) # No --volumes; no image/helper/hierarchy operation.
    evidence.update(owned_container_removed=True, stage='container removed; verifying absence')
    checkpoint()
    remaining = raw(['ps','--all','--no-trunc','--format','{{.ID}}']).stdout.splitlines()
    assert container not in remaining, 'owned container still listed after removal'
    evidence.update(retirement_complete=True,stage='exact modern container retired; other resources untouched')
    checkpoint()
