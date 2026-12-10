"""Owned Podman-manager stop policy; never provision a real host via this module."""
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
NAME = '99-file-mover-stop-timeout.conf'
CONTENT = (ROOT/'scripts/bundle/file-mover.service.d'/NAME).read_bytes().replace(b'\r\n',b'\n')
DIGEST = hashlib.sha256(CONTENT).hexdigest()


def manager_major(text):
    match = re.fullmatch(r'Version=([1-9][0-9]{0,5})(?:[.~+ -][ -~]*)?\n?',text)
    if not match: raise ValueError('missing/ambiguous running manager Version')
    return int(match[1])


def install(host, ctl, unit, records):
    assert re.fullmatch(r'fm-notify-[0-9]+(?:-canonical)?\.service',unit), 'not an owned lab unit'
    # This host callback is supplied only after the driver has attested its owned
    # container. Defense against accidentally invoking this on a host callback.
    host('test -f /run/.containerenv')
    version = ctl('show --property=Version').stdout
    major = manager_major(version)
    directory = '/etc/systemd/system/'+unit+'.d'
    path = directory+'/'+NAME
    record = records.setdefault(unit,dict(manager_version=version,major=major,path=path,selected=major>=246))
    assert record['major'] == major and record['manager_version'] == version, 'manager upgraded during fixture; reselect in a new run'
    if major < 246:
        host(f'test ! -e {path} && test ! -L {path}')
        assert not re.search(r'^\s*TimeoutStopFailureMode=',ctl('cat '+unit).stdout,re.M), 'new directive on 228'
        record['verified_absent'] = True
        return record
    if not record.get('installed'):
        host(f'set -eu; test ! -L {directory}; mkdir -p {directory}; if test -e {path} || test -L {path}; then echo owned-output-exists >&2; exit 1; fi; (set -C; umask 022; cat >{path} <<\'POLICY\'\n{CONTENT.decode()}POLICY\n)')
        record.update(installed=True,sha256=DIGEST)
    try:
        ctl('daemon-reload')
        record['definition'] = ctl('cat '+unit).stdout
        raw = ctl('show '+unit+' --property=TimeoutStopFailureMode').stdout
        record['effective_raw'] = raw
        if raw.strip() != 'TimeoutStopFailureMode=terminate':
            raise RuntimeError('effective stop-timeout policy is not terminate; inspect assignments')
        record['effective'] = 'terminate'
        return record
    except Exception:
        # Remove ONLY our exact newly installed bytes. Foreign substitutions are
        # preserved and fail closed; vendor/site drop-ins are never edited.
        host(f'test -f {path} && test ! -L {path} && test "$(sha256sum {path} | cut -d " " -f 1)" = {DIGEST} && rm -- {path}')
        record['removed_after_refusal'] = True
        record['installed'] = False
        ctl('daemon-reload')
        raise


