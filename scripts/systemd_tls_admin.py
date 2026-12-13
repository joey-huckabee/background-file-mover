"""Manager-owned HTTPS/auth checks. All credentials stay in the owned fixture."""
import json
import re
import secrets
import time
from systemd_history import parse_http, record_service_mounts, MOUNTINFO_READ_LIMIT

REQUIRED = ('no-client-certificate','unlisted-client','producer-admin-denied',
            'producer-status-denied','anonymous-session','wrong-origin-login',
            'wrong-password','login-a','login-b','authenticated-session',
            'empty-history','producer-submit','producer-replay','admin-detail',
            'logout-wrong-csrf','logout-wrong-origin','logout','revoked-a',
            'revoked-b','login-before-restart','restart-session-invalid',
            'login-after-restart','history-after-restart','custody-replay-after-restart',
            'private-status')


def check_operations(rows):
    assert [r['id'] for r in rows] == list(REQUIRED), 'TLS/admin operation coverage/order differs'
    assert all(r['passed'] for r in rows), 'TLS/admin required operation failed'


def certificate_refusal(proof):
    """Only received OpenSSL alerts count; retain bounded alert-only diagnostics."""
    text = proof.decode('utf-8', errors='replace')
    header = re.match(r'exit_code=(\d+)\napplication_output_present=([01])\n', text)
    lines = [''.join(ch for ch in line if ch.isprintable())[:1024]
             for line in text.splitlines() if 'alert' in line.lower()][:8]
    received = False
    for line in lines:
        # OpenSSL 1.0.2 may know the alert number but not its TLS alert name.
        # These read-side function names distinguish an incoming peer alert
        # from local verification errors or an alert written by the client.
        read_side = re.search(r':(?:ssl\w*read_bytes|ssl\w*get_server_hello|ssl\w*get_record):', line, re.I)
        number = re.search(r'\bSSL alert number (116|40|42)\b', line, re.I)
        name = re.search(r'\balert (?:handshake failure|certificate required|bad certificate)\b', line, re.I)
        if read_side and (number or name):
            received = True
    evidence = dict(alert_lines=lines, received_certificate_alert=received)
    if header:
        evidence.update(exit_code=int(header[1]), application_output_present=header[2] == '1')
    evidence['passed'] = bool(header and int(header[1]) != 0 and header[2] == '0' and received)
    return evidence


