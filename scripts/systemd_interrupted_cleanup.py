"""Cleanup of exactly the interrupted 228 fixture identified by the user.

Recovery observations are not reconstructed startup evidence or qualification.
"""
import hashlib
import json
import re
from datetime import datetime, timezone
from pathlib import Path

from systemd_cleanup import HELPERS, ROOT, image_id, require_no_core_termination
from systemd_core import policy, proc_pattern
from systemd_acceptance import KINDS, ABORT_KINDS

RUN = 'systemd-20261201T134735Z-3a2156ab'
CONTAINER = 'c4870a52377da19f66b804c83252d39d9f1f85bad45151ab097454324896e466'
IMAGE = '963fb250282f2f6c2d4d645c340373478d498db0f4620d65798fc783b2f89d5b'
OWNER = '3e2759fa5c094346b4f14e7e1a99f46a'
LABEL = 'interrupted fixture cleanup, NOT acceptance evidence'


def validate_progress(directory, rows):
    assert directory.name == RUN and not (directory/'report.json').exists(), 'only the named interrupted run without report.json is supported'
    assert isinstance(rows,list) and 0 < len(rows) <= 28, 'missing/unexpected interrupted case progress'
    # This one historical run predates verified terminate policy. New matrix
    # inclusion must never retroactively authorize its incomplete-stop cleanup.
    seen = set()
    for row in rows:
        assert isinstance(row,dict) and row.get('case') in set(KINDS)-ABORT_KINDS and not row.get('case','').startswith('incomplete-stop'), 'abort-capable/unknown case in interrupted progress; ordinary cleanup refused'
        assert row.get('profile') in ('debug','release') and type(row.get('production')) is bool, 'invalid progress profile/artifact'
        key=(row['case'],row['profile'],row['production'])
        assert key not in seen, 'duplicate case progress'
        seen.add(key)
        assert not row.get('unexpected_abort_journal') and 'core outcome unverified' not in row.get('cleanup_error',''), 'progress records an unverified core outcome'


