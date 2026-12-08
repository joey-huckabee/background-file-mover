"""Offline evidence-recheck fixtures, never manager qualification."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('restart_recheck',Path(__file__).with_name('check-systemd-restart-evidence.py'))
module=importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class Recheck(unittest.TestCase):
    def exercise(self,delay):
        unit='fm-notify-0.service'
        def invocation(pid,start,exit):
            return (f'[{start}] host systemd[1]: {unit}: Forked /tmp/app as {pid}\n'
                    f'[{start+.1}] host systemd[1]: {unit}: Got notification message from PID {pid}: STOPPING=1, STATUS=Stopping after service failure\n'
                    f'[{exit}] host systemd[1]: {unit}: Main process exited, code=exited, status=1/FAILURE\n')
        with tempfile.TemporaryDirectory() as folder:
            base=Path(folder);path=base/'report.json'
            name=unit+'.journal'
            (base/name).write_text(invocation(41,1,3)+invocation(42,3+delay,4+delay))
            report=dict(manager_profile='modern',status='PARTIAL: watchdog abort and large-history unqualified',
                        cases=[dict(case='pre-ready',passed=True,profile='debug',production=False,
                                    journal_file=name,pre_ready_error_restart={'pids':['41','42']})])
            path.write_text(json.dumps(report))
            original=path.read_bytes()
            result=module.recheck(path)
            self.assertEqual(path.read_bytes(),original)
            self.assertAlmostEqual(result['checks'][0]['restart_intervals'][0]['seconds'],delay)
            self.assertFalse(any(p.name not in ('report.json',name) for p in base.iterdir()))

    def test_saved_journal_can_strengthen_assertion_without_new_manager_run(self):self.exercise(5.1)

    def test_notification_spacing_cannot_hide_too_fast_exit_to_fork(self):
        with self.assertRaisesRegex(AssertionError,'exit-to-fork'):self.exercise(4)


if __name__=='__main__':unittest.main()