def timeout_evidence(text, unit, pid, mode, seconds):
    """Exact invocation journal, including both no-SIGKILL timeout intervals."""
    active = None
    rows = []
    received = []
    for line in text.splitlines():
        receipt = re.fullmatch(r'\[\s*([0-9]+\.[0-9]+)\] \S+ '+re.escape(unit)+r'\['+str(pid)+r'\]: file-mover: lab_signal_received pid='+str(pid)+r' signal=SIGTERM sequence=([1-9][0-9]*)',line)
        if receipt:
            received.append((float(receipt[1]),int(receipt[2]),line))
        match = re.search(r'\bsystemd\[1\]: '+re.escape(unit)+r': (.*)$',line)
        if not match: continue
        message = match[1]
        fork = re.search(r'\bForked .* as ([1-9][0-9]*)(?:[ .].*)?$',message)
        if fork: active = fork[1]
        if active != str(pid): continue
        stamp = re.match(r'\[\s*([0-9]+\.[0-9]+)\]',line)
        if stamp: rows.append((float(stamp[1]),message,line))
    assert rows, 'missing PID-scoped timeout journal'
    assert not any(re.search(r'(?:Killing process .*signal SIG(?:ABRT|KILL)|Sent signal SIG(?:ABRT|KILL)|status=(?:6/ABRT|9/KILL))',m) for _,m,_ in rows), 'unexpected abort/kill in no-crash timeout'
    stopping = [r for r in rows if f'notification message from PID {pid}' in r[1] and 'STOPPING=1' in r[1]]
    assert len(stopping) == 1, 'missing/duplicate PID STOPPING'
    final = [r for r in rows if re.search(r'Changed (?:stop-sigterm|stop-post) -> final-sigterm',r[1])]
    assert len(final) == 1, 'missing/duplicate FINAL_SIGTERM transition'
    failed = [r for r in rows if "Failed with result 'timeout'" in r[1]]
    assert len(failed) == 1, 'missing/duplicate timeout result'
    terms = [r for r in rows if re.search(r'(?:Killing process '+str(pid)+r' .*signal SIGTERM|Sent signal SIGTERM.*process '+str(pid)+r'\b|Sending SIGTERM.*process '+str(pid)+r'\b)',r[1])]
    first_timeout = [r for r in rows if re.search(r"State '?stop-sigterm'? timed out",r[1])]
    assert len(first_timeout) == 1, 'missing first stop timeout transition'
    # v228 omits signal-send journal lines. Require actual application receipts
    # on BOTH managers, from the qualification receiver that remains live while
    # the main runtime is paused. Journal state transitions alone prove no signal.
    expected_count = 2 if mode == 'manager' else 1
    assert [r[1] for r in received] == list(range(1,expected_count+1)), 'missing/duplicate/out-of-order application SIGTERM receipts'
    initial = [r for r in received if r[0] < first_timeout[0][0]]
    assert len(initial) == (1 if mode == 'manager' else 0), 'wrong received initial SIGTERM count for stop origin'
    final_terms = [r for r in received if r not in initial]
    assert len(final_terms) == 1 and abs(final_terms[0][0]-final[0][0]) < 1, 'missing received final cgroup SIGTERM to original PID'
    # If a manager also logs sends, they must agree with actual delivery.
    assert len(terms) in (0,expected_count), 'partial/unexpected manager SIGTERM send evidence'
    origin = initial[0][0] if mode == 'manager' else stopping[0][0]
    assert final[0][0]-origin >= seconds-.25, 'first manager timeout too early'
    assert failed[0][0]-final[0][0] >= seconds-.25, 'second manager timeout too early'
    return dict(mode=mode,stopping=stopping[0][2],final_sigterm=final_terms[0][2],signal_receipts=[r[2] for r in received],
                manager_signal_lines=[r[2] for r in terms],
                final_transition=final[0][2],timeout_result=failed[0][2],
                first_seconds=final[0][0]-origin,second_seconds=failed[0][0]-final[0][0])


def noncrash_observation(read, before=None):
    """Read-only VM evidence for a no-crash case; never a collector privacy proof."""
    from systemd_core import core_record_query
    def query(args):
        r = read(args)
        if r.returncode: raise RuntimeError('no-crash VM observation unavailable: '+args[0])
        return r.stdout
    boot = query(['cat','/proc/sys/kernel/random/boot_id']).strip().replace('-','')
    assert re.fullmatch(r'[0-9a-f]{32}',boot), 'invalid VM boot ID'
    now = int(query(['date','+%s']).strip())
    stores = {name:query([name]).strip() for name in ('mover-core-store-check','mover-entry-core-store-check')}
    assert all(value in ('absent','empty') for value in stores.values()), 'core store is not empty/verifiable'
    record = dict(boot_id=boot,since=now,stores=stores,changed=False,
                  scope='non-crash observations only; target core-privacy policy remains unqualified')
    if before is not None:
        assert before['boot_id'] == boot and now >= before['since'], 'VM boot/time changed during no-crash case'
        assert now-before['since'] < 300, 'no-crash audit exceeded its bounded journal window'
        text = query(core_record_query(before))
        assert not text.strip(), 'new coredump journal record during no-crash case'
        listing = read(['coredumpctl','--no-pager','--since=@'+str(before['since']),
                        '--until=@'+str(now),'list','_BOOT_ID='+boot])
        combined = listing.stdout+listing.stderr
        assert listing.returncode in (0,1) and re.search(r'No coredumps found\.?',combined), 'coredump list is nonempty/unverifiable'
        record.update(since=before['since'],until=now,journal=text,
                      coredumpctl=dict(exit_code=listing.returncode,stdout=listing.stdout,stderr=listing.stderr))
    return record