def cleanup(directory, rows, raw, vm_read, approved, evidence, checkpoint):
    directory=Path(directory)
    validate_progress(directory,rows)
    evidence.update(container=CONTAINER,image=IMAGE,owner_nonce=OWNER,label=LABEL,
        acceptance_evidence=False,changed_sysctls=False,
        authorization='exact interrupted fixture cleanup requested after user supplied full container/image/nonce identity',
        startup_manifest_available=False, stage='recovering live identity; nothing removed',captures={})
    def capture(name,args,vm=False):
        r=vm_read(args) if vm else raw(args,check=False,timeout=120)
        evidence['captures'][name]=dict(arguments=args,returncode=r.returncode,stdout=r.stdout,stderr=r.stderr)
        checkpoint()
        assert r.returncode == 0, 'required interrupted-cleanup evidence unavailable: '+name
        return r.stdout
    def host(name,*args): return capture(name,['exec',CONTAINER,'/usr/local/libexec/enter-228.sh',*args])
    def identity(value):
        assert value['Id'] == CONTAINER and image_id(value['Image']) == IMAGE, 'live immutable container/image differs from supplied identity'
        assert value['State']['Running'], 'live evidence required before interrupted cleanup'
        expected='FILE_MOVER_CGROUP_OWNER='+OWNER
        owners=[v for v in value['Config']['Env'] if v.startswith('FILE_MOVER_CGROUP_OWNER=')]
        assert owners == [expected], 'owner nonce differs or is ambiguous'
        started=datetime.fromisoformat(value['State']['StartedAt'].replace('Z','+00:00')).astimezone(timezone.utc)
        expected_start=datetime(2026,12,1,13,47,42,464357,tzinfo=timezone.utc)
        assert abs((started-expected_start).total_seconds()) < .000001, 'container was restarted or start identity differs'
    actual=json.loads(capture('container-inspect',['inspect',CONTAINER]))[0]
    identity(actual)
    logs=capture('container-logs',['logs',CONTAINER])
    marker='FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+OWNER
    assert logs.splitlines().count(marker) == 1, 'original owned bootstrap attestation absent/ambiguous'
    assert host('owned-group','cat','/run/fm-owned-cgroup-name').strip() == 'file-mover-owned-'+OWNER, 'live hierarchy owner differs'
    for name in HELPERS:
        expected=hashlib.sha256((ROOT/'scripts/systemd'/name).read_bytes()).hexdigest()
        observed=host(name+'-hash','sha256sum','/usr/local/libexec/'+name).split()
        assert observed and observed[0] == expected, 'executed bootstrap helper differs: '+name
    frozen=json.loads(capture('image-inspect',['image','inspect',IMAGE]))[0]
    assert image_id(frozen['Id']) == IMAGE and frozen['Config']['Cmd'] == ['/usr/local/libexec/boot-228-approved.sh'], 'wrong bootstrap image'
    pattern=capture('current-core-pattern',['od','-An','-v','-tx1','/proc/sys/kernel/core_pattern'],vm=True)
    evidence['current_core_policy']=policy(proc_pattern(pattern),approved)
    evidence['observed_vm_boot_id']=capture('current-vm-boot',['cat','/proc/sys/kernel/random/boot_id'],vm=True).strip()
    evidence['identity_basis']='user-supplied immutable container/image/nonce/start time plus live bootstrap attestations; not original startup evidence'
    units=sorted(p for p in directory.glob('fm-notify-*.service') if re.fullmatch(r'fm-notify-[0-9]+\.service',p.name))
    assert units and len(units) <= 28, 'saved fixture unit definitions unavailable/unexpected'
    for path in units:
        assert not path.is_symlink(), 'saved unit definition is a symlink'
        value=host(path.name+'-file','cat','/etc/systemd/system/'+path.name)
        assert value == path.read_text(encoding='utf-8'), 'live fixture unit differs from interrupted output: '+path.name
        host(path.name+'-show','systemctl','show',path.name,
             '--property=MainPID,ControlPID,ActiveState,SubState,Result,ExecMainCode,ExecMainStatus')
    journal_args=['journalctl','-b','--no-pager','-o','short-monotonic','_PID=1']
    journal=host('manager-journal',*journal_args)
    require_no_core_termination(journal)
    evidence['core_check']='no core-producing termination observed in current manager journal; no crash-collector proof claimed'
    # Recheck both immutable ownership and the journal after the slower captures.
    identity(json.loads(capture('container-recheck',['inspect',CONTAINER]))[0])
    require_no_core_termination(host('manager-journal-recheck',*journal_args))
    validate_progress(directory,rows) # A newly finalized report now blocks recovery cleanup.
    evidence['stage']='identity and live evidence preserved; exact owned teardown pending'
    checkpoint() # New JSON is fsynced and original progress rehashed by the CLI.
    raw(['rm','--force',CONTAINER],timeout=60) # Deliberate disposable-fixture teardown, not stop-timeout escalation.
    evidence.update(owned_container_removed=True,stage='container removed; nonce-scoped hierarchy release pending')
    checkpoint()
    result=raw(['run','--rm','--pull=never','--network=none','--privileged','--cgroupns=host',
                IMAGE,'/usr/local/libexec/cleanup-228.sh',OWNER],check=False,timeout=60)
    evidence['owned_cgroup_cleanup']=dict(returncode=result.returncode,stdout=result.stdout,stderr=result.stderr)
    checkpoint()
    assert result.returncode == 0, 'owned empty-cgroup cleanup refused; no broader cleanup attempted'
    after=raw(['run','--rm','--pull=never','--network=none','--cap-drop=all','--cgroupns=host',IMAGE,'/bin/cat','/proc/self/cgroup']).stdout
    evidence['post_cleanup_cgroups']=after
    assert 'name=systemd' not in after, 'legacy hierarchy remains; preserve cleanup ledger'
    remaining=raw(['ps','--all','--no-trunc','--format','{{.ID}}']).stdout.splitlines()
    assert CONTAINER not in remaining, 'container remains after teardown'
    evidence.update(stage='exact interrupted container cleaned and owned hierarchy released',cleanup_complete=True)
    checkpoint()
