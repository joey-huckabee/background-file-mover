"""Synthetic interrupted-fixture cleanup checks; no Podman or VM access."""
import copy
import hashlib
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest

from systemd_core import APPROVAL, PATTERN
from systemd_cleanup import HELPERS, ROOT
from systemd_interrupted_cleanup import cleanup, validate_progress, RUN, CONTAINER, IMAGE, OWNER, LABEL


class Interrupted(unittest.TestCase):
    def exercise(self,mode='ok'):
        rows=[dict(case='load',profile='debug',production=False,passed=True)]
        original=copy.deepcopy(rows)
        evidence, calls, snapshots={}, [], []
        journal_count=0
        def result(value='',code=0): return SimpleNamespace(stdout=value,stderr='',returncode=code)
        def raw(args,**kwargs):
            nonlocal journal_count
            calls.append(args)
            if args[0]=='inspect':
                actual=dict(Id=CONTAINER,Image='b'*64 if mode=='image' else IMAGE,
                    State=dict(Running=True,StartedAt=('2026-12-01T07:47:42.464357155-06:00' if mode=='offset' else '2026-12-01T14:47:42.464357155Z' if mode=='restart' else '2026-12-01T13:47:42.464357155Z')),
                    Config=dict(Env=['FILE_MOVER_CGROUP_OWNER='+('c'*32 if mode=='owner' else OWNER)]))
                return result(json.dumps([actual]))
            if args[:2]==['image','inspect']:
                return result(json.dumps([dict(Id=IMAGE,Config={'Cmd':['/usr/local/libexec/boot-228-approved.sh']})]))
            if args[0]=='logs': return result('FILE_MOVER_OWNED_CGROUP=file-mover-owned-'+OWNER+'\n')
            if args[0]=='exec':
                self.assertEqual(args[:3],['exec',CONTAINER,'/usr/local/libexec/enter-228.sh'])
                cmd=args[3:]
                if cmd==['cat','/run/fm-owned-cgroup-name']: return result('file-mover-owned-'+OWNER+'\n')
                if cmd[0]=='sha256sum':
                    name=Path(cmd[1]).name
                    digest=hashlib.sha256((ROOT/'scripts/systemd'/name).read_bytes()).hexdigest()
                    return result(('d'*64 if mode=='helper' else digest)+'  '+cmd[1])
                if cmd[0]=='journalctl':
                    journal_count+=1
                    text='[1.0] host systemd[1]: fm-notify-0.service: Main process exited, code=exited, status=0/SUCCESS\n'
                    if mode=='abort' or (mode=='late_abort' and journal_count==2):
                        text+='[2.0] host systemd[1]: Main process exited, code=killed, status=6/ABRT\n'
                    return result(text)
                if cmd[0]=='cat': return result('foreign' if mode=='unit' else 'synthetic unit\n')
                if cmd[0]=='systemctl': return result('MainPID=0\nResult=success\n')
                self.fail('unexpected exec: '+repr(cmd))
            if args[0]=='rm':
                self.assertEqual(args,['rm','--force',CONTAINER])
                self.assertEqual(snapshots[-1]['stage'],'identity and live evidence preserved; exact owned teardown pending')
                self.assertIn('manager-journal-recheck', evidence['captures'])
                return result()
            if args[0]=='run':
                self.assertTrue(evidence['owned_container_removed'])
                self.assertIn(IMAGE,args)
                if '/usr/local/libexec/cleanup-228.sh' in args:
                    self.assertEqual(args[-1],OWNER)
                    return result('owned subtree released')
                return result('0::/\n')
            if args[0]=='ps': return result('')
            self.fail('unexpected mutation: '+repr(args))
        def read(args):
            return result((PATTERN+'\n').encode().hex() if args[0]=='od' else 'e'*32+'\n')
        with tempfile.TemporaryDirectory() as root:
            directory=Path(root)/RUN; directory.mkdir()
            (directory/'fm-notify-0.service').write_text('synthetic unit\n')
            if mode=='report': (directory/'report.json').write_text('{}')
            if mode in ('image','owner','helper','unit','abort','late_abort','report','restart'):
                with self.assertRaises(AssertionError):
                    cleanup(directory,rows,raw,read,APPROVAL,evidence,lambda:snapshots.append(copy.deepcopy(evidence)))
                self.assertFalse(any(a[0] in ('rm','run') for a in calls))
            else:
                cleanup(directory,rows,raw,read,APPROVAL,evidence,lambda:snapshots.append(copy.deepcopy(evidence)))
                self.assertEqual([a for a in calls if a[0]=='rm'],[['rm','--force',CONTAINER]])
                self.assertEqual(len([a for a in calls if a[0]=='run']),2)
                self.assertEqual(evidence['label'],LABEL)
                self.assertFalse(evidence['acceptance_evidence'])
                self.assertFalse(evidence['startup_manifest_available'])
                self.assertTrue(evidence['cleanup_complete'])
                self.assertNotIn('stored_core',evidence)
            self.assertEqual(rows,original)

    def test_owned_cleanup_releases_only_exact_container_and_nonce_subtree(self): self.exercise()
    def test_timezone_offset_is_the_same_supplied_start_time(self): self.exercise('offset')
    def test_identity_unit_helper_or_crash_mismatch_preserves_every_resource(self):
        for mode in ('image','owner','helper','unit','abort','late_abort','report','restart'):
            with self.subTest(mode=mode): self.exercise(mode)
    def test_progress_rejects_other_runs_abort_cases_and_duplicates(self):
        with tempfile.TemporaryDirectory() as folder:
            directory=Path(folder)/RUN; directory.mkdir()
            good=dict(case='load',profile='debug',production=False)
            for rows in ([],[dict(good,case='incomplete-stop')],[good,good],[dict(good,unexpected_abort_journal='abort')]):
                with self.assertRaises(AssertionError): validate_progress(directory,rows)
            with self.assertRaises(AssertionError): validate_progress(Path(folder),[good])

    def test_cli_recovery_does_not_invent_report_or_modify_progress(self):
        import importlib.util
        import io
        import sys
        from contextlib import redirect_stdout
        from unittest.mock import patch
        driver=Path(__file__).parent/'check-systemd-boundaries.py'
        spec=importlib.util.spec_from_file_location('interrupted_driver',driver)
        module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as folder:
            directory=Path(folder)/RUN;directory.mkdir()
            source=directory/'cases-progress.json';source.write_text('[{"case":"load"}]')
            original=source.read_bytes()
            def cleaned(path,rows,raw,read,approved,evidence,checkpoint):
                self.assertEqual(path,directory)
                self.assertEqual(approved,APPROVAL)
                evidence.update(label=LABEL,cleanup_complete=True)
                checkpoint()
            argv=[str(driver),'--cleanup-interrupted',str(directory),'--manager','228','--suite','notify',
                  '--allow-host-cgroup-bootstrap','--vm-read','wsl','--approved-lab-core-collector',APPROVAL]
            with patch.object(sys,'argv',argv),patch.object(module,'warm_up_connection'), \
                 patch('systemd_interrupted_cleanup.cleanup',side_effect=cleaned), \
                 patch('systemd_cleanup.cleanup',side_effect=AssertionError('ordinary report cleanup not allowed')), \
                 redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(),0)
            self.assertEqual(source.read_bytes(),original)
            self.assertFalse((directory/'report.json').exists())
            ledger=json.loads(next(directory.glob('cleanup-*.json')).read_text())
            self.assertEqual(ledger['status'],'CLEANED')
            self.assertFalse(ledger['acceptance_evidence'])


if __name__=='__main__': unittest.main()
