"""SD-WD-HISTORY-10K256: offline synthetic fixture; authenticated online clear.

This never accepts a real database path. The caller creates a fresh Case and
copies its closed initialized state to its own new validation output directory.
No claim here authorizes effects on the synthetic claim identities.
"""
import hashlib
from contextlib import closing
import json
from pathlib import Path, PurePosixPath
import secrets
import re
import sqlite3
import time
import uuid

JOBS = 10_000
FILES = 256
CLEAR_BATCH = 32


def clear_batches(jobs=JOBS):
    for first in range(1, jobs+1, CLEAR_BATCH):
        yield list(range(first, min(jobs+1, first+CLEAR_BATCH)))


def clear_history(request, ids, proof):
    # Admin JobSelection uses JSON integer i64 IDs, unlike the producer/status
    # wire's string job IDs. Match retry_context::selection and the TLS tests.
    return request('POST', '/api/v2/admin/jobs/clear-history', {'job_ids': ids},
                   proof, witness=True, selection=ids)


def direct_local_mounts(text, paths):
    """Fail closed on the same subdirectory-bind/alias hazards as ingress_local.

    Inspect the actual service's /proc/PID/mountinfo, not the manager/helper view.
    This is fixture evidence in addition to the product's unchanged checks.
    """
    mounts = []
    def unescape(value):
        return re.sub(r'\\([0-7]{3})',lambda match:chr(int(match[1],8)),value)
    for line in text.splitlines():
        fields = line.split()
        assert '-' in fields, 'malformed history service mountinfo separator'
        split = fields.index('-')
        assert split >= 6 and len(fields) >= split+4, 'malformed history service mountinfo'
        mounts.append(dict(device=fields[2],root=unescape(fields[3]),
                           mount=unescape(fields[4]),filesystem=fields[split+1]))
    # chroot into a non-mount directory may omit the enclosing filesystem's
    # mount point entirely. Like ingress_local, check every visible ancestor;
    # do not invent a '/' record or require one the kernel does not expose.
    assert mounts, 'history service mount inventory empty'
    result = {}
    for path in paths:
        assert path.startswith('/') and '..' not in PurePosixPath(path).parts, 'invalid fixture endpoint path'
        selected = [m for m in mounts if PurePosixPath(path).is_relative_to(m['mount'])]
        for mount in selected:
            assert mount['filesystem'] in ('ext2','ext3','ext4','tmpfs','overlay'), 'history endpoint ancestor is not local'
            assert mount['root']=='/' and mount['mount']!=path, 'history endpoint ancestor is a subdirectory bind or endpoint mount'
            assert sum(m['device']==mount['device'] and m['root']==mount['root'] for m in mounts)==1, 'history endpoint filesystem has a mount alias'
        result[path] = selected
    return result


MOUNTINFO_READ_LIMIT = 4*1024*1024
MOUNTINFO_EVIDENCE_LIMIT = 16*1024


