"""Portable checks of diagnostic bounds; no manager/qualification claim."""
import os
import subprocess
from types import SimpleNamespace
import unittest
from systemd_startup_probe import StartupProbe, proc_command, MAX_BYTES, MAX_SAMPLES


class Probe(unittest.TestCase):
    def test_interval_total_output_and_checkpoint_bounds(self):
        now=[0]; calls=[]; saved=[]; result={}
        def host(command, **options):
            self.assertEqual(options, dict(check=False,timeout=3))
            calls.append(command)
            return SimpleNamespace(returncode=0,stdout='x'*(MAX_BYTES+5),stderr='e'*2048)
        probe=StartupProbe(result,host,'large-history-startup',lambda:saved.append(True),clock=lambda:now[0])
        props=dict(MainPID='41',ActiveState='activating')
        probe.observe(dict(MainPID='0'))
        self.assertEqual(calls,[])
        probe.observe(props)
        probe.observe(props)
        self.assertEqual(len(calls),1)
        for i in range(1,MAX_SAMPLES+10):
            now[0]=i*30
            probe.observe(props)
        samples=result['startup_proc_observations'][0]['samples']
        self.assertEqual(len(samples),MAX_SAMPLES)
        self.assertEqual(len(saved),MAX_SAMPLES)
        self.assertTrue(all(len(s['stdout'])==MAX_BYTES and len(s['stderr'])==1024 for s in samples))
        self.assertTrue(all(s['output_at_limit'] for s in samples))
        self.assertNotIn('passed',probe.record)

    def test_permission_failure_and_timeout_are_diagnostics_not_phase_evidence(self):
        def denied(*a,**kw):
            return SimpleNamespace(returncode=0,stdout='Permission denied',stderr='')
        for host in (denied,lambda *a,**kw: (_ for _ in ()).throw(TimeoutError())):
            result={};probe=StartupProbe(result,host,'startup')
            probe.observe(dict(MainPID='41'))
            self.assertEqual(len(probe.record['samples']),1)
            self.assertNotIn('phase',probe.record['samples'][0])
        self.assertEqual(probe.record['samples'][0]['capture_error'],'TimeoutError')

    def test_proc_command_is_bounded_and_excludes_secret_sources(self):
        for bad in ('0','-1','41; touch /tmp/unwanted','../1',''):
            with self.assertRaises(AssertionError):proc_command(bad)
        command=proc_command(str(os.getpid()))
        for forbidden in ('cmdline','environ','/mem','kill ','ptrace'):
            self.assertNotIn(forbidden,command)
        response=subprocess.run(['sh','-c',command],stdin=subprocess.DEVNULL,
                                capture_output=True,text=True,timeout=3)
        self.assertEqual(response.returncode,0)
        self.assertLessEqual(len(response.stdout.encode()),MAX_BYTES)
        self.assertIn('main_pid='+str(os.getpid()),response.stdout)
        self.assertIn('/stat',response.stdout)


if __name__=='__main__':unittest.main()
