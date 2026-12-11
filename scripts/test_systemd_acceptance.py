"""Portable tests only: rendering/evidence parsing and offline synthetic SQL."""
from contextlib import closing
import hashlib
from types import SimpleNamespace
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

from systemd_acceptance import duration, effective, receipts, render, lifecycle_receipts, receipt_events, startup_timings, require_coverage_complete, PENDING_COVERAGE, capture_lifecycle, watchdog_outcome
from systemd_core import APPROVAL, DECISION, PATTERN, PATTERN_SHA256, host_pids, metadata, policy, proc_pattern, vm_read_command, terminal_outcomes
from systemd_history import checkpoint_gap_bound, identity_digest, parse_http, populate

ROOT = Path(__file__).resolve().parents[1]


def complete_arm(context):
    """Synthetic complete snapshot for portable evidence regressions only."""
    result = dict(context)
    members = {pid: dict(comm='qualification-d', comm_source='/proc/'+pid+'/comm') for pid in context['processes']}
    main = next(iter(members))
    result.update(cgroup_at_arm=dict(unit='fm-notify-0.service', control_group='/system.slice/fm-notify-0.service',
        main_pid=main, procs_files=['/sys/fs/cgroup/systemd/system.slice/fm-notify-0.service/cgroup.procs'], members=members),
        pattern_before_hex=PATTERN.encode().hex(), kernel_before_hashes=[],
        systemd_main_exit=dict(ExecMainCode=2, ExecMainStatus=6, main_pid=main, basis='synthetic killed-main fixture'))
    return result


