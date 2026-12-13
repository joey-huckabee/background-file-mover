"""Portable harness wiring/redaction tests; no claim of real TLS qualification."""
import json
from pathlib import Path
from types import SimpleNamespace as R
import unittest
from unittest.mock import patch
from systemd_tls_admin import REQUIRED, certificate_refusal, check_operations, exercise
from systemd_acceptance import matrix_status, render


class TlsAdmin(unittest.TestCase):
    def fixture(self, refuse=False):
        c=R(base='/tmp/local/owned',binary='/tmp/qualification-debug',config_path='/tmp/local/owned/config.json',
            config=dict(generator_id='fixture'),body=dict(recording_id='11111111-1111-4111-8111-111111111111'),
            result=dict(case='tls-admin'),unit='fm-notify-0.service')
        events=[]; pid=['41']; count=[0]
        def host(script,**kw):
            events.append(('host',script))
            return R(stdout='OpenSSL fixture\n',returncode=0)
        def execute(script,*args,**kw):
            events.append(('execute',script))
            value=('a'*64+' file\n' if script.startswith('sha256sum') else
                   '2 1 0:2 / /proc rw - proc proc rw\n' if '/mountinfo' in script else
                   json.dumps(dict(phase='Running')))
            return R(stdout=value,returncode=0)
        def private(script,payload,**kw):
            events.append(('private',kw['phase']))
            if kw['phase']=='tls-admin-account':
                self.assertEqual(json.loads(payload)['password'],'PRIVATE_PASSWORD')
                self.assertNotIn('PRIVATE_PASSWORD',script)
                return b''
            self.assertTrue(kw['manager'])
            self.assertEqual(kw['timeout'],20)
            if kw['phase']=='tls-admin-certificate-refusal':
                self.assertIn("grep -i 'alert'",script)
                self.assertIn('application_output_present=',script)
                return (b'exit_code=1\napplication_output_present=0\nunexpected EOF\n' if refuse else
                        b'exit_code=1\napplication_output_present=0\nerror:0A00045C:SSL routines:ssl3_read_bytes:tlsv13 alert certificate required:ssl/record/rec_layer_s3.c:SSL alert number 116\n')
            name=kw['phase'].removeprefix('tls-admin-')
            code=(403 if name in ('unlisted-client','producer-admin-denied','producer-status-denied','wrong-origin-login','logout-wrong-csrf','logout-wrong-origin') else
                  401 if name in ('anonymous-session','wrong-password','revoked-a','revoked-b','restart-session-invalid') else
                  202 if name in ('producer-submit','producer-replay','custody-replay-after-restart') else
                  204 if name=='logout' else 200)
            head=''
            if name.startswith('login-'):
                count[0]+=1
                head=f'Set-Cookie: session=PRIVATE_COOKIE_{count[0]}; Secure; HttpOnly; SameSite=Strict\r\nMover-CSRF-Token: PRIVATE_CSRF\r\n'
            body=(b'' if code==204 else json.dumps(dict(job_id='1',source_paths_released=True) if code==202 else dict(items=[])).encode())
            return f'HTTP/1.1 {code} Fixture\r\n{head}Content-Length: {len(body)}\r\n\r\n'.encode()+body
        def start(case):
            events.append(('start',pid[0]));return pid[0]
        def stop(case):
            events.append(('stop',pid[0]));pid[0]='42'
        return c,events,lambda:exercise(c,host,execute,private,start=start,stop=stop,props=lambda u:dict(MainPID=pid[0]))

    def test_actual_suite_wiring_all_checks_manager_restart_and_redaction(self):
        c,events,run=self.fixture()
        with patch('systemd_tls_admin.secrets.token_urlsafe',return_value='PRIVATE_PASSWORD'):run()
        check_operations(c.result['tls_admin_operations'])
        self.assertEqual(c.result['tls_admin_coverage']['id'],'SD-TLS-ADMIN-SUBSET')
        self.assertEqual(c.result['tls_admin_coverage']['status'],'subset-observed')
        self.assertEqual([e for e in events if e[0]=='start'],[('start','41'),('start','42')])
        self.assertEqual([e for e in events if e[0]=='stop'],[('stop','41'),('stop','42')])
        record=json.dumps(c.result)
        for secret in ('PRIVATE_PASSWORD','PRIVATE_COOKIE','PRIVATE_CSRF'):
            self.assertNotIn(secret,record)
        # Account initialization occurs before the first manager start.
        self.assertLess(events.index(('private','tls-admin-account')),events.index(('start','41')))

    def test_missing_alert_is_never_a_certificate_refusal_pass(self):
        c,events,run=self.fixture(refuse=True)
        with patch('systemd_tls_admin.secrets.token_urlsafe',return_value='PRIVATE_PASSWORD'):
            with self.assertRaisesRegex(AssertionError,'certificate refusal proof'):run()
        self.assertNotIn('tls_admin_coverage',c.result)
        self.assertEqual(c.result['tls_admin_certificate_refusal']['alert_lines'],[])
        self.assertFalse(c.result['tls_admin_certificate_refusal']['passed'])

    def test_received_alerts_accept_old_numeric_and_modern_named_forms(self):
        for line in [
            '140000000:error:1409445C:SSL routines:ssl3_read_bytes:reason(1116):s3_pkt.c:1498:SSL alert number 116',
            '140000000:error:14094410:SSL routines:SSL3_READ_BYTES:reason(1040):s3_pkt.c:1498:SSL alert number 40',
            '140000000:error:14094412:SSL routines:ssl3_read_bytes:reason(1042):s3_pkt.c:1498:SSL alert number 42',
            'error:0A00045C:SSL routines:ssl3_read_bytes:tlsv13 alert certificate required:ssl/record/rec_layer_s3.c:SSL alert number 116',
            'error:14077410:SSL routines:SSL23_GET_SERVER_HELLO:sslv3 alert handshake failure:s23_clnt.c:802:',
            'error:0A000412:SSL routines:ssl3_read_bytes:sslv3 alert bad certificate:ssl/record/rec_layer_s3.c:',
        ]:
            with self.subTest(line=line):
                proof=('exit_code=1\napplication_output_present=0\n'+line+'\n').encode()
                evidence=certificate_refusal(proof)
                self.assertTrue(evidence['passed'])
                self.assertEqual(evidence['alert_lines'],[line])

    def test_non_refusals_and_sent_alerts_never_pass(self):
        for line in ['unexpected EOF', 'Connection refused', 'timeout',
                     'SSL3 alert write:fatal:handshake failure',
                     'error:SSL routines:ssl3_write_bytes:SSL alert number 116',
                     'error:SSL routines:ssl3_read_bytes:SSL alert number 117']:
            with self.subTest(line=line):
                proof=('exit_code=1\napplication_output_present=0\n'+line+'\n').encode()
                self.assertFalse(certificate_refusal(proof)['passed'])
        alert='error:SSL routines:ssl3_read_bytes:SSL alert number 116\n'
        for header in ['exit_code=0\napplication_output_present=0\n',
                       'exit_code=1\napplication_output_present=1\n', '']:
            self.assertFalse(certificate_refusal((header+alert).encode())['passed'])

    def test_failure_diagnostic_is_alert_only_sanitized_and_bounded(self):
        proof=b'exit_code=1\napplication_output_present=0\nPRIVATE_COOKIE\nalert write:bad certificate\x1b\n'
        evidence=certificate_refusal(proof)
        self.assertFalse(evidence['passed'])
        self.assertEqual(evidence['alert_lines'],['alert write:bad certificate'])
        self.assertNotIn('PRIVATE_COOKIE',json.dumps(evidence))
        many=('alert '+('x'*2000)+'\n')*20
        evidence=certificate_refusal(many.encode())
        self.assertEqual(len(evidence['alert_lines']),8)
        self.assertTrue(all(len(line)<=1024 for line in evidence['alert_lines']))

    def test_subset_accounting_needs_every_artifact_and_operation(self):
        rows=[dict(id=key,passed=True) for key in REQUIRED]
        cases=[dict(case='tls-admin',profile='debug',production=b,passed=True,tls_admin_operations=rows) for b in (False,True)]
        report=dict(acceptance_suite='tls-admin',manager_profile='228',profiles=['debug'],cases=cases)
        self.assertTrue(matrix_status(report).startswith('PARTIAL: SD-TLS-ADMIN-SUBSET'))
        self.assertFalse(report['acceptance_evidence'])
        self.assertEqual(report['coverage_observations'][0]['id'],'SD-TLS-ADMIN-SUBSET')
        self.assertEqual(report['coverage_observations'][0]['status'],'subset-observed')
        self.assertEqual(report['unapproved_coverage_gaps'][0]['id'],'SD-GAP-TLS-ADMIN-SUITES')
        self.assertIn('SD-GAP-TLS-ADMIN-SUITES',matrix_status(report))
        for broken in (rows[:-1],rows+rows[-1:], [dict(row,passed=False) for row in rows]):
            with self.assertRaises(AssertionError):check_operations(broken)
        with self.assertRaises(AssertionError):matrix_status(dict(report,cases=cases[:1]))
        with self.assertRaises(AssertionError):matrix_status(dict(report,not_run=[dict(case='tls-admin')]))
        with self.assertRaises(AssertionError):matrix_status(dict(report,cases=[dict(case,passed=False) for case in cases]))

    def test_shared_tls_admin_install_selects_and_verifies_stop_policy(self):
        import ast
        import re
        import tempfile
        import systemd_acceptance
        from systemd_stop_timeout import CONTENT, NAME
        tree=ast.parse(Path(systemd_acceptance.__file__).read_text(encoding='utf-8'))
        outer=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=='exercise')
        node=next(n for n in outer.body if isinstance(n,ast.FunctionDef) and n.name=='install')
        module=ast.fix_missing_locations(ast.Module(body=[node],type_ignores=[]))
        # Execute the production nested installer with mocked manager I/O, not
        # a second rendering implementation. The stop-policy module is real.
        for version,policy in ((228,'terminate'),(262,'terminate'),(262,'abort')):
            with self.subTest(version=version,policy=policy), tempfile.TemporaryDirectory() as folder:
                calls=[]; units={}; records={}
                c=R(unit='fm-notify-0.service',binary='/tmp/qualification-debug',
                    config_path='/tmp/config.json',result=dict(case='tls-admin'))
                def host(command,**kwargs):
                    calls.append(command)
                    if command.startswith('cat >/etc/systemd/system/'):
                        name=command.split('/etc/systemd/system/',1)[1].split(' ',1)[0]
                        units[name]=command.split("<<'UNIT'\n",1)[1].removesuffix('UNIT')
                    if command.startswith('cat /etc/systemd/system/'):
                        return R(stdout=units[command.rsplit('/',1)[1]])
                    return R(stdout='',stderr='',returncode=0)
                def ctl(command):
                    calls.append('systemctl '+command)
                    if command=='show --property=Version':return R(stdout=f'Version={version}\n')
                    if command.startswith('cat '):
                        unit=command.split()[1]
                        extra=CONTENT.decode() if records.get(unit,{}).get('installed') else ''
                        return R(stdout=units[unit]+extra)
                    if '--property=TimeoutStopFailureMode' in command:
                        return R(stdout=f'TimeoutStopFailureMode={policy}\n')
                    if '--property=MountAPIVFS,BindLogSockets' in command:
                        return R(stdout='MountAPIVFS=no\nBindLogSockets=no\n')
                    return R(stdout='')
                report=dict(manager_profile='228' if version==228 else 'modern')
                env=dict(host=host,ctl=ctl,report=report,render=render,re=re,output=Path(folder),
                         legacy=version==228,expected_settings={},stop_policies=records,
                         props=lambda unit:dict(TimeoutStartUSec='0',WatchdogUSec='infinity'),
                         effective=lambda *a,**k:None)
                exec(compile(module,systemd_acceptance.__file__,'exec'),env)
                with patch('systemd_stop_timeout.precedence_cases',return_value={'mock':True}):
                    if policy=='abort':
                        with self.assertRaisesRegex(RuntimeError,'not terminate'):env['install'](c)
                        self.assertTrue(records[c.unit]['removed_after_refusal'])
                        self.assertTrue(any('rm -- ' in command and NAME in command for command in calls))
                        continue
                    env['install'](c)
                record=c.result['stop_timeout_policy']
                self.assertEqual(record['selected'],version>=246)
                if version==228:
                    self.assertTrue(record['verified_absent'])
                    self.assertNotIn('TimeoutStopFailureMode=',c.result['effective_unit_definition'])
                    self.assertFalse(any('mkdir -p' in command for command in calls))
                else:
                    self.assertEqual(record['effective'],'terminate')
                    self.assertIn('TimeoutStopFailureMode=terminate',c.result['effective_unit_definition'])
                    self.assertIn('MountAPIVFS=no',units[c.unit])
                    self.assertIn('stop_timeout_precedence',report)

    def test_driver_hash_inventory_contains_tls_and_stop_timeout_inputs(self):
        import ast
        driver=Path(__file__).with_name('check-systemd-boundaries.py')
        tree=ast.parse(driver.read_text(encoding='utf-8'))
        inventories=[ast.literal_eval(n.value) for n in ast.walk(tree)
                     if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=='names'
                                                      for t in n.targets)
                     and isinstance(n.value,ast.List)]
        required={'systemd_tls_admin.py','systemd_stop_timeout.py','bundle/stage-unit.sh',
                  'bundle/verify-unit.sh','bundle/file-mover.service.d/99-file-mover-stop-timeout.conf'}
        self.assertTrue(any(required.issubset(set(names)) for names in inventories))

    def test_common_unit_not_changed_by_prepared_chroot_rendering(self):
        text=render('/tmp/qualification-debug','/tmp/config','/run/env',pre_mounted_root=True)
        self.assertIn('Type=notify',text)
        self.assertIn('NotifyAccess=main',text)
        self.assertIn('MountAPIVFS=no',text)
        self.assertIn('RestartPreventExitStatus=0',text)

if __name__=='__main__':unittest.main()