def exercise(c, host, execute, stdin_exec, *, start, stop, props):
    private = c.base+'/credentials'
    account, operator = c.base+'/account', c.base+'/operator'
    execute(f'umask 077; mkdir {private} {account} {operator}; chmod 700 {private} {account} {operator}', '1000:1000')
    manager = '/sles'+private
    # Fixed fixture filenames/subjects only. Private keys never leave this directory.
    host(f'''set -eu; umask 077; cd {manager}
printf '%s\\n' '[req]' 'distinguished_name=dn' 'x509_extensions=v3_ca' '[dn]' '[v3_ca]' 'basicConstraints=critical,CA:TRUE' 'keyUsage=critical,keyCertSign,cRLSign' >ca.conf
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 2 -config ca.conf -subj /CN=Fixture-CA -keyout ca.key -out ca.pem >/dev/null 2>&1
for name in server client unlisted; do
openssl req -new -newkey rsa:2048 -nodes -sha256 -subj /CN=localhost -keyout "$name.key" -out "$name.csr" >/dev/null 2>&1
if test "$name" = server; then purpose=serverAuth; else purpose=clientAuth; fi
printf '%s\\n' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature' "extendedKeyUsage=$purpose" 'subjectAltName=DNS:localhost,IP:127.0.0.1' >extensions
openssl x509 -req -sha256 -days 2 -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -extfile extensions -out "$name.pem" >/dev/null 2>&1
openssl x509 -in "$name.pem" -outform DER -out "$name.der"
done
openssl x509 -in ca.pem -outform DER -out ca.der
openssl pkcs8 -topk8 -nocrypt -in server.key -outform DER -out server.key.der
rm ca.key *.csr extensions
chmod 600 *''', user='1000:1000')
    digest = execute(f'sha256sum {private}/client.der','1000:1000').stdout.split()[0]
    assert len(digest)==64 and all(ch in '0123456789abcdef' for ch in digest)
    c.result['tls_admin_client'] = dict(version=host('openssl version').stdout.strip(),protocol='TLS1.2',alpn='http/1.1')
    config=dict(c.config)
    config['native_ingress']=dict(transport='https',authority='localhost:19878',
        operator_socket=operator+'/api.sock',server_certificates=[private+'/server.der'],
        server_key=private+'/server.key.der',server_ca_certificates=[private+'/ca.der'],
        client_ca_certificates=[private+'/ca.der'],clients=[dict(sha256=digest,generator_id=config['generator_id'])])
    config['admin_ingress']=dict(bind='127.0.0.1:19880',authority='localhost:19880',
        server_certificates=[private+'/server.der'],server_key=private+'/server.key.der',
        server_ca_certificates=[private+'/ca.der'],account_directory=account)
    execute(f"cat >{c.config_path} <<'JSON'\n{json.dumps(config)}\nJSON",'1000:1000')
    password=secrets.token_urlsafe(24)
    stdin_exec(f'{c.binary} --admin-account-init {c.config_path} --account-dir {account} --stdin',
        json.dumps(dict(username='fixture-admin',password=password,confirm_password=password)).encode(),phase='tls-admin-account')
    c.config=config
    pid=start(c)
    record_service_mounts(c.result,pid,execute(f'head -c {MOUNTINFO_READ_LIMIT+1} /proc/{pid}/mountinfo','1000:1000').stdout,
                          [operator+'/api.sock',account,private])
    rows=c.result.setdefault('tls_admin_operations',[])
    def command(port,certificate):
        identity='' if certificate is None else f' -cert {manager}/{certificate}.pem -key {manager}/{certificate}.key'
        return f'openssl s_client -quiet -ign_eof -no_ticket -tls1_2 -alpn http/1.1 -verify_return_error -CAfile {manager}/ca.pem -connect 127.0.0.1:{port} -servername localhost'+identity
    def call(name,port,method,path,expected,data=None,session=None,origin=None,csrf=None,certificate=None):
        payload=b'' if data is None else json.dumps(data).encode()
        origin=origin or f'https://localhost:{port}'
        headers=[f'{method} {path} HTTP/1.1',f'Host: localhost:{port}','Connection: close',
                 'Content-Type: application/json',f'Origin: {origin}',f'Content-Length: {len(payload)}']
        if session:
            headers += ['Cookie: '+session[0],'Mover-CSRF-Token: '+(csrf or session[1])]
        raw=('\r\n'.join(headers)+'\r\n\r\n').encode()+payload
        began=time.monotonic()
        try:
            reply=stdin_exec(command(port,certificate),raw,manager=True,phase='tls-admin-'+name,timeout=20)
            code,head,body=parse_http(reply)
            assert code==expected, f'TLS/admin {name}: expected HTTP {expected}, got {code}; private body withheld'
        except Exception:
            rows.append(dict(id=name,passed=False,elapsed_seconds=time.monotonic()-began))
            raise
        rows.append(dict(id=name,passed=True,http_status=code,elapsed_seconds=time.monotonic()-began))
        return head,body
    # Only a real incoming certificate alert counts. Outer transport timeout,
    # EOF, connection refusal or arbitrary OpenSSL errors cannot satisfy this.
    raw=b'GET / HTTP/1.1\r\nHost: localhost:19878\r\nConnection: close\r\n\r\n'
    script=f'''umask 077; set +e
{command(19878,None)} >{manager}/refusal.out 2>{manager}/refusal.err
code=$?
set -e
printf 'exit_code=%s\\n' "$code"
if test -s {manager}/refusal.out; then present=1; else present=0; fi
printf 'application_output_present=%s\\n' "$present"
grep -i 'alert' {manager}/refusal.err | head -c 8192
'''
    proof=stdin_exec(script,raw,manager=True,phase='tls-admin-certificate-refusal',timeout=20)
    evidence=certificate_refusal(proof)
    c.result['tls_admin_certificate_refusal']=evidence
    assert evidence['passed'], 'missing explicit TLS certificate refusal proof (see tls_admin_certificate_refusal alert-only diagnostics)'
    rows.append(dict(id='no-client-certificate',passed=True,evidence='received fatal alert 40/42/116; a certificate-bearing handshake with the same settings succeeds; nonzero exit, no application bytes; timeout is not refusal evidence'))
    call('unlisted-client',19878,'POST','/api/v2/jobs',403,c.body,certificate='unlisted')
    call('producer-admin-denied',19878,'GET','/api/v2/admin/session',403,certificate='client')
    call('producer-status-denied',19878,'GET','/api/v2/jobs/1',403,certificate='client')
    call('anonymous-session',19880,'GET','/api/v2/admin/session',401)
    credentials=dict(username='fixture-admin',password=password)
    call('wrong-origin-login',19880,'POST','/api/v2/admin/login',403,credentials,origin='https://wrong.invalid')
    call('wrong-password',19880,'POST','/api/v2/admin/login',401,dict(username='fixture-admin',password='incorrect fixture password'))
    def login(name):
        head,_=call(name,19880,'POST','/api/v2/admin/login',200,credentials)
        cookie=head[b'set-cookie'].decode()
        assert all(flag in cookie for flag in ('Secure','HttpOnly','SameSite=Strict')), 'insecure fixture session cookie'
        return cookie.split(';',1)[0],head[b'mover-csrf-token'].decode()
    a,b=login('login-a'),login('login-b')
    call('authenticated-session',19880,'GET','/api/v2/admin/session',200,session=a)
    _,page=call('empty-history',19880,'GET','/api/v2/admin/jobs',200,session=a)
    assert page['items']==[], 'refused producer checks created a job'
    _,accepted=call('producer-submit',19878,'POST','/api/v2/jobs',202,c.body,certificate='client')
    assert accepted['source_paths_released'] is True, 'false custody acknowledgement'
    _,replay=call('producer-replay',19878,'POST','/api/v2/jobs',202,c.body,certificate='client')
    assert accepted==replay, 'replay acknowledgement changed'
    call('admin-detail',19880,'GET','/api/v2/jobs/'+accepted['job_id'],200,session=a)
    call('logout-wrong-csrf',19880,'POST','/api/v2/admin/logout',403,session=a,csrf='invalid')
    call('logout-wrong-origin',19880,'POST','/api/v2/admin/logout',403,session=a,origin='https://wrong.invalid')
    call('logout',19880,'POST','/api/v2/admin/logout',204,session=a)
    call('revoked-a',19880,'GET','/api/v2/admin/session',401,session=a)
    call('revoked-b',19880,'GET','/api/v2/admin/session',401,session=b)
    before=login('login-before-restart')
    assert props(c.unit)['MainPID']==pid, 'manager replaced service during HTTPS/auth checks'
    stop(c)
    restarted=start(c)
    assert restarted!=pid, 'manager restart reused old service PID'
    call('restart-session-invalid',19880,'GET','/api/v2/admin/session',401,session=before)
    after=login('login-after-restart')
    call('history-after-restart',19880,'GET','/api/v2/admin/jobs',200,session=after)
    _,replay=call('custody-replay-after-restart',19878,'POST','/api/v2/jobs',202,c.body,certificate='client')
    assert accepted==replay, 'restart lost accepted custody/replay identity'
    status=execute(f'{c.binary} --status {c.config_path}','1000:1000')
    assert json.loads(status.stdout)['phase']=='Running', 'private operator status unavailable'
    rows.append(dict(id='private-status',passed=True))
    assert props(c.unit)['MainPID']==restarted, 'manager replaced service during restart checks'
    stop(c)
    check_operations(rows)
    c.result['tls_admin_coverage']=dict(id='SD-TLS-ADMIN-SUBSET',status='subset-observed',
        scope='enumerated manager-owned TLS1.2/native-audience/admin-auth integration checks; not all ordinary Rust TLS fault tests',
        operation_ids=list(REQUIRED),client_sha256=digest)