class Acceptance(unittest.TestCase):
    def test_partial_matrix_never_constructs_or_arms_an_abort_case(self):
        from systemd_acceptance import exercise, ABORT_KINDS, ABORT_EXCLUSION_REASON, KINDS, FAULTS
        report = dict(cases=[], manager_profile='228', exclude_watchdog_abort=True,
                      driver_sha256={'bundle/file-mover.service.in': 'synthetic'})
        constructed = []
        def unavailable_case(profile, point, **kwargs):
            constructed.append((profile, point, kwargs))
            raise RuntimeError('synthetic ordinary case failure, before external effects')
        def host(*args, **kwargs):
            return SimpleNamespace(returncode=0, stdout='', stderr='')
        def forbidden(*args, **kwargs):
            self.fail('partial matrix attempted an external effect/abort')
        with tempfile.TemporaryDirectory() as folder:
            exercise(unavailable_case, host, forbidden, forbidden, forbidden, Path(folder),
                     'fixture', report, core_prepare=forbidden, core_check=forbidden)
        self.assertEqual(len(constructed), 34)
        self.assertEqual(len(report['cases']), 34)
        self.assertTrue(all(not c.get('passed', False) for c in report['cases']))
        skipped = [r for r in report['not_run'] if r.get('status') == 'not_run']
        self.assertEqual(len(skipped), 24)
        self.assertEqual({r['case'] for r in skipped}, set(ABORT_KINDS))
        self.assertNotIn('incomplete-stop', ABORT_KINDS) # verified terminate/legacy policy before timeout
        self.assertTrue(all(r['reason'] == ABORT_EXCLUSION_REASON for r in skipped))
        self.assertEqual({(r['case'], r['profile'], r['production']) for r in skipped},
                         {(k,p,b) for k in set(ABORT_KINDS) for p in ('debug','release') for b in (False,True)})
        self.assertEqual(2*len(set(KINDS)-ABORT_KINDS)+2*len(set(KINDS)-set(FAULTS)),34)
        from systemd_acceptance import matrix_status
        with self.assertRaises(AssertionError):
            matrix_status(report) # ordinary failures never become a successful partial matrix
        for row in report['cases']:
            row['passed'] = True
        self.assertEqual(matrix_status(report), 'PARTIAL: watchdog abort and SD-GAP-TLS-ADMIN-SUITES unqualified')
        self.assertFalse(report['acceptance_evidence'])
        report['cases'].append(dict(case='critical-writer', profile='debug', production=False, passed=True))
        with self.assertRaises(AssertionError):
            matrix_status(report) # abort case cannot sneak into a successful partial report

    def test_concurrent_load_clients_use_disjoint_remote_request_files(self):
        from concurrent.futures import ThreadPoolExecutor
        import threading
        from nfs_runtime import run_runtime
        from systemd_acceptance import request_client
        import shlex
        requests, copies, remote = [], [], {}
        barrier = threading.Barrier(2)
        def run(args):
            if args[0] == 'cp':
                remote[args[2].split(':', 1)[1]] = Path(args[1]).read_bytes()
                copies.append(args[2])
                barrier.wait(timeout=5)
        def execute(script, *args, **kwargs):
            if script.startswith('mkdir '):
                return SimpleNamespace(returncode=0, stdout='')
            shell = shlex.split(script)[-1]
            name = shell.split('cat ',1)[1].split(' >&3',1)[0]
            body = json.loads(remote[name].split(b'\r\n\r\n',1)[1])
            response = dict(job_id='1', recording_id=body['recording_id'], accepted=True, source_paths_released=True)
            return SimpleNamespace(returncode=0, stdout='HTTP/1.1 202 Accepted\n\n'+json.dumps(response))
        with tempfile.TemporaryDirectory() as folder:
            def capture(Case):
                c = Case.__new__(Case)
                c.base, c.label, c.counter = '/tmp/owned', 'fixture', 0
                requests.extend(request_client(c, i, execute) for i in range(2))
            run_runtime(run, execute, None, None, None, Path(folder), 'container', {}, [], case_runner=capture)
            with ThreadPoolExecutor(max_workers=2) as pool:
                futures = [pool.submit(c.request, 'POST', '/api/v2/jobs', {'recording_id': str(i)})
                           for i,c in enumerate(requests)]
                replies = [f.result() for f in futures]
            self.assertEqual([body['recording_id'] for code,body in replies], ['0','1'])
            self.assertEqual(len(set(copies)),2)
            self.assertNotEqual(requests[0].base, requests[1].base)

    def test_error_stop_pid_scope_rejects_old_or_duplicate_stopping(self):
        ready = '[1.0] manager: Got notification message from PID 41 (READY=1, STATUS=Ready)'
        stop = '[2.0] manager: Got notification message from PID 41 (STOPPING=1, STATUS=Stopping after service failure)'
        lifecycle_receipts(ready, '41', stopping=False)
        lifecycle_receipts(ready+'\n'+stop, '41', failed=True)
        for text in (ready+'\n'+stop, ready+'\n'+stop+'\n'+stop):
            with self.assertRaises(AssertionError):
                lifecycle_receipts(text, '41', stopping=False)
        with self.assertRaises(AssertionError):
            lifecycle_receipts(ready+'\n'+stop.replace('PID 41','PID 42'), '41', failed=True)
        with self.assertRaises(AssertionError):
            lifecycle_receipts(ready+'\n'+stop+'\n'+stop, '41', failed=True)

    def test_v228_receipts_do_not_require_structured_unit_fields(self):
        from systemd_acceptance import filter_unit_journal
        ready = '[1.0] host systemd[1]: fm-notify-1.service: Got notification message from PID 772 (READY=1, STATUS=Ready)'
        stop = '[2.0] host systemd[1]: fm-notify-1.service: Got notification message from PID 772 (STOPPING=1, STATUS=Stopping after service failure)'
        other = stop.replace('fm-notify-1.service', 'fm-notify-10.service').replace('PID 772','PID 901')
        text = filter_unit_journal(ready+'\n'+other+'\n'+stop, 'fm-notify-1.service')
        self.assertEqual(len(lifecycle_receipts(text, '772', failed=True)),2)
        self.assertNotIn('PID 901', text)

    def test_profile_selection_changes_expected_matrix_without_crediting_other_profile(self):
        from systemd_acceptance import matrix_status, KINDS, ABORT_KINDS, FAULTS, ABORT_EXCLUSION_REASON
        for profile in ('debug','release'):
            r = dict(profiles=[profile], exclude_watchdog_abort=True,
                cases=[dict(case=k,profile=profile,production=b,passed=True)
                       for b in (False,True) for k in KINDS if k not in ABORT_KINDS and not (b and k in FAULTS)],
                not_run=[dict(case=k,profile=profile,production=b,status='not_run',reason=ABORT_EXCLUSION_REASON)
                         for b in (False,True) for k in ABORT_KINDS])
            self.assertEqual(len(r['cases']),17)
            self.assertEqual(matrix_status(r),'PARTIAL: watchdog abort and unselected artifact profile unqualified')
            r['profiles']=['debug','release']
            with self.assertRaises(AssertionError): matrix_status(r)

    def test_history_is_required_on_both_managers_and_all_profiles(self):
        import copy
        from systemd_acceptance import matrix_status, KINDS, FAULTS
        for manager in ('228','modern'):
            r=dict(manager_profile=manager, profiles=['debug','release'],
                   cases=[dict(case=k,profile=p,production=b,passed=True) for p in ('debug','release')
                          for b in (False,True) for k in KINDS if not (b and k in FAULTS)], not_run=[])
            self.assertEqual(matrix_status(r),'PASSED') # synthetic complete matrix only
            for p in ('debug','release'):
                for production in (False,True):
                    key=('large-history',p,production)
                    for mutate in ('missing','failed','obsolete-deferral','duplicate'):
                        bad=copy.deepcopy(r)
                        index=next(i for i,c in enumerate(bad['cases']) if (c['case'],c['profile'],c['production'])==key)
                        if mutate=='missing':bad['cases'].pop(index)
                        if mutate=='failed':bad['cases'][index]['passed']=False
                        if mutate=='obsolete-deferral':bad['not_run'].append(dict(case=key[0],profile=p,production=production,status='not_run',reason='old history deferral'))
                        if mutate=='duplicate':bad['cases'].append(dict(bad['cases'][index]))
                        with self.subTest(manager=manager,key=key,mutate=mutate),self.assertRaises(AssertionError):matrix_status(bad)

    def test_partial_headline_names_every_unapproved_coverage_gap(self):
        from systemd_acceptance import matrix_status, KINDS, FAULTS, ABORT_KINDS, ABORT_EXCLUSION_REASON
        for exclude_abort in (False,True):
            excluded=set(ABORT_KINDS) if exclude_abort else set()
            r=dict(profiles=['debug','release'],exclude_watchdog_abort=exclude_abort,
                   unapproved_coverage_gaps=[{'id':'SD-GAP-TLS-ADMIN-SUITES'},{'id':'SD-GAP-SECOND'}],
                   cases=[dict(case=k,profile=p,production=b,passed=True) for p in ('debug','release')
                          for b in (False,True) for k in KINDS if k not in excluded and not (b and k in FAULTS)],
                   not_run=[dict(case=k,profile=p,production=b,status='not_run',reason=ABORT_EXCLUSION_REASON)
                            for k in excluded for p in ('debug','release') for b in (False,True)])
            status=matrix_status(r)
            self.assertTrue(status.startswith('PARTIAL: '))
            self.assertIn('SD-GAP-TLS-ADMIN-SUITES',status)
            self.assertIn('SD-GAP-SECOND',status)
            self.assertNotIn('large-history',status)
            self.assertFalse(r['acceptance_evidence'])

    def test_history_account_is_provisioned_before_large_dataset(self):
        from unittest.mock import patch
        from systemd_history import exercise
        account = []
        def execute(script, *args, **kwargs):
            if script=='head -c 4194305 /proc/41/mountinfo':
                return SimpleNamespace(stdout='1 0 0:1 / / rw - overlay overlay rw\n',returncode=0)
            return SimpleNamespace(stdout=json.dumps({'phase':'NoActiveOwner'}),returncode=0)
        def private(script, payload, **kwargs):
            self.assertIn('--admin-account-init',script)
            self.assertEqual(kwargs['phase'],'history-account-init-empty-state')
            self.assertEqual(kwargs['timeout'],60)
            account.append(True)
        def copy(args, **kwargs):
            self.assertEqual(kwargs['timeout'],300)
            Path(args[-1]).write_bytes(b'empty synthetic fixture')
        def populate(*args):
            self.assertEqual(account,[True])
            self.assertEqual(c.result['history_endpoint_mounts'][0]['pid'],'41')
            raise RuntimeError('intentional stop before constructing large SQL fixture')
        with tempfile.TemporaryDirectory(prefix='systemd-') as folder:
            c = SimpleNamespace(base='/tmp/owned',binary='/tmp/debug',config_path='/tmp/owned/config.json',
                                config={},label='owned',result={})
            with patch('systemd_history.populate',side_effect=populate):
                with self.assertRaisesRegex(RuntimeError,'intentional stop'):
                    exercise(c,lambda *a,**k: None,execute,Path(folder),'container',
                        install=None,ctl=None,props=None,start=lambda c: '41',stop=lambda c: {},journal=None,receipts=None,
                        copy=copy,stdin_exec=private,cursor=None,check_lifecycle=None)

    def test_run_checkpoint_is_atomic_recovery_evidence_not_a_final_report(self):
        import importlib.util
        spec=importlib.util.spec_from_file_location('checkpoint_driver',ROOT/'scripts/check-systemd-boundaries.py')
        module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as folder:
            output=Path(folder)
            original={'status':'FAILED','container':'a'*64,'recovery_checkpoint_version':1}
            module.checkpoint_run(output,original)
            self.assertEqual(json.loads((output/'run-progress.json').read_text()),original)
            original['active_case']={'case':'load'}
            module.checkpoint_run(output,original)
            self.assertEqual(json.loads((output/'run-progress.json').read_text()),original)
            self.assertFalse((output/'report.json').exists())
            self.assertFalse(list(output.glob('*.tmp')))

    def test_interrupted_checkpoint_cleanup_refuses_a_later_core_signal(self):
        from systemd_cleanup import require_no_core_termination
        clean='[1.0] systemd[1]: fm-notify-1.service: Main process exited, code=exited, status=0/SUCCESS'
        require_no_core_termination(clean)
        for bad in ('', 'unverifiable output', clean+'\n[2.0] systemd[1]: Main process exited, code=killed, status=6/ABRT',
                    clean+'\n[2.0] systemd[1]: Killing process 41 with signal SIGABRT.',
                    clean+'\n[2.0] systemd[1]: Child 41 died (code=dumped, status=11/SEGV)'):
            with self.assertRaises(AssertionError): require_no_core_termination(bad)

    def test_readonly_wal_residue_is_settled_by_real_writer_close_pattern(self):
        from systemd_history import settle_account_inspection
        with tempfile.TemporaryDirectory(prefix='systemd-test-') as folder:
            path=Path(folder)/'state.sqlite'
            with closing(sqlite3.connect(path)) as db:
                db.execute('PRAGMA journal_mode=WAL').fetchone()
                db.execute('CREATE TABLE sample(x)')
                db.commit()
            with closing(sqlite3.connect(path.as_uri()+'?mode=ro',uri=True)) as db:
                db.execute('SELECT * FROM sample').fetchall()
            self.assertTrue(Path(str(path)+'-wal').exists())
            writer=[]; calls=[]
            def start(c):
                calls.append('start')
                writer.append(sqlite3.connect(path))
                writer[0].execute('SELECT * FROM sample').fetchall()
                return '41'
            def stop(c):
                calls.append('stop')
                writer.pop().close()
                return {'ExecMainStatus':'0'}
            def closed():
                calls.append('closed')
                self.assertFalse(Path(str(path)+'-wal').exists())
                self.assertFalse(Path(str(path)+'-shm').exists())
            c=SimpleNamespace(result={})
            settle_account_inspection(c,start,stop,closed)
            self.assertEqual(calls,['start','stop','closed'])
            self.assertEqual(c.result['empty_state_writer_close']['pid'],'41')

    def test_generated_fixture_checkpoint_refuses_live_read_snapshot_without_deleting_it(self):
        from systemd_history import checkpoint_fixture
        with tempfile.TemporaryDirectory(prefix='systemd-test-') as folder:
            path=Path(folder)/'state.sqlite'
            with closing(sqlite3.connect(path)) as writer:
                writer.execute('PRAGMA journal_mode=WAL').fetchone()
                writer.execute('CREATE TABLE sample(x)'); writer.commit()
                with closing(sqlite3.connect(path)) as reader:
                    reader.execute('BEGIN'); reader.execute('SELECT * FROM sample').fetchall()
                    writer.execute('INSERT INTO sample VALUES(1)'); writer.commit()
                    with self.assertRaisesRegex(AssertionError,'checkpoint busy'):
                        checkpoint_fixture(path)
                    self.assertTrue(Path(str(path)+'-wal').exists())
            checkpoint_fixture(path)
            self.assertFalse(Path(str(path)+'-wal').exists())

    def test_both_managers_collected_properties_require_pid_scoped_exit_journal(self):
        from systemd_acceptance import clean_exit_evidence, pre_ready_clean_result, stopped_invocation_unchanged
        unit='fm-notify-0.service'
        text=(f'[1] host systemd[1]: {unit}: Forked /tmp/app as 41\n'
              f'[2] host systemd[1]: {unit}: Main process exited, code=exited, status=0/SUCCESS\n'
              f'[3] host systemd[1]: {unit}: Changed stop-sigterm -> dead\n')
        proof=clean_exit_evidence(text,unit,'41')
        collected=dict(MainPID='0',ExecMainCode='0',ExecMainStatus='0',Result='success',
                       ExecMainStartTimestampMonotonic='0',ExecMainExitTimestampMonotonic='0')
        pre_ready_clean_result(collected,modern=False,operator=True,proof=proof)
        pre_ready_clean_result(collected,modern=True,operator=False,proof=proof)
        stopped_invocation_unchanged(collected,dict(collected),proof=proof)
        with self.assertRaises(AssertionError):
            pre_ready_clean_result(collected,modern=False,operator=True,proof=None)
        with self.assertRaises(AssertionError):
            stopped_invocation_unchanged(collected,dict(collected),proof=None)
        with self.assertRaises(AssertionError):
            pre_ready_clean_result(collected,modern=True,operator=True,proof=proof)
        for bad in (text.replace('as 41','as 42'),text.replace('status=0','status=1'),
                    text.replace('code=exited','code=killed'),text.split('\n',1)[1],
                    text.replace(unit,'fm-notify-1.service')):
            with self.subTest(bad=bad), self.assertRaises(AssertionError):
                clean_exit_evidence(bad,unit,'41')

    def test_restart_journal_detects_invisible_short_lived_invocation(self):
        from systemd_acceptance import invocation_forks
        first='[1] host systemd[1]: fm-notify-0.service: Forked /tmp/app as 41\n'
        second='[8] host systemd[1]: fm-notify-0.service: Forked /tmp/app as 42\n'
        self.assertEqual(invocation_forks(first),invocation_forks(first+'[2] collected\n'))
        self.assertNotEqual(invocation_forks(first),invocation_forks(first+second))

    def test_history_native_health_uses_private_control_not_forbidden_producer_route(self):
        from systemd_acceptance import startup_health
        calls=[]
        c=SimpleNamespace(config={'native_ingress':{'transport':'http'}},binary='/tmp/app',config_path='/tmp/config')
        def forbidden(*args): self.fail('native producer /healthz must not be used')
        c.request=forbidden
        def execute(command,user,check):
            calls.append((command,user,check))
            return SimpleNamespace(returncode=0,stdout='{"phase":"Running"}')
        self.assertTrue(startup_health(c,execute))
        self.assertEqual(calls,[('/tmp/app --status /tmp/config','1000:1000',False)])
        self.assertFalse(startup_health(c,lambda *a,**kw: SimpleNamespace(returncode=0,stdout='{"phase":"Starting"}')))
        c.config={}
        c.request=lambda method,path: (200,{}) if (method,path)==('GET','/healthz') else (403,{})
        self.assertTrue(startup_health(c,execute))

    def test_clean_exit0_protocol_result_must_not_restart_on_either_manager(self):
        from systemd_acceptance import stopped_invocation_unchanged
        for restarts in (None,'0'):
            before=dict(MainPID='0',ExecMainCode='1',ExecMainStatus='0',Result='protocol',
                        ExecMainStartTimestampMonotonic='100')
            if restarts is not None: before['NRestarts']=restarts
            proof=dict(pid='41',code='exited',status=0,result='protocol')
            stopped_invocation_unchanged(before,dict(before),proof=proof)
            for patch in ({'MainPID':'42'},{'ExecMainStartTimestampMonotonic':'200'},
                          {'Result':'success'},{'ExecMainStatus':'1'},{'ExecMainCode':'2'},
                          {'NRestarts':'1'}):
                with self.assertRaises(AssertionError): stopped_invocation_unchanged(before,before|patch,proof=proof)

    def test_pre_ready_private_stop_records_protocol_without_treating_exit1_as_clean(self):
        from systemd_acceptance import clean_exit_evidence, pre_ready_clean_result, stopped_invocation_unchanged
        unit='fm-notify-0.service'
        text=(f'[1] host systemd[1]: {unit}: Forked /tmp/app as 41 (via CLONE_INTO_CGROUP)\n'
              f'[2] host systemd[1]: {unit}: Main process exited, code=exited, status=0/SUCCESS\n'
              f"[3] host systemd[1]: {unit}: Failed with result 'protocol'.\n"
              f'[4] host systemd[1]: {unit}: Changed failed -> dead\n')
        proof=clean_exit_evidence(text,unit,'41')
        retained=dict(MainPID='0',ExecMainCode='1',ExecMainStatus='0',Result='protocol',
                      ExecMainStartTimestampMonotonic='100',NRestarts='1')
        collected=dict(MainPID='0',ExecMainCode='0',ExecMainStatus='0',Result='success',
                       ExecMainStartTimestampMonotonic='0',NRestarts='0')
        for raw in (retained,collected):
            outcome=pre_ready_clean_result(raw,modern=True,operator=True,proof=proof)
            self.assertEqual(outcome['result'],'protocol')
            self.assertEqual(outcome['source'],'PID-scoped manager journal')
        stopped_invocation_unchanged(retained,collected,proof=proof)
        for patch in ({'result':'success'},{'status':1},{'code':'killed'}):
            with self.assertRaises(AssertionError):
                pre_ready_clean_result(collected,modern=True,operator=True,proof=proof|patch)
        # Previous/next invocation results cannot satisfy this PID's protocol proof.
        for bad in (text.replace("Failed with result 'protocol'.",'unrelated'),
                    text.replace("[3] host",f'[2.5] host systemd[1]: {unit}: Forked /tmp/app as 42\n[3] host')):
            with self.assertRaises(AssertionError):
                wrong=clean_exit_evidence(bad,unit,'41')
                pre_ready_clean_result(collected,modern=True,operator=True,proof=wrong)

    def test_pre_ready_exit1_restart_proof_requires_distinct_pid_scoped_exits(self):
        from systemd_acceptance import startup_error_restarts
        unit='fm-notify-0.service'
        for modern in (False,True):
            def one(pid,t):
                message=': STOPPING=1, STATUS=Stopping after service failure' if modern else ' (STOPPING=1, STATUS=Stopping after service failure)'
                return (f'[{t}] host systemd[1]: {unit}: Forked /tmp/app as {pid}'+(' (via CLONE_INTO_CGROUP)' if modern else '')+'\n'
                        f'[{t+.1}] host systemd[1]: {unit}: Got notification message from PID {pid}{message}\n'
                        f'[{t+.2}] host systemd[1]: {unit}: Main process exited, code=exited, status=1/FAILURE\n')
            first,second=one(41,1),one(42,7)
            proof=startup_error_restarts(first+second,unit)
            self.assertEqual(proof['pids'],['41','42'])
            self.assertAlmostEqual(proof['restart_intervals'][0]['seconds'],5.8)
            # Notifications are six seconds apart but slow first shutdown leaves
            # only four seconds from actual exit to the next fork: must refuse.
            slow_exit=first.replace('[1.2]', '[3.0]')
            for wrong in (first,first+one(42,3),slow_exit+second,
                          first+second.replace('[7]', '[no-time]'),first+second.replace('status=1/FAILURE','status=0/SUCCESS'),
                          first+second.replace('as 42','as 43'),
                          first+second+f'[8] host systemd[1]: {unit}: Got notification message from PID 42 (STOPPING=1, STATUS=Stopping after service failure)\n'):
                with self.assertRaises(AssertionError): startup_error_restarts(wrong,unit)

    def test_common_candidate_preserves_budgets_and_hardening(self):
        unit = render('/tmp/debug', '/tmp/local/c/config.json', '/run/fixture.env')
        self.assertIn('[Service]\nType=notify', unit)
        for line in ('WatchdogSec=120', 'NotifyAccess=main', 'RestartSec=5', 'Restart=on-failure', 'RestartPreventExitStatus=0',
                     'StartLimitInterval=300', 'StartLimitBurst=3', 'StartLimitAction=none',
                     'TimeoutStartSec=0', 'LimitCORE=0', 'KillMode=control-group',
                     'SendSIGKILL=no', 'NoNewPrivileges=yes', 'CapabilityBoundingSet=', 'UMask=0077'):
            self.assertIn('\n'+line+'\n', unit)
        self.assertNotIn('StartLimitIntervalSec=', unit)
        self.assertNotIn('ExecStop=', unit)
        self.assertEqual(unit.count('\nRestartPreventExitStatus=0\n'),1)
        self.assertNotIn('\nSuccessExitStatus=',unit)
        comparison = render('/tmp/debug', '/tmp/config', '/run/f.env', canonical=True)
        self.assertIn('[Unit]\nStartLimitIntervalSec=300\nStartLimitBurst=3', comparison)
        self.assertNotIn('StartLimitInterval=', comparison)
        short = render('/tmp/debug', '/tmp/config', '/run/f.env', watchdog=8, stop=8)
        self.assertIn('WatchdogSec=8', short)
        self.assertIn('TimeoutStopSec=8', short)

    def test_effective_properties_require_aliases_to_really_work(self):
        values = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3', CapabilityBoundingSet='',
                      StartLimitAction='none', LimitCORE='0', KillMode='control-group', SendSIGKILL='no',
                      WatchdogUSec='2min', RestartUSec='5s', TimeoutStopUSec='1min 15s', TimeoutStartUSec='infinity')
        for name in ('StartLimitInterval', 'StartLimitIntervalUSec'):
            effective(dict(values, **{name: '5min'}))
        for bad in ({'WatchdogUSec': '0s'}, {'StartLimitBurst': '5'}, {'Restart': 'no'}, {'StartLimitIntervalUSec': '10s'}):
            with self.assertRaises(AssertionError):
                effective(dict(values, StartLimitIntervalUSec='5min') | bad)
        for invalid in ('', '300', '5s ignored', 'junk5min'):
            with self.assertRaises((AssertionError, ValueError)):
                duration(invalid)
        self.assertEqual(duration('2min 1ms'), 120.001)

    def test_only_manager_notification_records_count_as_receipts(self):
        journal = 'Ready on localhost\nactive (running)\nGot notification message from PID 42 (WATCHDOG=1)\n'
        self.assertEqual(receipts(journal), ['Got notification message from PID 42 (WATCHDOG=1)'])

    def test_receipts_are_scoped_by_pid_and_validate_exact_order_and_wire_subset(self):
        def line(pid, fields, modern=False):
            text = ': '+fields if modern else ' ('+fields+')'
            return f'[ 12.345] fm.service: Got notification message from PID {pid}'+text+'\n'
        first = line(41, 'READY=1, STATUS=Ready')+line(41, 'STOPPING=1, STATUS=Stopping')
        second = line(42, 'READY=1, STATUS=Ready', modern=True)
        lifecycle_receipts(first, 41)
        with self.assertRaises(AssertionError):
            lifecycle_receipts(first+second, 42) # Earlier PID's stop cannot satisfy this.
        self.assertEqual(receipt_events(first)[0]['manager_monotonic_seconds'], 12.345)
        for bad in (line(41, 'STOPPING=1, STATUS=Stopping')+line(41, 'READY=1, STATUS=Ready'),
                    first+line(41, 'STOPPING=1, STATUS=Stopping'),
                    first+line(41, 'WATCHDOG=1'), line(41, 'MAINPID=41'),
                    line(41, 'WATCHDOG=trigger'), line(41, 'WATCHDOG_USEC=120000000'),
                    line(41, 'READY=1, READY=1')):
            with self.assertRaises(AssertionError):
                lifecycle_receipts(bad, 41)
        with self.assertRaises(AssertionError):
            lifecycle_receipts(first, 41, failed=True)

    def test_228_only_accepts_raw_microseconds_and_zero_start_timeout(self):
        values = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3', CapabilityBoundingSet='0',
                      StartLimitAction='none', LimitCORE='0', KillMode='control-group', SendSIGKILL='no',
                      WatchdogUSec='120000000', RestartUSec='5000000', TimeoutStopUSec='75000000',
                      TimeoutStartUSec='0', StartLimitInterval='300000000')
        effective(values, legacy=True)
        self.assertEqual(duration('300000000', legacy=True), 300)
        self.assertEqual(values['StartLimitInterval'], '300000000')
        with self.assertRaises(AssertionError):
            effective(values)
        with self.assertRaises(AssertionError):
            effective(dict(values, StartLimitInterval='10'), legacy=True)

    def test_modern_watchdog_is_checked_at_running_not_as_an_inactive_timer(self):
        values = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3',
                      CapabilityBoundingSet='', StartLimitAction='none', LimitCORE='0', KillMode='control-group',
                      SendSIGKILL='no', WatchdogUSec='infinity', RestartUSec='5s', TimeoutStopUSec='1min 15s',
                      TimeoutStartUSec='infinity', StartLimitIntervalUSec='5min', ActiveState='inactive', SubState='dead')
        effective(values, modern=True)
        effective(dict(values, ActiveState='failed', SubState='failed', WatchdogUSec='8s'), modern=True)
        active = dict(values, ActiveState='active', SubState='running', WatchdogUSec='2min')
        effective(active, modern=True, running=True)
        for wrong in ('infinity', '8s', '0s'):
            with self.assertRaises(AssertionError):
                effective(dict(active, WatchdogUSec=wrong), modern=True, running=True)
        with self.assertRaises(AssertionError):
            effective(dict(values, CapabilityBoundingSet='CAP_CHOWN'), modern=True)
        with self.assertRaises(AssertionError):
            effective(dict(values, ActiveState='active'), modern=True)

    def test_228_eight_second_override_matches_observed_properties(self):
        p = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3',
                 StartLimitAction='none', LimitCORE='0', KillMode='control-group', SendSIGKILL='no',
                 CapabilityBoundingSet='0', WatchdogUSec='8s', RestartUSec='5s', TimeoutStopUSec='1min 15s',
                 TimeoutStartUSec='0', StartLimitInterval='300000000')
        effective(p, watchdog=8, legacy=True, running=True)
        with self.assertRaises(AssertionError):
            effective(p, legacy=True, running=True)

    def test_journal_visibility_wait_preserves_exact_receipt_assertions(self):
        line = '[ 1.0] host systemd[1]: Got notification message from PID 41 (STOPPING=1, STATUS=Stopping after service failure)'
        samples = iter(('', line))
        self.assertEqual(len(capture_lifecycle(lambda: next(samples), 41, ready=False, failed=True)), 1)
        with self.assertRaises(AssertionError):
            capture_lifecycle(lambda: line+'\n'+line, 41, ready=False, failed=True, timeout=0)
        with self.assertRaises(AssertionError):
            capture_lifecycle(lambda: line, 42, ready=False, failed=True, timeout=0)

    def test_watchdog_abort_survives_a_healthy_replacement_and_missed_restart_state(self):
        def line(t, message, unit='fm-notify-2.service'):
            return f'[{t:.6f}] host systemd[1]: {unit}: {message}\n'
        old = (line(542400.5, 'Forked /tmp/qualification-debug as 748')+
               line(542426, 'Watchdog timeout (limit 8s)!')+
               line(542426.01, 'Main process exited, code=dumped, status=6/ABRT')+
               line(542426.02, "Failed with result 'watchdog'.")+
               line(542426.03, 'Changed failed -> auto-restart'))
        # Exactly the observed failure: systemctl already reports PID981,
        # Result=success, status0. No properties from the failed invocation
        # remain, but durable old-PID evidence and timing remain available.
        replacement = (line(542431.04, 'Forked /tmp/qualification-debug as 981')+
                       line(542431.05, 'Got notification message from PID 981 (READY=1, STATUS=Ready)'))
        proof = watchdog_outcome(old+replacement, 'fm-notify-2.service', '748')
        self.assertEqual(proof['pid'], '748')
        self.assertEqual(proof['events']['exit']['signal'], 6)
        self.assertEqual(proof['restart_eligible_monotonic_seconds'], 542426.03)
        self.assertEqual(proof['result'], 'watchdog')
        for bad, pid in ((old+replacement, '981'), (old.replace('as 748', 'as 999')+replacement, '748'),
                         (old.replace("Failed with result 'watchdog'.", "Failed with result 'exit-code'."), '748'),
                         (old.replace('status=6/ABRT', 'status=1/FAILURE'), '748'),
                         (old.replace('limit 8s', 'limit 120s'), '748'),
                         (old.replace('fm-notify-2.service:', 'other.service:'), '748'),
                         (old+old+replacement, '748')):
            with self.assertRaises(AssertionError):
                watchdog_outcome(bad, 'fm-notify-2.service', pid)
        modern = old.replace('Changed failed -> auto-restart', 'Changed failed-before-auto-restart -> auto-restart')
        self.assertEqual(watchdog_outcome(modern+replacement, 'fm-notify-2.service', '748')['result'], 'watchdog')

    def test_startup_phase_times_require_the_action_main_pid_and_all_three_phases(self):
        text = ('fm.service[41]: file-mover: lab_startup_timing daemon_preflight_us=789\n'
                'fm.service[41]: file-mover: lab_startup_timing writer_full_validation_us=123\n'
                'fm.service[41]: file-mover: lab_startup_timing reader_pool_open_us=456\n')
        self.assertEqual(startup_timings(text, 41), {'daemon_preflight': .000789, 'writer_full_validation': .000123, 'reader_pool_open': .000456})
        for bad, pid in ((text, 42), (text.splitlines()[0], 41), (text+text, 41)):
            with self.assertRaises(AssertionError):
                startup_timings(bad, pid)

    def test_unapproved_suite_gap_blocks_qualification_even_with_passing_cases(self):
        self.assertEqual([gap['id'] for gap in PENDING_COVERAGE], ['SD-GAP-TLS-ADMIN-SUITES'])
        with self.assertRaises(RuntimeError):
            require_coverage_complete({'cases': [{'passed': True}], 'unapproved_coverage_gaps': PENDING_COVERAGE})
        require_coverage_complete({'unapproved_coverage_gaps': []})

    def test_identity_framing_matches_all_retained_golden_vectors(self):
        vectors = json.loads((ROOT/'docs/api/request-identity-v1.candidate.vectors.json').read_text(encoding='utf-8'))['vectors']
        for vector in vectors:
            r = vector['request']
            self.assertEqual(identity_digest(r['generator_id'], r['recording_id'].lower(), r['source_directory'], r['files'], r.get('expected_sizes_bytes')).hex(), vector['sha256'])
        self.assertEqual(len(vectors), 7)

    def test_checkpoint_bound_is_conservative_for_every_possible_entry_time(self):
        intervals = [dict(start=1., end=2.), dict(start=3., end=5.), dict(start=6., end=7.)]
        self.assertEqual(checkpoint_gap_bound(intervals), 4.)
        for a in (1., 1.5, 2.):
            for b in (3., 4., 5.):
                for c in (6., 6.5, 7.):
                    self.assertLessEqual(max(b-a, c-b), checkpoint_gap_bound(intervals))
        with self.assertRaises(AssertionError):
            checkpoint_gap_bound([dict(start=0, end=3), dict(start=2, end=4)])
        with self.assertRaises(AssertionError):
            checkpoint_gap_bound([])

    def test_private_http_errors_never_echo_raw_bytes(self):
        sentinel = b'PRIVATE_COOKIE_OR_VERIFIER'
        for raw in (sentinel, b'HTTP/1.1 '+sentinel+b'\r\n\r\n',
                    b'HTTP/1.1 200 OK\r\nContent-Length: '+sentinel+b'\r\n\r\n'):
            with self.assertRaises(ValueError) as raised:
                parse_http(raw)
            self.assertNotIn(sentinel.decode(), str(raised.exception))
        raw = b'HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}'
        self.assertEqual(parse_http(raw)[::2], (200, {}))
        with self.assertRaises(ValueError):
            parse_http(raw+b'junk')

    def test_core_collector_approval_is_explicit_and_narrow(self):
        pattern = '|/usr/lib/systemd/systemd-coredump %P %u %g %s %t %c %h %d %F'
        with self.assertRaises(ValueError):
            policy(pattern)
        value = policy(pattern, APPROVAL)
        self.assertFalse(value['changed'])
        self.assertEqual(value['approval'], dict(scope='disposable Podman lab VM only',
            approved_by='user', date='2026-12-01', collector=pattern))
        for bad in ('|/tmp/systemd-coredump %c', '| /usr/lib/systemd/systemd-coredump %c',
                    '|/usr/lib/systemd/systemd-coredump-extra %c',
                    '|/usr/lib/systemd/systemd-coredump %P',
                    '|/usr/lib/systemd/systemd-coredump %%c',
                    '|/usr/lib/systemd/systemd-coredump %c\nother'):
            with self.assertRaises(ValueError):
                policy(bad, APPROVAL)
        self.assertNotIn('approval', policy('core'))
        self.assertEqual(value['decision_id'], DECISION)
        self.assertEqual(value['pattern_sha256'], PATTERN_SHA256)
        for changed in (PATTERN+' ', PATTERN.replace('%F', '%f'), 'core'):
            with self.assertRaises(ValueError):
                policy(changed, APPROVAL)
        for bad_token in ('systemd-coredump', DECISION+':wrong', 'other:'+PATTERN_SHA256):
            with self.assertRaises(ValueError):
                policy(PATTERN, bad_token)

    def test_core_pattern_bytes_preserve_whitespace_and_exact_hash(self):
        self.assertEqual(proc_pattern((PATTERN+'\n').encode().hex()), PATTERN)
        for changed in (PATTERN+' ', PATTERN+'\r', ' '+PATTERN):
            decoded = proc_pattern((changed+'\n').encode().hex())
            self.assertEqual(decoded, changed)
            with self.assertRaises(ValueError):
                policy(decoded, APPROVAL)
        for invalid in ('not hex', '00ff0a', '616263'):
            with self.assertRaises(ValueError):
                proc_pattern(invalid)

    def test_vm_read_auto_selects_windows_wsl_without_ssh_or_a_shell(self):
        query = ['od', '-An', '-v', '-tx1', '/proc/sys/kernel/core_pattern']
        wsl = vm_read_command(query, platform='nt')
        self.assertEqual(wsl, ['wsl.exe', '-d', 'podman-machine-default', '-u', 'root',
                              '--exec', 'env', 'LC_ALL=C', 'SYSTEMD_COLORS=0', 'SYSTEMD_PAGER=cat', *query])
        ssh = vm_read_command(query, platform='posix')
        self.assertEqual(ssh[:6], ['podman', 'machine', 'ssh', 'podman-machine-default', 'sudo', '-n'])
        self.assertEqual(vm_read_command(query, 'ssh', platform='nt'), ssh)
        self.assertEqual(vm_read_command(query, 'wsl', platform='posix'), wsl)
        for fixed in (['cat', '/proc/sys/kernel/random/boot_id'], ['uname', '-r'], ['date', '+%s']):
            self.assertEqual(vm_read_command(fixed, 'wsl')[-len(fixed):], fixed)

    def test_vm_read_rejects_writes_shells_and_unscoped_dump_queries(self):
        query = ['coredumpctl', '--no-pager', '--since=@123', 'info',
                 'COREDUMP_PID=42', '_BOOT_ID='+'a'*32]
        self.assertEqual(vm_read_command(query, 'wsl')[-6:], query)
        for bad in (['sh', '-c', 'cat /proc/sys/kernel/core_pattern'],
                    ['sysctl', '-w', 'kernel.core_pattern=core'], ['coredumpctl', 'dump'],
                    query[:-1], query[:-2]+['COREDUMP_PID=42;rm', query[-1]],
                    ['cat', '/etc/shadow'], ['uname', '-r', '>out']):
            with self.assertRaises(ValueError):
                vm_read_command(bad, 'wsl')
        with self.assertRaises(ValueError):
            vm_read_command(['uname', '-r'], 'other')

    def test_immutable_image_ids_accept_only_complete_prefixed_or_bare_sha256(self):
        from systemd_cleanup import image_id
        digest = '963fb250282f2f6c2d4d645c340373478d498db0f4620d65798fc783b2f89d5b'
        self.assertEqual(image_id(digest), digest)
        self.assertEqual(image_id('sha256:'+digest), digest)
        for invalid in (digest[:12], 'sha256:'+digest[:12], 'sha512:'+digest,
                        'tag:latest', digest+' ', 'sha256:sha256:'+digest, None):
            with self.assertRaises(AssertionError):
                image_id(invalid)

    def test_report_cleanup_audits_before_any_removal_and_keeps_unknown_or_stored_cores(self):
        from systemd_cleanup import cleanup, cleanup_identity, HELPERS
        container, nonce, image = 'a'*64, 'b'*32, 'sha256:'+'c'*64
        boot = 'd'*32
        digests = {name: hashlib.sha256((ROOT/'scripts/systemd'/name).read_bytes()).hexdigest() for name in HELPERS}
        report = dict(manager_profile='228', suite='notify', broader_bootstrap_acknowledged=True,
            nfs_requested=False, container=container, cgroup_owner_nonce=nonce, image={'Id': image},
            bootstrap_ownership_attested=True, driver_sha256={'systemd/'+n: v for n, v in digests.items()},
            executed_helper_sha256=digests, core_policy=dict(policy(PATTERN, APPROVAL), vm='podman-machine-default',
                podman_connection='podman-machine-default-root', vm_boot_id=boot), retain_core_evidence=True,
            pending_core_audit=dict(vm='podman-machine-default', boot_id=boot, since=123, processes={'41':'9001'},
                pid_identities={'41':dict(comm='qualification-d', nspid=['9001','41'])}))
        report['pending_core_audit'] = complete_arm(report['pending_core_audit'])
        self.assertEqual(cleanup_identity(report), (container, nonce, image.removeprefix('sha256:')))
        self.assertEqual(cleanup_identity(dict(report, image={'Id': image.removeprefix('sha256:')})),
                         (container, nonce, image.removeprefix('sha256:')))
        for result in ('unknown', 'stored', 'none', 'non_core', 'historical', 'second_missing'):
            calls = []
            def raw(argv, **kwargs):
                calls.append(argv)
                value = ''
                if argv[0] == 'inspect':
                    value = json.dumps([dict(Id=container, Image=image,
                        Config=dict(Env=['FILE_MOVER_CGROUP_OWNER='+nonce]), State=dict(Running=result in ('non_core', 'historical')))])
                if argv[0] == 'exec' and result == 'non_core':
                    value = '[ 1.0] host systemd[1]: Child 41 (qualification-debug) died (code=exited, status=0/SUCCESS)\n'
                if argv[0] == 'exec' and result == 'historical':
                    value = '[ 1.0] host systemd[1]: Child 41 (qualification-d) died (code=killed, status=6/ABRT)\n'
                if argv[0] == 'logs':
                    value = 'FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+nonce+'\n'
                return SimpleNamespace(returncode=0, stdout=value, stderr='')
            def vm(argv):
                if argv[0] == 'od':
                    value = (PATTERN+'\n').encode().hex()
                elif argv[0] == 'cat':
                    value = boot+'\n'
                else:
                    self.assertNotEqual(result, 'non_core', 'non-core terminal exit must not demand a coredump record')
                    if result == 'unknown':
                        return SimpleNamespace(returncode=1, stdout='', stderr='')
                    if argv[0] == 'journalctl':
                        value = json.dumps(dict(_BOOT_ID=boot, COREDUMP_PID='60001', COREDUMP_SIGNAL='6',
                            COREDUMP_UID='1000', COREDUMP_GID='1000', COREDUMP_COMM='qualification-d',
                            COREDUMP_TIMESTAMP='124000000', COREDUMP_PROC_STATUS='NSpid: 60001 9001 41\n',
                            COREDUMP_CGROUP='/libpod-'+container+'.scope'))
                    else:
                        self.assertIn('COREDUMP_PID=60001', argv)
                        self.assertNotIn('COREDUMP_PID=9001', argv)
                        value = 'PID: 60001\nSignal: 6 (ABRT)\nStorage: '+('none' if result in ('none', 'historical', 'second_missing') else 'journal')+'\n'
                return SimpleNamespace(returncode=0, stdout=value, stderr='')
            evidence = {}
            candidate = dict(report)
            if result == 'second_missing':
                candidate['pending_core_audit'] = complete_arm(dict(vm='podman-machine-default', boot_id=boot,
                    since=123, processes={'41':'9001','42':'9002'}, pid_identities={
                        '41':dict(comm='qualification-d',nspid=['9001','41']),
                        '42':dict(comm='qualification-d',nspid=['9002','42'])}))
            if result in ('none', 'non_core', 'historical'):
                candidate = dict(report, image={'Id': image.removeprefix('sha256:')})
                if result == 'historical':
                    candidate['pending_core_audit'] = {k:v for k,v in report['pending_core_audit'].items() if k != 'pid_identities'}
                cleanup(candidate, raw, vm, APPROVAL, evidence)
                self.assertTrue(evidence['owned_container_removed'])
                self.assertIn(['rm', '--force', container], calls)
                self.assertTrue(any(argv[-1] == nonce and '--privileged' in argv for argv in calls))
            else:
                with self.assertRaises((AssertionError, ValueError, LookupError, RuntimeError)):
                    cleanup(candidate, raw, vm, APPROVAL, evidence)
                if result == 'second_missing':
                    self.assertEqual(len(evidence['core_audit']), 1)
                    self.assertFalse(evidence['core_audit'][0]['stored_core']) # first passed; second still blocks deletion
                self.assertFalse(any(argv[0] in ('rm', 'run') for argv in calls))
        legacy = dict(report, pending_core_audit={k:v for k,v in report['pending_core_audit'].items() if k != 'cgroup_at_arm'})
        calls = []
        with self.assertRaisesRegex(AssertionError, 'cgroup.procs roster missing'):
            cleanup(legacy, raw, vm, APPROVAL, {})
        self.assertFalse(any(argv[0] in ('rm','run') for argv in calls))
        for field, bad in (('container', 'a'*12), ('cgroup_owner_nonce', '../other'), ('bootstrap_ownership_attested', False)):
            with self.assertRaises(AssertionError):
                cleanup_identity(dict(report, **{field:bad}))

    def test_terminal_records_separate_arming_unknown_abort_and_non_core_exit(self):
        def row(pid, code, status):
            return f'[ 1.0] host systemd[1]: Child {pid} (qualification-debug) died (code={code}, status={status}/LABEL)\n'
        records = terminal_outcomes(row(748, 'dumped', 6)+row(804, 'killed', 9), {'748':'561261', '804':'561489'})
        self.assertEqual(records['748']['classification'], 'core audit required')
        self.assertEqual(records['804']['classification'], 'terminal non-core exit')
        sent = '[ 0.9] host systemd[1]: fm.service: Killing process 804 (qualification-debug) with signal SIGABRT.\n'
        ambiguous = terminal_outcomes(sent+row(804, 'killed', 9), ['804'])
        self.assertEqual(ambiguous['804']['classification'], 'core audit required')
        # exit(6) is not death by signal6. An absent or duplicate record is not
        # evidence of a clean exit; other unit/PID records cannot satisfy it.
        self.assertEqual(terminal_outcomes(row(748, 'exited', 6), ['748'])['748']['classification'], 'terminal non-core exit')
        for text in ('', row(999, 'exited', 0), row(748, 'exited', 0)*2,
                     row(748, 'killed', 999), row(748, 'exited', 999)):
            self.assertEqual(terminal_outcomes(text, ['748'])['748']['classification'], 'unknown')
        self.assertEqual(terminal_outcomes(row(748, 'killed', 6), ['748'])['748']['classification'], 'core audit required')

    def test_vm_namespace_entry_is_explicit_guarded_and_still_read_only(self):
        args = vm_read_command(['systemctl', 'is-active', 'systemd-journald.service'], 'wsl', systemd_pid=123)
        self.assertEqual(args[:7], ['wsl.exe', '-d', 'podman-machine-default', '-u', 'root', '--exec', 'sh'])
        self.assertEqual(args[7], '-c')
        guard = args[8]
        for check in ('NSpid', 'Uid', '.containerenv', '.dockerenv', 'file-mover-owned', 'nsenter', '--mount --pid --root --wd'):
            self.assertIn(check, guard)
        self.assertEqual(args[9:11], ['vm-read-namespace', '123'])
        import subprocess, shutil
        if shutil.which('sh'):
            self.assertEqual(subprocess.run(['sh', '-n'], input=guard.encode(), capture_output=True).returncode, 0)
        for bad in (0, -1, '123;touch /tmp/unowned', True):
            with self.assertRaises(AssertionError):
                vm_read_command(['uname', '-r'], 'wsl', systemd_pid=bad)
        with self.assertRaises(ValueError):
            vm_read_command(['sysctl', '-w', 'kernel.core_pattern=core'], 'wsl', systemd_pid=123)

    def test_read_only_probe_shell_and_offline_report_diagnosis(self):
        import importlib.util
        import subprocess
        spec = importlib.util.spec_from_file_location('vm_probe', ROOT/'scripts/probe-systemd-vm.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        import shutil
        if shutil.which('sh'):
            self.assertEqual(subprocess.run(['sh', '-n'], input=module.PROBE.encode(), capture_output=True).returncode, 0)
        report = dict(pending_core_audit=dict(vm='podman-machine-default', boot_id='a'*32, since=123,
            processes={'748':'561261', '804':'561489'}),
            final_journal='[ 1.0] host systemd[1]: Child 748 (qualification-debug) died (code=dumped, status=6/ABRT)\nPRIVATE_ENV_SENTINEL')
        result = module.diagnose(report)
        self.assertEqual(result['processes']['748']['classification'], 'core audit required')
        self.assertEqual(result['processes']['804']['classification'], 'unknown')
        self.assertNotIn('PRIVATE_ENV_SENTINEL', json.dumps(result))

    def test_live_pid_identity_is_frozen_in_the_selected_observer_namespace(self):
        from systemd_core import proc_identity
        status = 'Name:\tqualification-d\nNSpid:\t9001\t41\n'
        cgroup = '0::/machine.slice/libpod-'+'a'*64+'.scope\n'
        value = proc_identity(status, cgroup, '41', '9001', 'a'*64, None)
        self.assertEqual(value['nspid'], ['9001','41'])
        self.assertEqual(value['comm'], 'qualification-d')
        for bad_status, bad_group in ((status.replace('9001', '22'), cgroup),
                                      (status.replace('41', '42'), cgroup),
                                      (status+status, cgroup), (status, '/other')):
            with self.assertRaises(AssertionError):
                proc_identity(bad_status, bad_group, '41', '9001', 'a'*64, None)

    def test_dead_pid_mapping_uses_unique_namespace_chain_and_owned_fixture(self):
        from systemd_core import match_core_record, core_record_query, audit_coredump
        container, nonce, boot = 'a'*64, 'b'*32, 'c'*32
        context = dict(since=123, boot_id=boot, processes={'41':'9001'}) # historical report, no live snapshot
        terminal = dict(comm='qualification-d')
        row = dict(_BOOT_ID=boot, COREDUMP_PID='60001', COREDUMP_SIGNAL='6', COREDUMP_UID='1000',
                   COREDUMP_GID='1000', COREDUMP_COMM='qualification-d', COREDUMP_TIMESTAMP='124000000',
                   COREDUMP_PROC_STATUS='Name: qualification-d\nNSpid: 60001 9001 41\nPRIVATE_STATUS_SENTINEL',
                   COREDUMP_CGROUP='/machine.slice/libpod-'+container+'.scope')
        value = match_core_record(json.dumps(row), context, '41', container, nonce, terminal)
        self.assertEqual(value['collector_pid'], '60001')
        self.assertEqual(value['observer_pid'], '9001')
        second = dict(row, COREDUMP_PID='60002', COREDUMP_PROC_STATUS='NSpid: 60002 9002 42\n')
        two = json.dumps(row)+'\n'+json.dumps(second)
        both_context = dict(context, processes={'41':'9001','42':'9002'})
        self.assertEqual(match_core_record(two, both_context, '41', container, nonce, terminal)['collector_pid'], '60001')
        self.assertEqual(match_core_record(two, both_context, '42', container, nonce, terminal)['collector_pid'], '60002')
        self.assertNotIn('PRIVATE_STATUS_SENTINEL', repr(value))
        # The collector PID itself can be from an outer namespace omitted by
        # this procfs view; the same journal entry links it to the proven chain.
        reduced = dict(row, COREDUMP_PROC_STATUS='NSpid: 9001 41\n')
        self.assertEqual(match_core_record(json.dumps(reduced), context, '41', container, nonce, terminal)['collector_pid'], '60001')
        # Same time/comm/signal cannot identify either of two same-named workers.
        for changes in ({'COREDUMP_PROC_STATUS':''}, {'COREDUMP_PROC_STATUS':'NSpid: 60001 9001 42\n'},
                        {'COREDUMP_PROC_STATUS':'NSpid: 60001 9002 41\n'}, {'COREDUMP_CGROUP':'/other'},
                        {'COREDUMP_CGROUP':'/libpod-'+container+'extra.scope'}, {'_BOOT_ID':'d'*32},
                        {'COREDUMP_SIGNAL':'11'}, {'COREDUMP_UID':'0'}, {'COREDUMP_COMM':'other'},
                        {'COREDUMP_TIMESTAMP':'999999999999999'}):
            with self.assertRaises(LookupError):
                match_core_record(json.dumps(dict(row, **changes)), context, '41', container, nonce, terminal)
        with self.assertRaises(ValueError):
            match_core_record(json.dumps(row)+'\n'+json.dumps(row), context, '41', container, nonce, terminal)
        with self.assertRaises(ValueError) as raised:
            match_core_record('PRIVATE_RAW_SENTINEL', context, '41', container, nonce, terminal)
        self.assertNotIn('PRIVATE_RAW_SENTINEL', str(raised.exception))
        queries = []
        def read(argv):
            vm_read_command(argv, 'wsl', systemd_pid=17) # every emitted query must pass the fixed allowlist
            queries.append(argv)
            if argv[0] == 'journalctl':
                return SimpleNamespace(returncode=0, stdout=json.dumps(row))
            return SimpleNamespace(returncode=0, stdout='PID: 60001\nSignal: 6 (ABRT)\nStorage: none\n')
        result = audit_coredump(read, context, '41', container, nonce, terminal)
        self.assertFalse(result['stored_core'])
        self.assertIn('COREDUMP_PID=60001', queries[1])
        self.assertIn('COREDUMP_TIMESTAMP=124000000', queries[1])
        self.assertIn('--output-fields=', queries[0][5])
        for forbidden in ('COREDUMP_ENVIRON', 'COREDUMP_CMDLINE', 'COREDUMP_PROC_MAPS'):
            self.assertNotIn(forbidden, queries[0][5])
        with self.assertRaises(ValueError):
            vm_read_command(['cat', '/proc/9001/environ'], 'wsl', systemd_pid=17)
        with self.assertRaises(ValueError):
            vm_read_command([*queries[0][:5], '--output-fields=COREDUMP_ENVIRON', *queries[0][6:]], 'wsl', systemd_pid=17)

    def test_kernel_pipe_failure_uses_local_pid_and_independent_armed_time(self):
        from systemd_kernel_core import match_failure
        context = complete_arm(dict(since=1796098660, boot_id='a'*32, processes={'804':'561489'}))
        terminal = dict(status=6, code='killed', comm='qualification-d', classification='core audit required')
        message = 'coredump: 804(qualification-d): |/usr/lib/systemd/systemd-coredump pipe failed'
        line = '[568593.176688] '+message
        row = dict(MESSAGE=message, _BOOT_ID='a'*32, __REALTIME_TIMESTAMP='1796098666750000',
                   _SOURCE_BOOTTIME_TIMESTAMP='568593176688', _SOURCE_MONOTONIC_TIMESTAMP='568593176688')
        result = match_failure(line, json.dumps(row), context, '804', terminal)
        self.assertEqual(result['kernel_pid'], '804')
        self.assertEqual(result['line'], line)
        # Raw printk boottime differs from the manager's monotonic timestamp;
        # no estimated offset or current wall-clock conversion is used.
        for changes in ({'MESSAGE':message.replace('804(', '561489(')}, {'_BOOT_ID':'b'*32},
                        {'__REALTIME_TIMESTAMP':'1796099000000000'},
                        {'_SOURCE_BOOTTIME_TIMESTAMP':'568593176689'},
                        {'_SOURCE_MONOTONIC_TIMESTAMP':'542426750963'}):
            with self.assertRaises(LookupError):
                match_failure(line, json.dumps(dict(row, **changes)), context, '804', terminal)
        for wrong in (line.replace('804(', '561489('), line+' extra',
                      line.replace('systemd-coredump pipe', 'systemd-coredump-other pipe'),
                      line.replace(' pipe failed', ' %P %u %c pipe failed'), line+'\n'+line):
            with self.assertRaises((LookupError, ValueError)):
                match_failure(wrong, json.dumps(row), context, '804', terminal)
        with self.assertRaises(LookupError):
            match_failure(line, json.dumps(row)+'\n'+json.dumps(row), context, '804', terminal)
        with self.assertRaises(ValueError):
            match_failure(line, json.dumps(row), context, '804', dict(terminal, status=9))

    def test_kernel_no_core_path_requires_every_check_and_keeps_a_distinct_label(self):
        from systemd_core import audit_coredump
        from systemd_kernel_core import KERNEL_READ, STORE_READ, ENTRY_STORE_READ
        context = complete_arm(dict(since=123, boot_id='a'*32, processes={'41':'9001'}))
        terminal = dict(status=6, code='killed', comm='qualification-d', classification='core audit required')
        message = 'coredump: 41(qualification-d): |/usr/lib/systemd/systemd-coredump pipe failed'
        line = '[568593.176688] '+message
        row = dict(MESSAGE=message, _BOOT_ID='a'*32, __REALTIME_TIMESTAMP='124000000',
                   _SOURCE_BOOTTIME_TIMESTAMP='568593176688')
        for mode in ('ok', 'kernel_absent', 'files', 'late_record', 'pattern_change', 'unreadable', 'foreign_record', 'ctl_failure', 'ctl_record'):
            counts = {'core':0, 'pattern':0}
            calls = []
            def read(argv):
                command = vm_read_command(argv, 'wsl', systemd_pid=17)
                calls.append((argv, command))
                code, out = 0, ''
                if argv[0] == 'od':
                    counts['pattern'] += 1
                    out = ((PATTERN if mode != 'pattern_change' or counts['pattern'] == 1 else 'changed')+'\n').encode().hex()
                elif argv[0] == 'cat':
                    out = context['boot_id']+'\n'
                elif argv == [KERNEL_READ]:
                    out = line
                elif argv in ([STORE_READ], [ENTRY_STORE_READ]):
                    out = 'empty\n'
                    code = 79 if mode == 'files' else 0
                elif argv[0] == 'coredumpctl':
                    if mode == 'ctl_failure':
                        return SimpleNamespace(returncode=1, stdout='', stderr='Permission denied')
                    if mode == 'ctl_record':
                        return SimpleNamespace(returncode=0, stdout='record exists', stderr='')
                    return SimpleNamespace(returncode=1, stdout='', stderr='No coredumps found.')
                elif argv[0] == 'journalctl' and argv[6] == '_TRANSPORT=kernel':
                    out = '' if mode == 'kernel_absent' else json.dumps(row)
                else:
                    counts['core'] += 1
                    out = 'record appeared' if mode == 'late_record' and counts['core'] > 1 else ''
                    if mode == 'foreign_record':
                        out = json.dumps(dict(_BOOT_ID='b'*32))
                    code = 1 if mode == 'unreadable' else 0
                return SimpleNamespace(returncode=code, stdout=out)
            if mode == 'ok':
                with self.assertRaises(LookupError) as refusal:
                    audit_coredump(read, context, '41', 'c'*64, 'd'*32, terminal,
                                   kernel_approval=APPROVAL, pattern_at_arm=PATTERN_SHA256)
                value = refusal.exception.diagnostic
                self.assertIsNone(value['stored_core'])
                self.assertFalse(value['accepted_no_core_proof'])
                self.assertFalse(value['metadata_only'])
                self.assertEqual(value['evidence_kind'], 'kernel_pipe_failure')
                self.assertEqual(value['label'], 'diagnostic only; not an accepted no-core proof (user declined 2026-12-01)')
                self.assertNotIn('review_status', value)
                self.assertEqual(value['kernel_evidence']['line'], line)
                entry = [cmd for argv, cmd in calls if argv in ([KERNEL_READ], [ENTRY_STORE_READ])]
                self.assertTrue(entry)
                self.assertTrue(all(not any('nsenter' in arg for arg in cmd) for cmd in entry))
                selected = [cmd for argv, cmd in calls if argv == [STORE_READ]]
                self.assertTrue(any('nsenter' in arg for arg in selected[0]))
            else:
                with self.assertRaises((LookupError, ValueError, RuntimeError)):
                    audit_coredump(read, context, '41', 'c'*64, 'd'*32, terminal,
                                   kernel_approval=APPROVAL, pattern_at_arm=PATTERN_SHA256)
        with self.assertRaises(LookupError):
            audit_coredump(lambda argv: SimpleNamespace(returncode=0, stdout=''),
                          context, '41', 'c'*64, 'd'*32, terminal) # no implicit kernel fallback authorization
        for forbidden in (['dmesg', '-c'], [KERNEL_READ, 'other'], ['rm','/var/lib/systemd/coredump']):
            with self.assertRaises(ValueError):
                vm_read_command(forbidden, 'wsl', systemd_pid=17)
        import subprocess, shutil
        if shutil.which('sh'):
            from systemd_kernel_core import KERNEL_SCRIPT, STORE_SCRIPT
            for script in (KERNEL_SCRIPT, STORE_SCRIPT):
                self.assertEqual(subprocess.run(['sh','-n'], input=script.encode(), capture_output=True).returncode, 0)

    def test_cgroup_capture_accounts_for_descendants_and_all_proc_comm_sources(self):
        from systemd_core_scope import parse, validate, capture, untracked_aborts, main_exit
        root = '/sys/fs/cgroup/systemd/system.slice/fm-notify-0.service'
        text = ('GROUP\t/system.slice/fm-notify-0.service\nMAIN\t41\nFILE\t'+root+'/cgroup.procs\n'
                'FILE\t'+root+'/nested/cgroup.procs\nPID\t41\tqualification-d\nPID\t42\tqualification-d\n')
        scope = parse(text, 'fm-notify-0.service', True)
        self.assertEqual(set(scope['members']), {'41','42'})
        self.assertEqual(scope['members']['42']['comm_source'], '/proc/42/comm')
        context = dict(processes={'41':'9001','42':'9002'}, cgroup_at_arm=scope)
        validate(context)
        with self.assertRaises(AssertionError):
            validate(dict(context, processes={'41':'9001'})) # the second process cannot disappear from the audit
        for bad in (text+'PID\t42\tduplicate\n', text.replace('MAIN\t41','MAIN\t99'),
                    text.replace('PID\t42\tqualification-d','PID\t42\t'+('x'*16)),
                    text.replace(root+'/cgroup.procs', '/unowned/cgroup.procs')):
            with self.assertRaises(AssertionError):
                parse(bad, 'fm-notify-0.service', True)
        scripts = []
        def host(command, **kwargs):
            if command.startswith('systemctl'):
                return SimpleNamespace(returncode=0, stdout='ControlGroup=/system.slice/fm-notify-0.service\nMainPID=41\n')
            scripts.append(command)
            return SimpleNamespace(returncode=0, stdout=text)
        self.assertEqual(capture(host, 'fm-notify-0.service', True), scope)
        import subprocess, shutil
        if shutil.which('sh'):
            self.assertEqual(subprocess.run(['sh','-n'], input=scripts[0].encode(), capture_output=True).returncode, 0)
        self.assertIn('cat /proc/$pid/comm', scripts[0])
        events = ('[ 1.0] host systemd[1]: Child 41 (qualification-d) died (code=killed, status=6/ABRT)\n'
                  '[ 1.1] host systemd[1]: fm-notify-0.service: Killing process 99 (qualification-d) with signal SIGABRT.\n')
        self.assertEqual(untracked_aborts(events, {'41','42'}), ['99'])
        self.assertEqual(main_exit(context, {'41':dict(code='killed',status=6)})['ExecMainCode'], 2)
        with self.assertRaises(AssertionError):
            main_exit(context, {'41':dict(code='dumped',status=6)})

    def test_kernel_six_condition_failures_are_not_inferred_or_waived(self):
        from systemd_kernel_core import match_failure, audit
        context = complete_arm(dict(since=123, boot_id='a'*32, processes={'41':'9001'}))
        terminal = dict(code='killed', status=6, comm='qualification-d', classification='core audit required')
        message = 'coredump: 41(qualification-d): |/usr/lib/systemd/systemd-coredump pipe failed'
        line = '[568593.176688] '+message
        row = dict(MESSAGE=message, _BOOT_ID='a'*32, __REALTIME_TIMESTAMP='124000000',
                   _SOURCE_BOOTTIME_TIMESTAMP='568593176688')
        for field, value in (('cgroup_at_arm', None), ('kernel_before_hashes', None),
                             ('systemd_main_exit', dict(ExecMainCode=3,ExecMainStatus=6,main_pid='41'))):
            with self.assertRaises((AssertionError, ValueError)):
                match_failure(line, json.dumps(row), dict(context, **{field:value}), '41', terminal)
        with self.assertRaises(ValueError):
            match_failure(line, json.dumps(row), context, '41', dict(terminal,code='dumped'))
        for other in ('[568593.176689] coredump: 41(qualification-d): another coredump message',
                      '[568593.176689] coredump: 41(other): |/usr/lib/systemd/systemd-coredump pipe failed',
                      '[568593.176689] Core dump to |/usr/lib/systemd/systemd-coredump pipe failed',
                      '[568593.176689] coredump: no-pid: pipe failed'):
            with self.assertRaises(ValueError):
                match_failure(line+'\n'+other, json.dumps(row), context, '41', terminal)
            # The same old text before arming cannot be mistaken for a new event.
            before = dict(context, kernel_before_hashes=[hashlib.sha256(other.encode()).hexdigest()])
            self.assertEqual(match_failure(other+'\n'+line, json.dumps(row), before, '41', terminal)['kernel_pid'], '41')
        with self.assertRaises(ValueError):
            audit(lambda query: self.fail('no VM query allowed without a byte snapshot'),
                  dict(context,pattern_before_hex='00'), '41',terminal,APPROVAL,PATTERN_SHA256)

    def test_pre_snapshot_retirement_is_explicit_verified_and_never_acceptance(self):
        from systemd_cleanup import cleanup, HELPERS
        from systemd_retirement import LABEL, PRE_SNAPSHOT
        import copy
        container, nonce, image, boot = 'a'*64, 'b'*32, 'c'*64, 'd'*32
        digests = {name:hashlib.sha256((ROOT/'scripts/systemd'/name).read_bytes()).hexdigest() for name in HELPERS}
        original = dict(status='FAILED', manager_profile='228', suite='notify', broader_bootstrap_acknowledged=True,
            nfs_requested=False, container=container, cgroup_owner_nonce=nonce, image={'Id':image},
            bootstrap_ownership_attested=True, executed_helper_sha256=digests,
            driver_sha256=dict({'systemd/'+n:v for n,v in digests.items()}, **{'check-systemd-boundaries.py':next(iter(PRE_SNAPSHOT))}),
            core_policy=dict(policy(PATTERN,APPROVAL),vm='podman-machine-default',
                podman_connection='podman-machine-default-root',vm_boot_id=boot),retain_core_evidence=True,
            pending_core_audit=dict(vm='podman-machine-default',boot_id=boot,since=123,processes={'748':'561261','804':'561489'}),
            final_journal='\n'.join('[ 1.0] host systemd[1]: Child '+pid+' (qualification-d) died (code=killed, status=6/ABRT)' for pid in ('748','804')))
        for mode in ('ok','post_driver','roster','missing','duplicate','wrong_comm','record','journal_record','files','pattern','boot','identity','extra_reported','after_pattern','helper_failure'):
            report = copy.deepcopy(original)
            if mode == 'post_driver': report['driver_sha256']['check-systemd-boundaries.py'] = '0'*64
            if mode == 'roster': report['cases'] = [dict(cgroup_at_arm=None)]
            if mode == 'extra_reported': report['final_journal'] += '\n[ 2.0] host systemd[1]: Child 999 (qualification-d) died (code=killed, status=6/ABRT)'
            before = copy.deepcopy(report)
            events, reads, checkpoints = [], [], []
            evidence = {}
            counts = {'pattern':0}
            def raw(argv, **kwargs):
                events.append(argv)
                value, code = '', 0
                if argv[0] == 'inspect':
                    value = json.dumps([dict(Id=container,Image=image,Config=dict(Env=['FILE_MOVER_CGROUP_OWNER='+('0'*32 if mode=='identity' else nonce)]),State=dict(Running=True))])
                if argv[0] == 'logs': value = 'FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+nonce+'\n'
                if argv[0] == 'exec': value = report['final_journal']
                if argv[0] == 'rm':
                    self.assertTrue(checkpoints)
                    self.assertTrue(checkpoints[-1]['retirement_verification']['verified'])
                    self.assertFalse(checkpoints[-1]['acceptance_evidence'])
                    self.assertEqual(report,before)
                if argv[0] == 'run' and '/usr/local/libexec/cleanup-228.sh' in argv:
                    self.assertEqual(argv[-1],nonce)
                    code = 1 if mode == 'helper_failure' else 0
                return SimpleNamespace(returncode=code,stdout=value,stderr='')
            def read(argv):
                vm_read_command(argv,'wsl',systemd_pid=17)
                reads.append(argv)
                value, code, error = '',0,''
                if argv[0] == 'od':
                    counts['pattern'] += 1
                    changed = mode == 'pattern' or (mode == 'after_pattern' and counts['pattern'] >= 3)
                    value = (('changed' if changed else PATTERN)+'\n').encode().hex()
                elif argv[0] == 'cat': value = ('0'*32 if mode=='boot' else boot)+'\n'
                elif argv[0] == 'coredumpctl':
                    self.assertFalse(any(arg.startswith('--until') for arg in argv))
                    value = 'record exists' if mode=='record' else ''
                    error = '' if mode=='record' else 'No coredumps found.'
                    code = 0 if mode=='record' else 1
                elif argv == ['mover-kernel-pipe-failures']:
                    lines = ['[568593.176688] coredump: '+pid+'(qualification-d): |/usr/lib/systemd/systemd-coredump pipe failed' for pid in ('748','804')]
                    if mode=='missing': lines.pop()
                    if mode=='duplicate': lines.append(lines[0])
                    if mode=='wrong_comm': lines[0] = lines[0].replace('qualification-d','other')
                    value = '\n'.join(lines)
                elif argv[0] == 'journalctl':
                    value = '{}' if mode=='journal_record' else ''
                elif argv[0].startswith('mover-'):
                    value = 'empty'
                    code = 79 if mode=='files' else 0
                return SimpleNamespace(returncode=code,stdout=value,stderr=error)
            def checkpoint(): checkpoints.append(copy.deepcopy(evidence))
            if mode == 'ok':
                cleanup(report,raw,read,APPROVAL,evidence,retire_pre_snapshot=True,checkpoint=checkpoint)
                self.assertEqual(evidence['label'],LABEL)
                self.assertTrue(evidence['retirement_complete'])
                self.assertFalse(evidence['acceptance_evidence'])
                self.assertEqual(len(evidence['retirement_verification']['kernel']),2)
                self.assertIn(['rm','--force',container],events)
                self.assertTrue(checkpoints[1]['owned_container_removed'])
            else:
                with self.assertRaises((AssertionError,ValueError,LookupError,RuntimeError)):
                    cleanup(report,raw,read,APPROVAL,evidence,retire_pre_snapshot=True,checkpoint=checkpoint)
                if mode != 'helper_failure':
                    self.assertFalse(any(argv[0] in ('rm','run') for argv in events))
                else:
                    self.assertTrue(evidence['owned_container_removed'])
                    self.assertFalse(evidence['retirement_complete'])
            self.assertEqual(report,before) # old report object and all verdicts stay untouched

    def test_retirement_requires_cleanup_and_checkpoints_a_new_ledger(self):
        import importlib.util, subprocess, sys, copy, io
        from unittest.mock import patch
        from contextlib import redirect_stdout
        from systemd_retirement import LABEL
        driver = ROOT/'scripts/check-systemd-boundaries.py'
        invalid = subprocess.run([sys.executable,str(driver),'--retire-pre-snapshot'],capture_output=True,text=True)
        self.assertEqual(invalid.returncode,2)
        self.assertIn('requires --cleanup',invalid.stderr)
        spec = importlib.util.spec_from_file_location('cleanup_driver',driver)
        module = importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder)/'report.json'
            contents = b'{"status":"FAILED"}\n'
            source.write_bytes(contents)
            def cleanup(report,raw,read,approval,evidence,**kwargs):
                self.assertTrue(kwargs['retire_pre_snapshot'])
                self.assertEqual(evidence['connection_warmup']['status'],'ready')
                raw(['version']) # after warm-up: default call budget stays45s
                evidence['stage']='verification complete before teardown'
                kwargs['checkpoint']()
                files=list(Path(folder).glob('cleanup-*.json'))
                self.assertEqual(len(files),1)
                self.assertEqual(json.loads(files[0].read_text())['stage'],evidence['stage'])
                self.assertEqual(source.read_bytes(),contents)
                evidence.update(retirement_complete=True,label=LABEL)
            arguments=[str(driver),'--cleanup',str(source),'--retire-pre-snapshot','--suite','notify',
                       '--allow-host-cgroup-bootstrap','--vm-read','wsl','--vm-systemd-pid','17']
            warm_calls = []
            def run(command, **kwargs):
                warm_calls.append((command,kwargs))
                self.assertEqual(kwargs['stdin'],subprocess.DEVNULL)
                if len(warm_calls)==1:
                    self.assertEqual(command[3:], ['info','--format','{{.Host.Arch}}'])
                    self.assertEqual(kwargs['timeout'],180)
                else:
                    self.assertEqual(command[3:],['version'])
                    self.assertEqual(kwargs['timeout'],45)
                return SimpleNamespace(returncode=0,stdout='amd64\n',stderr='')
            with patch.object(sys,'argv',arguments),patch('systemd_cleanup.cleanup',side_effect=cleanup),patch('subprocess.run',side_effect=run),redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(),0)
            final=json.loads(next(Path(folder).glob('cleanup-*.json')).read_text())
            self.assertEqual(len(warm_calls),2)
            self.assertEqual(final['connection_warmup']['status'],'ready')
            self.assertEqual(final['connection_warmup']['architecture'],'amd64')
            self.assertEqual(final['status'],'RETIRED')
            self.assertEqual(final['label'],LABEL)
            self.assertFalse(final['acceptance_evidence'])
            self.assertEqual(source.read_bytes(),contents)
            self.assertFalse(list(Path(folder).glob('*.tmp')))

    def test_podman_cold_warmup_has_separate_budget_and_records_success_or_failure(self):
        import importlib.util, subprocess
        from unittest.mock import patch
        spec=importlib.util.spec_from_file_location('warmup_driver',ROOT/'scripts/check-systemd-boundaries.py')
        module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        for mode in ('ready','timeout','failed','bad_arch'):
            report={}
            def run(command,**kwargs):
                self.assertEqual(command,['podman','--connection','podman-machine-default-root','info','--format','{{.Host.Arch}}'])
                self.assertEqual(kwargs['timeout'],180)
                self.assertEqual(kwargs['stdin'],subprocess.DEVNULL)
                if mode=='timeout': raise subprocess.TimeoutExpired(command,180)
                return SimpleNamespace(returncode=125 if mode=='failed' else 0,
                    stdout='PRIVATE_OUTPUT_SENTINEL\nmore' if mode=='bad_arch' else 'amd64\n',stderr='')
            with patch('subprocess.run',side_effect=run),patch.object(module.time,'monotonic',side_effect=[100.,159.9]):
                if mode=='ready': module.warm_up_connection('podman-machine-default-root',report)
                else:
                    with self.assertRaises(RuntimeError): module.warm_up_connection('podman-machine-default-root',report)
            warm=report['connection_warmup']
            self.assertEqual(warm['duration_seconds'],59.9)
            self.assertEqual(warm['timeout_seconds'],180)
            self.assertEqual(warm['status'],mode if mode in ('ready','timeout') else 'failed')
            self.assertNotIn('PRIVATE_OUTPUT_SENTINEL',repr(report))

    def test_vm_pid_mapping_uses_host_pid_not_container_pid(self):
        self.assertEqual(host_pids('HPID PID\n9001 41\n9002 42\n', ['41', '42']),
                         {'41': '9001', '42': '9002'})
        for bad in ('PID HPID\n41 9001', 'HPID PID\n9001 41\n9002 41', 'HPID PID\n9001 42'):
            with self.assertRaises(ValueError):
                host_pids(bad, ['41'])

    def test_only_matching_metadata_storage_none_proves_no_stored_core(self):
        def info(storage):
            return (' PID: 9001 (file-mover)\n Signal: 6 (ABRT)\n Storage: '+storage+
                    '\n Message: PRIVATE_BACKTRACE_SENTINEL\n')
        value = metadata(info('none'), '9001')
        self.assertFalse(value['stored_core'])
        self.assertTrue(value['metadata_only'])
        self.assertNotIn('PRIVATE_BACKTRACE', repr(value))
        for stored in ('journal', '/var/lib/systemd/coredump/core.fixture (present)',
                       '/var/lib/systemd/coredump/core.fixture (truncated)',
                       '/var/lib/systemd/coredump/core.fixture (missing)',
                       '/var/lib/systemd/coredump/core.fixture (error)'):
            self.assertTrue(metadata(info(stored), '9001')['stored_core'])
        for bad in ('', info('unknown'), info('none').replace('9001', '42'),
                    info('none').replace('6 (ABRT)', '11 (SEGV)'),
                    info('none')+' Storage: none\n'):
            with self.assertRaises(ValueError):
                metadata(bad, '9001')

    def test_confirmation_measurement_observes_recovery_but_preserves_strict_failure(self):
        from systemd_history import confirmation_with_measurement
        now=[100.0]
        waits=[]
        def wait(seconds):
            waits.append(seconds)
            now[0]+=seconds
        strict=AssertionError('original strict 503')
        records=[]
        replies=iter([(503,'storage_unavailable'),(503,'service_busy'),(200,None)])
        def request(method,path,**kwargs):
            self.assertEqual((method,path),('GET','fixture-confirmation'))
            self.assertEqual(kwargs['selection'],[1,2])
            code,error=next(replies)
            entry=dict(operation='confirmation',http_status=code,start=now[0],elapsed_seconds=2)
            if error:entry['error_code']=error
            now[0]+=2
            records.append(entry)
            if not kwargs.get('measurement'):
                self.assertTrue(kwargs['witness'])
                raise strict
            self.assertNotIn('witness',kwargs) # diagnostics are not freshness evidence
            return entry
        result={}
        checkpoints=[]
        with self.assertRaises(AssertionError) as caught:
            confirmation_with_measurement(request,'fixture-confirmation',[1,2],records,result,90,
                lambda:checkpoints.append(True),clock=lambda:now[0],wait=wait)
        self.assertIs(caught.exception,strict)
        measure=result['history_confirmation_availability_measurement']
        self.assertEqual(measure['status'],'first_success_observed')
        self.assertFalse(measure['acceptance_passed'])
        self.assertEqual(measure['strict_failure_after_ready_observed_seconds'],12)
        self.assertEqual(measure['first_success_after_ready_observed_seconds'],19)
        self.assertEqual(waits,[1,2])
        self.assertEqual([a['http_status'] for a in measure['attempts']],[503,200])
        self.assertTrue(checkpoints)
        # A diagnostic transport failure also leaves the acceptance failure intact.
        records=[dict(operation='confirmation',http_status=503,
                      error_code='storage_unavailable',start=now[0],elapsed_seconds=2)]
        result={}
        def broken_request(*args,**kwargs):
            if kwargs.get('measurement'):raise RuntimeError('PRIVATE_BYTES')
            raise strict
        with self.assertRaises(AssertionError) as caught:
            confirmation_with_measurement(broken_request,'fixture',[1],records,result,90,
                clock=lambda:now[0],wait=wait)
        self.assertIs(caught.exception,strict)
        self.assertEqual(result['history_confirmation_availability_measurement']['status'],'observation_error')
        self.assertNotIn('PRIVATE',json.dumps(result))

    def test_confirmation_measurement_is_bounded_and_does_not_hide_other_errors(self):
        from systemd_history import measure_confirmation, confirmation_with_measurement
        now=[0.0]
        def wait(seconds):now[0]+=seconds
        count=[]
        def unavailable():
            count.append(True)
            return dict(http_status=503,error_code='storage_unavailable')
        record={}
        measure_confirmation(unavailable,record,0,clock=lambda:now[0],wait=wait,budget=8)
        self.assertEqual(record['status'],'observation_window_exhausted')
        self.assertEqual(record['elapsed_seconds'],8)
        self.assertEqual(len(count),3) # attempts at 1,3,7; none at/after deadline
        def broken():raise RuntimeError('PRIVATE_HTTP_BYTES')
        record={}
        measure_confirmation(broken,record,0,clock=lambda:now[0],wait=wait,budget=8)
        self.assertEqual(record['error_type'],'RuntimeError')
        self.assertNotIn('PRIVATE',json.dumps(record))
        record={}
        measure_confirmation(lambda:dict(http_status=401,error_code='authentication_required'),
                             record,0,clock=lambda:now[0],wait=wait,budget=8)
        self.assertEqual(record['status'],'nonretryable_observation')
        for entry in ({'operation':'clear','http_status':503,'error_code':'storage_unavailable'},
                      {'operation':'confirmation','http_status':400,'error_code':'invalid_selection'}):
            result={}
            def strict(*args,**kwargs):raise AssertionError('strict')
            with self.assertRaisesRegex(AssertionError,'strict'):
                confirmation_with_measurement(strict,'fixture',[1],[entry],result,0)
            self.assertEqual(result,{})

    def test_modern_history_unit_uses_prepared_mounts_without_changing_common_unit(self):
        ordinary=render('/tmp/debug','/tmp/c.json','/run/e.env')
        self.assertNotIn('MountAPIVFS=',ordinary)
        self.assertNotIn('BindLogSockets=',ordinary)
        for canonical in (False,True):
            history=render('/tmp/debug','/tmp/c.json','/run/e.env',pre_mounted_root=True,canonical=canonical)
            self.assertIn('RootDirectory=/sles\nMountAPIVFS=no\nBindLogSockets=no\n',history)
            self.assertIn('NoNewPrivileges=yes',history)
            self.assertIn('CapabilityBoundingSet=\n',history)
            self.assertIn('WatchdogSec=120',history)

    def test_history_service_mount_evidence_rejects_subdirectory_root_and_aliases(self):
        from systemd_history import direct_local_mounts
        paths=['/tmp/local/fixture/operator/api.sock','/tmp/local/fixture/account','/tmp/local/fixture/credentials']
        direct='1 0 0:1 / / rw - overlay overlay rw\n2 1 0:2 / /proc rw - proc proc rw\n'
        self.assertEqual(set(direct_local_mounts(direct,paths)),set(paths))
        for bad in (direct.replace('0:1 / /','0:1 /sles /'),
                    direct+'3 1 0:1 / /alias rw - overlay overlay rw\n',
                    direct+'3 1 0:3 /subdir /tmp/local rw - tmpfs tmpfs rw\n',
                    direct.replace('overlay overlay','nfs server'), ''):
            with self.subTest(inventory=bad),self.assertRaises(AssertionError):
                direct_local_mounts(bad,paths)
        # A safe nested mount cannot hide an unsafe ancestor root.
        unsafe=direct.replace('0:1 / /','0:1 /sles /')+'3 1 0:3 / /tmp/local rw - tmpfs tmpfs rw\n'
        with self.assertRaises(AssertionError):direct_local_mounts(unsafe,paths)

    def test_history_chroot_without_visible_root_checks_all_remaining_mounts(self):
        from systemd_history import direct_local_mounts, record_service_mounts
        # proc/dev/notify remain visible, but the enclosing '/' mount point is
        # outside this chroot. Match the product's visible-ancestor semantics.
        text=('2 1 0:2 / /proc rw - proc proc rw\n'
              '3 1 0:3 / /dev rw - tmpfs tmpfs rw\n'
              '4 1 0:4 /notify /run/systemd/notify rw - tmpfs tmpfs rw\n')
        paths=['/tmp/local/fixture/operator/api.sock','/tmp/local/fixture/account']
        self.assertEqual(direct_local_mounts(text,paths),dict.fromkeys(paths,[]))
        result={}
        record_service_mounts(result,'41',text,paths)
        observed=result['history_mount_observations'][0]
        self.assertTrue(observed['passed'])
        self.assertFalse(observed['visible_root_entry'])
        self.assertEqual(observed['paths_without_visible_ancestor'],paths)
        self.assertEqual(observed['mountinfo'],text)
        # No '/' entry does NOT excuse unsafe visible ancestor mounts.
        for extra in ('5 1 0:5 /subdir /tmp/local rw - tmpfs tmpfs rw\n',
                      '5 1 0:5 / /tmp/local rw - nfs server rw\n',
                      '5 1 0:5 / /tmp/local rw - tmpfs tmpfs rw\n6 1 0:5 / /alias rw - tmpfs tmpfs rw\n',
                      '5 1 0:5 / /tmp/local/fixture/operator/api.sock rw - tmpfs tmpfs rw\n'):
            result={}
            with self.subTest(extra=extra),self.assertRaises(AssertionError):
                record_service_mounts(result,'41',text+extra,paths)
            self.assertFalse(result['history_mount_observations'][0]['passed'])
            self.assertEqual(result['history_mount_observations'][0]['mountinfo'],text+extra)

    def test_history_mount_failure_capture_and_read_are_bounded(self):
        from systemd_history import record_service_mounts, MOUNTINFO_READ_LIMIT, MOUNTINFO_EVIDENCE_LIMIT
        text='1 0 0:1 /sles / rw - overlay overlay rw\n'
        for size in (0,MOUNTINFO_READ_LIMIT):
            result={}
            inventory=text+'x'*size
            with self.assertRaises(AssertionError):record_service_mounts(result,'41',inventory,['/tmp/socket'])
            entry=result['history_mount_observations'][0]
            capture=''.join(entry.get(key,'') for key in ('mountinfo','mountinfo_prefix','mountinfo_suffix'))
            self.assertLessEqual(len(capture.encode()),MOUNTINFO_EVIDENCE_LIMIT)
            self.assertEqual(entry['source'],'/proc/41/mountinfo')
            self.assertEqual(entry['observed_bytes'],len(inventory))
            self.assertEqual(entry['truncated'],size>0)
            self.assertFalse(entry['passed'])

    def test_actual_history_clear_request_uses_integer_selection_and_confirmation(self):
        from systemd_history import clear_history, clear_batches
        for ids in (next(clear_batches()),[10000],[(1<<63)-1], [1,1,2]):
            calls=[]
            def request(method,path,data,proof,**kwargs):
                # Round-trip the exact data the real private request JSON-encodes.
                wire=json.dumps(data).encode()
                decoded=json.loads(wire)
                self.assertEqual(set(decoded),{'job_ids'})
                self.assertEqual(decoded['job_ids'],ids)
                self.assertTrue(all(type(i) is int and 0<i<(1<<63) for i in decoded['job_ids']))
                self.assertEqual((method,path),('POST','/api/v2/admin/jobs/clear-history'))
                self.assertEqual(proof,'PRIVATE_CONFIRMATION')
                self.assertEqual(kwargs,dict(witness=True,selection=ids))
                self.assertNotIn(b'PRIVATE_CONFIRMATION',wire)
                calls.append(True)
                return {'cleared_count':len(set(ids))}
            self.assertEqual(clear_history(request,ids,'PRIVATE_CONFIRMATION'),{'cleared_count':len(set(ids))})
            self.assertEqual(calls,[True])

    def test_history_clear_selection_is_batched_not_one_10000_id_request(self):
        from systemd_history import clear_batches
        batches=list(clear_batches())
        self.assertEqual(len(batches),313)
        self.assertEqual([i for batch in batches for i in batch],list(range(1,10001)))
        self.assertTrue(all(0 < len(batch) <= 32 for batch in batches))
        self.assertLess(max(len('/api/v2/admin/jobs?confirm_action=clear-history&job_ids='+','.join(map(str,batch))) for batch in batches),256)

    def test_history_error_diagnostics_allow_only_public_codes_and_safe_metadata(self):
        from systemd_history import admin_outcome, require_admin_success, safe_error_code
        from unittest.mock import patch
        for code in ('storage_unavailable','service_busy'):
            entry=dict(operation='confirmation',selection_count=32,first_job=1,last_job=32)
            with patch('systemd_history.time.monotonic',return_value=12.125):
                admin_outcome(entry,503,{'error':code,'token':'PRIVATE_TOKEN','detail':'PRIVATE_BODY'},10)
            self.assertEqual(entry['elapsed_seconds'],2.125)
            self.assertEqual(entry['error_code'],code)
            with self.assertRaises(AssertionError) as error:require_admin_success(entry)
            self.assertIn(code,str(error.exception))
            self.assertNotIn('PRIVATE',str(error.exception))
        for body in (None,[],{'error':[]},{'error':'PRIVATE_IDENTIFIER'},{'error':{'token':'PRIVATE'}}):
            self.assertEqual(safe_error_code(body),'unrecognized_error_code')
        entry={}
        with patch('systemd_history.time.monotonic',return_value=11):
            admin_outcome(entry,200,{'cookie':'PRIVATE'},10)
        require_admin_success(entry)
        self.assertEqual(entry,dict(http_status=200,elapsed_seconds=1))

    def test_history_poller_authenticates_only_on_admin_https_and_refuses_errors(self):
        from systemd_history import admin_display_poll
        calls=[]
        body=dict(items=[],next_cursor=None,confirmation=None)
        def wire(code=200,value=body):
            payload=json.dumps(value).encode()
            return f'HTTP/1.1 {code} Test\r\nContent-Length: {len(payload)}\r\n\r\n'.encode()+payload
        def client(command,payload,**kw):
            calls.append((command,payload,kw))
            return wire()
        result=admin_display_poll(client,'/sles/private-creds','session=PRIVATE_COOKIE','PRIVATE_CSRF')
        self.assertEqual(result,{'http_status':200,'item_count':0})
        command,payload,options=calls[0]
        self.assertIn('-connect 127.0.0.1:19880',command)
        self.assertIn('-verify_return_error',command)
        self.assertNotIn('PRIVATE_',command)
        self.assertTrue(payload.startswith(b'GET /api/v2/admin/jobs?limit=1 HTTP/1.1\r\n'))
        self.assertIn(b'Cookie: session=PRIVATE_COOKIE\r\n',payload)
        self.assertIn(b'Mover-CSRF-Token: PRIVATE_CSRF\r\n',payload)
        self.assertEqual(options,dict(manager=True,phase='history-display-poll',timeout=20,record_operation=False))
        for code in (401,403,503):
            with self.assertRaises(AssertionError) as error:
                admin_display_poll(lambda *a,**kw:wire(code,{'error':'storage_unavailable','private':'PRIVATE_VALUE'}),'/creds','c','t')
            self.assertNotIn('PRIVATE_VALUE',str(error.exception))
        for bad in ({'phase':'Running'},dict(items=[{},{}],next_cursor=None,confirmation=None),
                    dict(items=[],next_cursor=None,confirmation={'token':'PRIVATE_VALUE'})):
            with self.assertRaises(AssertionError):admin_display_poll(lambda *a,**kw:wire(value=bad),'/creds','c','t')

    def test_background_private_input_does_not_mutate_or_checkpoint_shared_report(self):
        import ast
        import subprocess
        import time
        source=ROOT/'scripts/check-systemd-boundaries.py'
        node=next(n for n in ast.walk(ast.parse(source.read_text())) if isinstance(n,ast.FunctionDef) and n.name=='stdin_exec')
        module=ast.fix_missing_locations(ast.Module(body=[node],type_ignores=[]))
        for record_operation in (False,True):
            report={};saved=[];calls=[]
            def run(command,**options):
                calls.append((command,options))
                return SimpleNamespace(returncode=0,stdout=b'private response',stderr=b'')
            env=dict(engine=['podman','--connection','test'],prefix=lambda user:['exec','container'],
                     record=report,checkpoint=lambda:saved.append(True),time=time,
                     subprocess=SimpleNamespace(run=run,TimeoutExpired=subprocess.TimeoutExpired))
            exec(compile(module,str(source),'exec'),env)
            self.assertEqual(env['stdin_exec']('openssl test',b'PRIVATE_REQUEST',manager=True,
                phase='history-display-poll',timeout=20,record_operation=record_operation),b'private response')
            self.assertEqual(calls[0][1]['input'],b'PRIVATE_REQUEST')
            self.assertNotIn('PRIVATE_REQUEST',repr(calls[0][0]))
            self.assertNotIn('PRIVATE_REQUEST',repr(report))
            self.assertEqual(len(saved),2 if record_operation else 0)
            self.assertEqual(bool(report),record_operation)

    def test_display_poll_requires_real_clear_overlap_and_reports_distribution(self):
        from systemd_history import display_poll_evidence
        samples=[dict(http_status=200,start=11,end=12),dict(http_status=200,start=12.5,end=13)]
        witnesses=[dict(kind='POST',start=11.5,end=14)]
        result=display_poll_evidence(samples,witnesses,10,20)
        self.assertEqual((result['count'],result['p50'],result['p95'],result['maximum']),(2,.5,1,1))
        for readings,actions,start,end in (([],witnesses,10,20),(samples,[],10,20),
                (samples,[dict(kind='GET',start=11.5,end=14)],10,20),
                (samples,witnesses,14,20),([dict(http_status=503,start=11,end=12)],witnesses,10,20)):
            with self.assertRaises(AssertionError):display_poll_evidence(readings,actions,start,end)

    def test_small_offline_dataset_has_exact_cancelled_claims_and_no_reservations(self):
        with tempfile.TemporaryDirectory(prefix='systemd-test-') as folder:
            path = Path(folder)/'fixture.sqlite'
            with closing(sqlite3.connect(path)) as db, db:
                for name in ('jobs.sql', 'schema.sql', 'claims.sql', 'cancellations.sql'):
                    db.executescript((ROOT/'rust/crates/mover-store/src'/name).read_text(encoding='utf-8'))
                db.executescript((ROOT/'rust/crates/mover-store/src/destination_bindings.sql').read_text().split('-- Widen')[0])
                db.execute('CREATE TABLE source_enrollment(singleton INTEGER)')
                db.execute('INSERT INTO source_enrollment VALUES(1)')
            config = dict(generator_id='fixture', source_root='/tmp/source', destination_root='/tmp/destination',
                          source_binding={'root_id': 'source'}, destination_binding={'root_id': 'destination'})
            result = populate(path, config, jobs=3, files=2)
            self.assertEqual(result['completed_claims'], 6)
            with closing(sqlite3.connect(path)) as db, db:
                self.assertEqual(db.execute("SELECT count(*) FROM cancellations WHERE state='Cancelled'").fetchone()[0], 3)
                self.assertEqual(db.execute('SELECT count(*) FROM reservations').fetchone()[0], 0)
                self.assertEqual(db.execute('SELECT count(*) FROM claims WHERE done=1').fetchone()[0], 6)
                rows=db.execute('SELECT job_id,binding,observation FROM destination_bindings ORDER BY job_id').fetchall()
                self.assertEqual([r[0] for r in rows], [1,2,3])
                self.assertTrue(all(json.loads(r[1]) == config['destination_binding'] and r[2] is None for r in rows))
                self.assertFalse(db.execute('PRAGMA foreign_key_check').fetchall())
            with self.assertRaises(AssertionError):
                populate(path, config, jobs=3, files=2)


if __name__ == '__main__':
    unittest.main()