def precedence_cases(host,ctl,unit,records):
    """Inactive synthetic unit only; all fixtures have unique owned names."""
    assert manager_major(ctl('show --property=Version').stdout) >= 246
    assert ctl('show '+unit+' --property=ActiveState').stdout.strip() in ('ActiveState=inactive','ActiveState=failed')
    own = '/etc/systemd/system/'+unit+'.d/'+NAME
    # Remove only our verified bytes while testing policy on an inactive unit.
    host(f'test ! -L {own} && test "$(sha256sum {own} | cut -d " " -f 1)" = {DIGEST} && rm -- {own}')
    records[unit]['installed'] = False
    created = []
    results = []
    def put(path,value):
        data = '[Service]\nTimeoutStopFailureMode='+value+'\n'
        directory = path.rsplit('/',1)[0]
        host(f'set -eu; test ! -L {directory}; mkdir -p {directory}; if test -e {path} || test -L {path}; then echo owned-output-exists >&2; exit 1; fi; (set -C; cat >{path} <<\'FIXTURE\'\n{data}FIXTURE\n)')
        created.append((path,hashlib.sha256(data.encode()).hexdigest()))
    def remove(path):
        entry = next(item for item in created if item[0]==path)
        host(f'test ! -L {path} && test "$(sha256sum {path} | cut -d " " -f 1)" = {entry[1]} && rm -- {path}')
        created.remove(entry)
    def check(label,value):
        ctl('daemon-reload')
        raw = ctl('show '+unit+' --property=TimeoutStopFailureMode').stdout
        results.append(dict(case=label,effective=raw,definition=ctl('cat '+unit).stdout))
        assert raw.strip() == 'TimeoutStopFailureMode='+value, 'drop-in precedence differs: '+label
    specific = '/run/systemd/system/'+unit+'.d/98-file-mover-lab-precedence.conf'
    root = '/etc/systemd/system/'+unit+'.d/98-file-mover-lab-precedence.conf'
    wide = '/etc/systemd/system/service.d/98-file-mover-lab-precedence.conf'
    early = '/etc/systemd/system/'+unit+'.d/10-file-mover-lab-early.conf'
    late = '/usr/lib/systemd/system/'+unit+'.d/99-file-mover-lab-late.conf'
    site = '/etc/systemd/system/'+unit+'.d/99-zz-site-policy.conf'
    try:
        put(wide,'abort');put(specific,'terminate')
        check('unit-specific-run-over-type-wide-etc-same-basename','terminate')
        put(root,'abort');check('same-specificity-etc-over-run-same-basename','abort')
        remove(root);remove(specific);remove(wide)
        put(early,'terminate');put(late,'abort')
        check('different-basenames-late-usr-lib-over-early-etc','abort')
        remove(early);remove(late)
        # Real vendor 10-timeout-abort (if shipped) is never edited. Add a
        # uniquely named type-wide 10 fixture too, so this is tested on any distro.
        vendor = '/run/systemd/system/service.d/10-file-mover-lab-vendor-abort.conf'
        put(vendor,'abort')
        install(host,ctl,unit,records)
        check('type-wide-10-abort-followed-by-unit-99-terminate','terminate')
        put(site,'abort')
        try:
            install(host,ctl,unit,records)
        except RuntimeError:
            results.append(dict(case='later-site-override-refused',removed=records[unit].get('removed_after_refusal')))
            assert records[unit].get('removed_after_refusal')
        else:
            raise AssertionError('later site override was not refused')
    finally:
        for path,_ in list(reversed(created)):remove(path)
        # Restore only our policy, and fail if effective verification still fails.
        install(host,ctl,unit,records)
    return results