def record_service_mounts(result, pid, inventory, paths):
    # Preserve diagnostics BEFORE validation, including an assertion failure.
    # /proc mountinfo contains fixture mount names, not credentials or payload.
    raw = inventory.encode('utf-8')
    limit = MOUNTINFO_EVIDENCE_LIMIT
    entry = dict(pid=str(pid), source=f'/proc/{pid}/mountinfo',
                 read_limit_bytes=MOUNTINFO_READ_LIMIT, observed_bytes=len(raw),
                 capture_limit_bytes=limit, truncated=len(raw)>limit, passed=False,
                 scope='read-only service mountinfo; chroot-external mounts may be omitted')
    if len(raw) <= limit:
        entry['mountinfo'] = inventory
    else:
        entry.update(mountinfo_prefix=raw[:limit//2].decode('utf-8',errors='ignore'),
                     mountinfo_suffix=raw[-limit//2:].decode('utf-8',errors='ignore'))
    result.setdefault('history_mount_observations',[]).append(entry)
    assert len(raw) <= MOUNTINFO_READ_LIMIT, 'history service mount inventory exceeds product bound'
    layout = direct_local_mounts(inventory,paths)
    entry.update(passed=True,visible_root_entry=any(line.split()[4]=='/' for line in inventory.splitlines()),
                 paths_without_visible_ancestor=[path for path,mounts in layout.items() if not mounts])
    result.setdefault('history_endpoint_mounts',[]).append(dict(pid=str(pid),paths=layout))
    return layout


def safe_error_code(body):
    # Never echo an arbitrary response string, even if it looks like an identifier.
    allowed = {'storage_unavailable', 'service_busy', 'service_stopping',
               'recording_blocked', 'authentication_required', 'admin_request_forbidden',
               'invalid_selection', 'invalid_confirmation', 'invalid_http',
               'invalid_query', 'unexpected_body', 'request_timeout',
               'request_too_large', 'request_headers_too_large', 'internal_error',
               'invalid_cursor', 'method_not_allowed'}
    value = body.get('error') if isinstance(body, dict) else None
    return value if isinstance(value, str) and value in allowed else 'unrecognized_error_code'


def admin_outcome(entry, code, body, started):
    entry.update(http_status=code, elapsed_seconds=round(time.monotonic()-started, 6))
    if code != 200:
        entry['error_code'] = safe_error_code(body)


def require_admin_success(entry):
    assert entry['http_status'] == 200, f'private admin request failed ({entry}; body and headers withheld)'


# Observation only, never an acceptance retry or an extension of startup's 1200 s.
CONFIRMATION_MEASUREMENT_SECONDS = 300


def measure_confirmation(attempt, record, ready_observed, *, checkpoint=None,
                         clock=time.monotonic, wait=time.sleep,
                         budget=CONFIRMATION_MEASUREMENT_SECONDS):
    began = clock()
    end = began+budget
    record.update(status='observing', acceptance_passed=False, budget_seconds=budget,
                  started_after_ready_observed_seconds=began-ready_observed, attempts=[],
                  timing_origin='host monotonic time when start() returned after READY/health/identity checks; elapsed since READY is a lower bound',
                  limitation='first observed successful confirmation, not exact writer command duration or continuous availability')
    delay = 1
    try:
        if checkpoint: checkpoint()
        while clock() < end:
            # First preserve the original failure; avoid immediately flooding the
            # observer with more requests whose replies may already have expired.
            wait(min(delay, max(0, end-clock())))
            if clock() >= end:
                break
            item = attempt()
            finished = clock()
            record['attempts'].append(item)
            if checkpoint: checkpoint()
            if item.get('http_status') == 200:
                record.update(status='first_success_observed',
                              first_success_after_ready_observed_seconds=finished-ready_observed,
                              first_success_after_measurement_started_seconds=finished-began)
                return
            if not (item.get('http_status') == 503 and
                    item.get('error_code') in ('storage_unavailable','service_busy')):
                record['status'] = 'nonretryable_observation'
                return
            delay = min(delay*2, 5)
        record.update(status='observation_window_exhausted',
                      no_success_through_after_ready_observed_seconds=clock()-ready_observed)
    except Exception as error:
        # Measurement must never replace the strict acceptance failure, or echo
        # arbitrary transport exceptions that could carry private HTTP bytes.
        record.update(status='observation_error', error_type=type(error).__name__)
    finally:
        record['elapsed_seconds'] = clock()-began
        if checkpoint: checkpoint()


def confirmation_with_measurement(request, path, ids, requests, result, ready_observed,
                                  checkpoint=None, **measurement_options):
    try:
        return request('GET', path, witness=True, selection=ids)
    except AssertionError:
        failure = requests[-1] if requests else {}
        if (failure.get('operation') == 'confirmation' and failure.get('http_status') == 503
                and failure.get('error_code') in ('storage_unavailable','service_busy')
                and 'history_confirmation_availability_measurement' not in result):
            record = dict(strict_failure=dict(failure), measurement_only=True,
                          strict_failure_after_ready_observed_seconds=
                          failure['start']+failure['elapsed_seconds']-ready_observed)
            result['history_confirmation_availability_measurement'] = record
            try:
                measure_confirmation(
                    lambda: request('GET', path, selection=ids, measurement=True), record,
                    ready_observed, checkpoint=checkpoint, **measurement_options)
            except Exception as error:
                record.update(status='observation_error', error_type=type(error).__name__)
        # Even a later 200 cannot repair this failed acceptance request. No POST
        # clear follows it. The exact original assertion is preserved.
        raise


def identity_digest(generator, recording, directory, files, sizes=None):
    frame = bytearray(b'BFM-REQUEST-IDENTITY\0v1\0')
    def string(value):
        encoded = value.encode()
        frame.extend(len(encoded).to_bytes(4, 'big'))
        frame.extend(encoded)
    for value in (generator, recording, directory):
        string(value)
    paths = sorted(files, key=lambda p: p.encode())
    frame.extend(len(paths).to_bytes(4, 'big'))
    for path in paths:
        string(path)
    frame.append(int(sizes is not None))
    if sizes is not None:
        for path in paths:
            frame.extend(int(sizes[path]).to_bytes(8, 'big'))
    return hashlib.sha256(frame).digest()


def checkpoint_fixture(path):
    """Only a generated host-local fixture; never unlink SQLite sidecars."""
    assert path.is_file() and not path.is_symlink() and path.parent.name.startswith('systemd-'), 'not an owned synthetic fixture database'
    with closing(sqlite3.connect(path, timeout=0)) as db:
        result = db.execute('PRAGMA wal_checkpoint(TRUNCATE)').fetchone()
        assert result and result[0] == 0, 'synthetic fixture checkpoint busy/incomplete'
    assert not Path(str(path)+'-wal').exists() and not Path(str(path)+'-shm').exists(), 'synthetic fixture sidecars remain after checkpoint/close'


def settle_account_inspection(c, start, stop, closed):
    # Read-only StateInspection can leave empty WAL/SHM even after real closure.
    # Let the real writer recover/checkpoint them and close normally. No deletes.
    c.result['history_stage'] = 'empty-state-writer-close'
    pid = start(c)
    result = stop(c)
    closed()
    c.result['empty_state_writer_close'] = dict(pid=pid, manager=result,
        scope='fixture preparation before 10K256 population; not large-history startup measurement')


def populate(path, config, jobs=JOBS, files=FILES):
    assert path.is_file() and path.parent.name.startswith('systemd-')
    names = [f'file-{i:03}' for i in range(files)]
    with closing(sqlite3.connect(path)) as db, db:
        db.execute('PRAGMA foreign_keys=ON')
        assert db.execute('SELECT count(*) FROM jobs').fetchone()[0] == 0
        assert db.execute("SELECT count(*) FROM source_enrollment").fetchone()[0] == 1
        for job in range(1, jobs+1):
            recording = str(uuid.UUID(int=job))
            relative = f'history-{job}'
            directory = config['source_root']+'/'+relative
            db.execute('INSERT INTO jobs(job_id,generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,identity_kind,recording_uuid,request_identity_version,request_identity_sha256) VALUES(?,?,NULL,?,?,?,?,?,?,0,0,300,?,1,?,1,?)',
                       (job, config['generator_id'], directory, config['source_binding']['root_id'],
                        config['source_root'], relative, config['destination_binding']['root_id'],
                        config['destination_root'], files, uuid.UUID(recording).bytes,
                        identity_digest(config['generator_id'], recording, directory, names)))
            # Match Database::accept: durable binding assertion; observation stays
            # NULL until actual destination authorization (none for cancelled fixtures).
            db.execute('INSERT INTO destination_bindings(job_id,binding) VALUES(?,?)',
                       (job, json.dumps(config['destination_binding'], separators=(',', ':'))))
            db.executemany('INSERT INTO files VALUES(?,?,?,NULL)', [(job, i, name) for i, name in enumerate(names)])
            # Same synthetic identity shape/size as the 10K256 store regression.
            identity = '1:1:2:1000:7:1:0:1'
            db.executemany('INSERT INTO claims VALUES(?,?,?,?,?,?,?,?,?,1)',
                           [(job, i, config['source_root'], relative+'/'+name, f'{job}-{i}',
                             identity, identity, identity, identity) for i, name in enumerate(names)])
            db.execute("INSERT INTO cancellations VALUES(?,'Cancelled','fixture-admin',1,1)", (job,))
        assert db.execute('SELECT count(*) FROM claims WHERE done=1').fetchone()[0] == jobs*files
        assert db.execute('SELECT count(*) FROM destination_bindings').fetchone()[0] == jobs
        assert not db.execute('SELECT job_id FROM jobs EXCEPT SELECT job_id FROM destination_bindings').fetchall()
        assert not db.execute('PRAGMA foreign_key_check').fetchall()
    checkpoint_fixture(path)
    return dict(jobs=jobs, files=jobs*files, completed_claims=jobs*files,
                state='settled Cancelled; synthetic identities, no physical payloads')


def admin_display_poll(stdin_exec, manager_creds, cookie, csrf):
    """Real display Page query over admin HTTPS; credentials stay on stdin."""
    assert cookie and csrf and not any(c in cookie+csrf for c in '\r\n'), 'invalid fixture session headers'
    raw = (f'GET /api/v2/admin/jobs?limit=1 HTTP/1.1\r\n'
           f'Host: localhost:19880\r\nOrigin: https://localhost:19880\r\nConnection: close\r\n'
           f'Cookie: {cookie}\r\nMover-CSRF-Token: {csrf}\r\nContent-Length: 0\r\n\r\n').encode()
    reply = stdin_exec(f'openssl s_client -quiet -ign_eof -no_ticket -tls1_2 -alpn http/1.1 -verify_return_error -CAfile {manager_creds}/ca.pem -connect 127.0.0.1:19880 -servername localhost',
                       raw, manager=True, phase='history-display-poll', timeout=20, record_operation=False)
    code, _, body = parse_http(reply)
    assert code == 200, f'history admin display read failed (status={code} error_code={safe_error_code(body)}; body withheld)'
    assert isinstance(body, dict) and body.keys() >= {'items','next_cursor','confirmation'} and isinstance(body.get('items'), list) and len(body['items']) <= 1, 'invalid history display page (body withheld)'
    assert body.get('confirmation') is None, 'display poll must not request action confirmation'
    return dict(http_status=code, item_count=len(body['items']))


def display_poll_evidence(samples, witnesses, clear_started, clear_finished):
    assert samples and all(s['http_status'] == 200 and s['end'] >= s['start'] for s in samples), 'missing or failed admin display samples'
    assert any(s['start'] >= clear_started and s['end'] <= clear_finished for s in samples), 'no complete admin display poll during online clear'
    assert any(s['start'] < w['end'] and s['end'] > w['start'] for s in samples for w in witnesses if w['kind'] == 'POST'), 'admin display polls did not overlap a clear request'
    values=sorted(s['end']-s['start'] for s in samples)
    def percentile(fraction):
        import math
        return values[max(0, math.ceil(len(values)*fraction)-1)]
    return dict(count=len(values),p50=percentile(.5),p95=percentile(.95),p99=percentile(.99),maximum=values[-1],
                scope='end-to-end admin HTTPS incl. TLS client/Podman overhead; not isolated SQL latency')


def checkpoint_gap_bound(intervals):
    assert len(intervals) >= 2, 'missing writer witnesses'
    for interval in intervals:
        assert interval['start'] <= interval['end']
    bounds = []
    for previous, current in zip(intervals, intervals[1:]):
        assert previous['end'] <= current['start'], 'writer witness intervals overlap'
        bounds.append(current['end']-previous['start'])
    return max(bounds)


def _parse_http(raw):
    # Private admin response; never include bytes in errors/reports.
    assert len(raw) <= 131072, 'private HTTP response exceeds bound'
    head, body = raw.split(b'\r\n\r\n', 1)
    fields = head.split(b'\r\n')
    code = int(fields[0].split()[1])
    headers = {}
    for field in fields[1:]:
        key, value = field.split(b':', 1)
        key = key.lower()
        assert key not in headers, 'duplicate private response header'
        headers[key] = value.strip()
    assert b'transfer-encoding' not in headers
    assert int(headers[b'content-length']) == len(body)
    return code, headers, json.loads(body) if body else None


def parse_http(raw):
    try:
        return _parse_http(raw)
    except (ValueError, IndexError, KeyError, AssertionError):
        raise ValueError('invalid private HTTP response (bytes withheld)') from None


def exercise(c, host, execute, output, client, *, install, ctl, props, start, stop,
             journal, receipts, copy, stdin_exec, cursor, check_lifecycle, checkpoint=None):
    def closed():
        value = json.loads(execute(f'{c.binary} --status {c.config_path}', '1000:1000').stdout)
        assert value['phase'] == 'NoActiveOwner', 'offline fixture preparation requires confirmed closed ownership'
        execute(f'test ! -e {c.base}/state/jobs.sqlite-wal; test ! -e {c.base}/state/jobs.sqlite-shm', '1000:1000')
    closed()
    def copy_database(arguments):
        closed()
        for value in arguments[1:]:
            if not value.startswith(client+':'):
                path = Path(value)
                assert not Path(str(path)+'-wal').exists() and not Path(str(path)+'-shm').exists(), 'offline DB sidecars present'
        c.result['history_stage'] = 'offline-database-copy'
        if checkpoint: checkpoint()
        began = time.monotonic()
        copy(arguments, timeout=300)
        c.result.setdefault('database_copy_seconds', []).append(round(time.monotonic()-began, 3))
        if checkpoint: checkpoint()
    # Only fixture-owned account/key material; values never enter argv/reports.
    account, creds, operator = (c.base+'/'+n for n in ('account', 'credentials', 'operator'))
    execute(f'umask 077; mkdir {account} {creds} {operator}; chmod 700 {account} {creds} {operator}', '1000:1000')
    public = dict(c.config)
    public['native_ingress'] = dict(transport='http', operator_socket=operator+'/api.sock')
    public['admin_ingress'] = dict(bind='127.0.0.1:19880', authority='localhost:19880',
                                  server_certificates=[creds+'/server.der'], server_key=creds+'/server.key.der',
                                  server_ca_certificates=[creds+'/ca.der'], account_directory=account)
    public['max_retained_jobs'] = JOBS
    # Generate local CA + server using manager OpenSSL; no downloads/installs.
    manager_creds = '/sles'+creds
    host(f"umask 077; cd {manager_creds}; printf '%s\\n' '[req]' 'distinguished_name=dn' 'x509_extensions=v3_ca' '[dn]' '[v3_ca]' 'basicConstraints=critical,CA:TRUE' 'keyUsage=critical,keyCertSign,cRLSign' >ca.conf; openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 2 -config ca.conf -subj /CN=Fixture-CA -keyout ca.key -out ca.pem >/dev/null 2>&1; openssl req -new -newkey rsa:2048 -nodes -sha256 -subj /CN=localhost -keyout server.key -out server.csr >/dev/null 2>&1; printf '%s\\n' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature' 'extendedKeyUsage=serverAuth' 'subjectAltName=DNS:localhost,IP:127.0.0.1' >extensions; openssl x509 -req -sha256 -days 2 -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -extfile extensions -out server.pem >/dev/null 2>&1; openssl x509 -in ca.pem -outform DER -out ca.der; openssl x509 -in server.pem -outform DER -out server.der; openssl pkcs8 -topk8 -nocrypt -in server.key -outform DER -out server.key.der; rm ca.key server.key server.csr extensions ca.conf; chmod 600 *", user='1000:1000')
    execute(f"cat >{c.config_path} <<'JSON'\n{json.dumps(public)}\nJSON", '1000:1000')
    password = secrets.token_urlsafe(24)
    stdin_exec(f'{c.binary} --admin-account-init {c.config_path} --account-dir {account} --stdin',
               json.dumps(dict(username='fixture-admin', password=password, confirm_password=password)).encode(),
               phase='history-account-init-empty-state', timeout=60)
    c.config = public
    def start_with_layout(case):
        pid = start(case)
        inventory = execute(f'head -c {MOUNTINFO_READ_LIMIT+1} /proc/{pid}/mountinfo', '1000:1000').stdout
        record_service_mounts(case.result,pid,inventory,[operator+'/api.sock',account,creds])
        return pid
    # Drain RO inspection residue while the state is still empty, without
    # weakening the absent-sidecar checks on any later copy/replacement.
    settle_account_inspection(c, start_with_layout, stop, closed)
    local = output/(c.label+'-history.sqlite')
    copy_database(['cp', client+':'+c.base+'/state/jobs.sqlite', str(local)])
    assert not local.is_symlink()
    c.result['history_stage'] = 'populate-10000x256'
    if checkpoint: checkpoint()
    stage = time.monotonic()
    c.result['dataset'] = populate(local, c.config)
    c.result['dataset_build_seconds'] = round(time.monotonic()-stage, 3)
    if checkpoint: checkpoint()
    with local.open('rb') as stream:
        c.result['dataset_sha256'] = hashlib.file_digest(stream, 'sha256').hexdigest()
    pristine = output/(c.label+'-pristine.sqlite')
    # Keep a validated pre-clear copy; this file never becomes a running database.
    import shutil
    for path in (local, pristine):
        assert not Path(str(path)+'-wal').exists() and not Path(str(path)+'-shm').exists(), 'sidecars before pristine copy'
    shutil.copyfile(local, pristine)
    copy_database(['cp', str(local), client+':'+c.base+'/state/jobs.sqlite'])
    execute(f'chown 1000:1000 {c.base}/state/jobs.sqlite; chmod 600 {c.base}/state/jobs.sqlite')
    # Corrupted-final-job control: same private state, no payload effects.
    with closing(sqlite3.connect(local)) as db, db:
        db.execute('UPDATE jobs SET file_count=255 WHERE job_id=10000')
    checkpoint_fixture(local)
    c.result['history_stage'] = 'large-history-startup'
    began = time.monotonic()
    pid = start_with_layout(c)
    ready_observed = time.monotonic()
    c.result['history_ready_observed_host_monotonic_seconds'] = ready_observed
    start_properties = props(c.unit)
    restart_key = 'ExecMainStartTimestampMonotonic'
    assert int(start_properties[restart_key]) > 0
    c.result['history_restart_observation'] = dict(initial=start_properties,
        native_NRestarts_supported='NRestarts' in start_properties,
        fallback='unchanged main PID and exact main start timestamp; v228 has no NRestarts DBus property')
    def same_owner():
        now = props(c.unit)
        assert now['MainPID'] == pid and now[restart_key] == start_properties[restart_key] and now['Result'] == start_properties['Result'], (start_properties, now)
        if 'NRestarts' in start_properties:
            assert now['NRestarts'] == start_properties['NRestarts'], (start_properties, now)
    c.result['startup_validation_and_readers_seconds'] = time.monotonic()-began
    cookie, csrf = None, None
    witnesses = []
    def capture_failure():
        if 'history_admin_failure_proc' in c.result:
            return
        from systemd_startup_probe import proc_command, MAX_BYTES
        evidence = {}
        c.result['history_admin_failure_proc'] = evidence
        try:
            current = props(c.unit)
            evidence['manager'] = {k: current.get(k) for k in
                ('MainPID', 'ActiveState', 'SubState', 'Result', 'ExecMainCode', 'ExecMainStatus')}
            if current['MainPID'] == pid:
                sample = host(proc_command(pid), check=False, timeout=3)
                evidence.update(returncode=sample.returncode, stdout=sample.stdout[:MAX_BYTES],
                                stderr=sample.stderr[:1024])
            else:
                evidence['capture_skipped'] = 'original main PID no longer owns unit'
        except Exception as error:
            evidence['capture_error'] = type(error).__name__
        if checkpoint: checkpoint()

    def request(method, path, data=None, proof=None, witness=False, selection=None, measurement=False):
        nonlocal cookie, csrf
        if measurement:
            same_owner() # never measure a replacement process as recovery
        payload = b'' if data is None else json.dumps(data).encode()
        headers = [f'{method} {path} HTTP/1.1', 'Host: localhost:19880', 'Connection: close',
                   'Content-Type: application/json', 'Origin: https://localhost:19880', f'Content-Length: {len(payload)}']
        if cookie:
            headers += ['Cookie: '+cookie, 'Mover-CSRF-Token: '+csrf]
        if proof:
            headers.append('Mover-Confirmation: '+proof)
        raw = ('\r\n'.join(headers)+'\r\n\r\n').encode()+payload
        started = time.monotonic()
        operation = 'login' if path.endswith('/login') else 'clear' if method == 'POST' else 'confirmation'
        entry = dict(sequence=len(c.result.setdefault('history_admin_requests', []))+1,
                     operation=operation, start=started, request_target_bytes=len(path.encode()),
                     measurement_only=measurement)
        if selection is not None:
            entry.update(selection_count=len(selection), first_job=selection[0], last_job=selection[-1])
        c.result['history_admin_requests'].append(entry)
        try:
            reply = stdin_exec(f'openssl s_client -quiet -ign_eof -no_ticket -tls1_2 -alpn http/1.1 -verify_return_error -CAfile {manager_creds}/ca.pem -connect 127.0.0.1:19880 -servername localhost', raw, manager=True, phase='history-admin-'+method+'-'+operation, timeout=20)
            code, h, body = parse_http(reply)
            admin_outcome(entry, code, body, started)
        except Exception as error:
            entry.update(transport_error=type(error).__name__, elapsed_seconds=round(time.monotonic()-started, 6))
            capture_failure()
            raise
        if checkpoint: checkpoint()
        if measurement:
            return dict(entry)
        if code != 200:
            capture_failure()
        require_admin_success(entry)
        if b'set-cookie' in h:
            cookie = h[b'set-cookie'].decode().split(';', 1)[0]
            csrf = h[b'mover-csrf-token'].decode()
        if witness:
            witnesses.append(dict(start=started, end=time.monotonic(), kind=method))
        return body
    request('POST', '/api/v2/admin/login', dict(username='fixture-admin', password=password))
    password = None
    from concurrent.futures import ThreadPoolExecutor
    import threading
    poll_done = threading.Event()
    poll_ready = threading.Event()
    # Freeze the authenticated read-only client credentials after login. Neither
    # polling nor action responses need to mutate them during this fixture.
    poll_cookie, poll_csrf = cookie, csrf
    def poll():
        samples = []
        while not poll_done.is_set():
            began = time.monotonic()
            sample = admin_display_poll(stdin_exec, manager_creds, poll_cookie, poll_csrf)
            sample.update(start=began, end=time.monotonic())
            samples.append(sample)
            poll_ready.set()
            poll_done.wait(.1)
        return samples
    c.result['history_poll_scope'] = 'authenticated admin HTTPS GET /api/v2/admin/jobs?limit=1; display Page through ReadStore, concurrent with writer clear'
    cleared, latencies = 0, []
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(poll)
        try:
            ready_until = time.monotonic()+30
            while not poll_ready.wait(.05):
                if pending.done(): pending.result() # propagate the actual refusal
                assert time.monotonic() < ready_until, 'history display poll did not become ready'
            clear_started = time.monotonic()
            # Confirmation uses the unchanged 2 s observer deadline; clear
            # stays on the writer. Selection remains below the 256-ID limit.
            for ids in clear_batches():
                if pending.done(): pending.result() # stop actions promptly after a display refusal
                query = ','.join(map(str, ids))
                confirmation = confirmation_with_measurement(request,
                    '/api/v2/admin/jobs?confirm_action=clear-history&job_ids='+query, ids,
                    c.result['history_admin_requests'], c.result, ready_observed, checkpoint)
                began = time.monotonic()
                result = clear_history(request, ids, confirmation['confirmation']['token'])
                assert result['cleared_count'] == len(ids), 'online clear skipped history'
                cleared += result['cleared_count']
                latencies.append(time.monotonic()-began)
                same_owner()
            # Bracket completion with another fresh writer-side scope lookup.
            confirmation_with_measurement(request,
                f'/api/v2/admin/jobs?confirm_action=clear-history&job_ids={JOBS}', [JOBS],
                c.result['history_admin_requests'], c.result, ready_observed, checkpoint)
            clear_finished = time.monotonic()
        finally:
            poll_done.set()
        samples = pending.result()
        c.result['history_display_poll_distribution_seconds'] = display_poll_evidence(samples,witnesses,clear_started,clear_finished)
        c.result['history_display_poll_samples'] = samples
        c.result['history_status_poll_seconds'] = [s['end']-s['start'] for s in samples]
        c.result['history_display_poll_clear_window'] = dict(start=clear_started,end=clear_finished)
    cookie, csrf = None, None
    bound = checkpoint_gap_bound(witnesses)
    assert bound < 60, 'writer checkpoint interval upper bound reached freshness'
    lines = receipts(journal(c.unit), pid)
    assert not any('Critical loop progress stale' in r for r in lines)
    # Include at least three full default-profile heartbeats even if clear ran
    # quickly. Never count startup (before READY) as a live-watchdog interval.
    until = time.monotonic()+125
    while sum('WATCHDOG=1' in r for r in receipts(journal(c.unit), pid)) < 3:
        assert time.monotonic()<until, 'history watchdog did not remain armed'
        same_owner()
        time.sleep(1)
    stop(c)
    final = output/(c.label+'-cleared.sqlite')
    copy_database(['cp', client+':'+c.base+'/state/jobs.sqlite', str(final)])
    with closing(sqlite3.connect(final)) as db:
        assert all(db.execute(f'SELECT count(*) FROM {table}').fetchone()[0] == 0 for table in ('jobs', 'files', 'claims'))
    # Run corrupt-startup refusal LAST: opening a failed-validation database may
    # legitimately leave WAL/SHM. Never delete them or replace that database.
    copy_database(['cp', str(local), client+':'+c.base+'/state/jobs.sqlite'])
    execute(f'chown 1000:1000 {c.base}/state/jobs.sqlite; chmod 600 {c.base}/state/jobs.sqlite')
    c.result['history_stage'] = 'corrupt-final-job-startup-control'
    install(c)
    negative_mark = cursor()
    ctl(f'start --no-block {c.unit}')
    from systemd_startup_probe import StartupProbe
    observation = StartupProbe(c.result, host, c.result['history_stage'], checkpoint)
    end = time.monotonic()+1200
    while True:
        current = props(c.unit)
        observation.observe(current)
        if current['ExecMainStatus'] == '1':
            break
        assert time.monotonic()<end, 'corrupt final history row did not refuse'
        time.sleep(.2)
    ctl(f'stop {c.unit}', check=False)
    # Failed startup can leave valid SQLite sidecars. No copy/replace follows.
    check_lifecycle(c, after=negative_mark, ready=False, failed=True)
    c.result['corrupt_final_job_refused_without_ready'] = True
    c.result.update(online_cleared_count=cleared, online_batch_seconds=latencies,
                    writer_checkpoint_intervals=witnesses,
                    writer_checkpoint_gap_upper_bound_seconds=bound,
                    checkpoint_evidence='Successful fresh writer-side confirmation/clear requests bracket actual dispatch-entry pulses; end(next)-start(previous) bounds adjacent checkpoint gaps throughout online clear. Not exact internal timestamp telemetry.',
                    passed=True)
