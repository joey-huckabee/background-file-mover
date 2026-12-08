"""Portable, synthetic retirement checks; never connects to a VM."""
import copy
import json
from types import SimpleNamespace
import unittest

from systemd_core import PATTERN, VM, CONNECTION
from systemd_modern_retirement import retire, timeout_origin, DECISION, RUN, PREFIX, LABEL


class Retirement(unittest.TestCase):
    def test_origin_requires_assignment_and_effective_agreement(self):
        cat = '# /etc/systemd/system/fm-notify-7.service\n[Service]\n# base\n# /usr/lib/systemd/system/service.d/fixture.conf\n[Service]\nTimeoutStopFailureMode=abort\n'
        result = timeout_origin(cat,'TimeoutStopFailureMode=abort\n')
        self.assertTrue(result['resolved'])
        self.assertEqual(result['source'],'/usr/lib/systemd/system/service.d/fixture.conf')
        self.assertFalse(timeout_origin(cat,'TimeoutStopFailureMode=terminate\n')['resolved'])
        self.assertFalse(timeout_origin('[Service]\n','TimeoutStopFailureMode=abort\n')['resolved'])
        cat += '# /etc/systemd/system/fm-notify-7.service.d/override.conf\n [Service] \n  TimeoutStopFailureMode=terminate  \n'
        self.assertEqual(timeout_origin(cat,'TimeoutStopFailureMode=terminate')['source'],
                         '/etc/systemd/system/fm-notify-7.service.d/override.conf')

    def exercise_fixture(self, mode='ok'):
        cid, image, boot = PREFIX+'a'*(64-len(PREFIX)), 'b'*64, 'c'*32
        report = dict(run_id=RUN, manager_profile='modern',suite='notify',status='FAILED',retain_core_evidence=True,
                      container=cid,image={'Id':image},cases=[{} for _ in range(8)],
                      core_policy=dict(vm=VM,podman_connection=CONNECTION,vm_boot_id=boot,pattern=PATTERN))
        if mode == 'wrong_run': report['run_id']='other'
        if mode == 'wrong_container': report['container']='d'*64
        original=copy.deepcopy(report)
        evidence, calls, checkpoints = {}, [], []
        def response(stdout='',code=0,stderr=''):
            return SimpleNamespace(stdout=stdout,stderr=stderr,returncode=code)
        def raw(args, **kwargs):
            calls.append(args)
            if args[0]=='inspect':
                return response(json.dumps([dict(Id=cid,Image='e'*64 if mode=='image' else 'sha256:'+image,State={'Running':True})]))
            if args[0]=='logs': return response('boot log')
            if args[0]=='ps': return response('')
            if args[0]=='rm':
                self.assertEqual(args,['rm','--force',cid])
                self.assertEqual(checkpoints[-1]['stage'],'all evidence preserved; exact container retirement pending')
                captures=evidence['captures']
                for required in ('journal','fm-notify-7.service-cat','fm-notify-7.service-show','collector-list','collector-journal','process-roster'):
                    self.assertIn(required,captures)
                return response()
            self.assertEqual(args[:2],['exec',cid])
            cmd=args[2:]
            if cmd[0]=='ps': return response(' PID PPID UID GID STAT COMMAND\n 41 1 1000 1000 S leftover-worker\n',code=1 if mode=='ps' else 0)
            if cmd[0]=='journalctl': return response('synthetic complete manager journal')
            if cmd[:2]==['systemctl','list-units']: return response('fm-notify-7.service loaded failed failed')
            if cmd[:2]==['systemctl','cat']:
                return response('# /etc/systemd/system/'+cmd[2]+'\n[Service]\n# /usr/lib/systemd/system/service.d/fixture.conf\n[Service]\nTimeoutStopFailureMode=abort\n',code=1 if mode=='cat' else 0)
            if cmd[:2]==['systemctl','show']:
                return response('MainPID='+('41' if mode=='live' else '0')+'\nControlPID=0\nTimeoutStopFailureMode=abort\n')
            return response('synthetic manager configuration/version')
        def vm_read(args):
            if args[0]=='cat': return response(boot+'\n')
            if args[0]=='od': return response((PATTERN+'\n').encode().hex())
            if args[0]=='date': return response('1796300000\n')
            if args[0]=='coredumpctl': return response('',1,'No coredumps found.')
            return response('collector unobservable' if mode=='collector' else '')
        def checkpoint(): checkpoints.append(copy.deepcopy(evidence))
        if mode in ('wrong_run','wrong_container','image','cat','live','ps'):
            with self.assertRaises(AssertionError): retire(report,raw,vm_read,DECISION,evidence,checkpoint)
            self.assertFalse(any(c[0]=='rm' for c in calls))
        else:
            retire(report,raw,vm_read,DECISION,evidence,checkpoint)
            self.assertEqual([c for c in calls if c[0] in ('rm','run','rmi','volume','stop','kill')],[['rm','--force',cid]])
            self.assertEqual(evidence['label'],LABEL)
            self.assertFalse(evidence['acceptance_evidence'])
            self.assertFalse(evidence['core_outcome_verified'])
            self.assertTrue(evidence['retirement_complete'])
            self.assertIn('leftover-worker', evidence['captures']['process-roster']['stdout'])
            self.assertNotIn('stored_core',evidence)
        self.assertEqual(report,original)

    def test_cli_routes_modern_retirement_without_legacy_bootstrap(self):
        import importlib.util
        from contextlib import redirect_stdout
        import io
        from pathlib import Path
        import sys
        import tempfile
        from unittest.mock import patch
        driver=Path(__file__).parent/'check-systemd-boundaries.py'
        spec=importlib.util.spec_from_file_location('modern_retire_driver',driver)
        module=importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as folder:
            source=Path(folder)/'report.json'
            source.write_text(json.dumps({'run_id':RUN}))
            original=source.read_bytes()
            def retired(report,raw,read,decision,evidence,checkpoint):
                self.assertEqual(decision,DECISION)
                evidence.update(label=LABEL,retirement_complete=True)
                checkpoint()
            args=[str(driver),'--cleanup',str(source),'--manager','modern','--suite','notify',
                  '--vm-read','wsl','--vm-systemd-pid','17','--retire-modern',DECISION]
            with patch.object(sys,'argv',args), patch.object(module,'warm_up_connection'), \
                 patch('systemd_modern_retirement.retire',side_effect=retired), \
                 patch('systemd_cleanup.cleanup',side_effect=AssertionError('legacy cleanup must not run')), \
                 redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(),0)
            self.assertEqual(source.read_bytes(),original)
            result=json.loads(next(Path(folder).glob('cleanup-*.json')).read_text())
            self.assertEqual(result['status'],'RETIRED')
            self.assertFalse(result['acceptance_evidence'])
            self.assertFalse(list(Path(folder).glob('*.tmp')))

    def test_exact_resource_retirement_preserves_evidence_first(self): self.exercise_fixture()
    def test_unobservable_collector_is_recorded_not_converted_to_privacy_proof(self): self.exercise_fixture('collector')
    def test_identity_capture_and_live_process_failures_preserve_container(self):
        for mode in ('wrong_run','wrong_container','image','cat','live','ps'):
            with self.subTest(mode=mode): self.exercise_fixture(mode)


if __name__ == '__main__': unittest.main()
