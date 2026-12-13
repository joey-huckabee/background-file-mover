"""Temporary fixtures and mocked managers only; no host-unit installation."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from types import SimpleNamespace as R
import unittest

from systemd_stop_timeout import manager_major, install, timeout_evidence, noncrash_observation, CONTENT, NAME
ROOT = Path(__file__).resolve().parents[1]


class StopTimeout(unittest.TestCase):
    def test_running_version_is_strict_and_threshold_is_246(self):
        for v in (228,245,246,262):self.assertEqual(manager_major(f'Version={v}\n'),v)
        self.assertEqual(manager_major('Version=262~rc2\n'),262)
        for text in ('','262','Version=0','Version=0262','Version=9999999','Version=262\nVersion=228\n','Version=unknown','Version=262\r\n'):
            with self.subTest(text=text),self.assertRaises(ValueError):manager_major(text)

    def fake_install(self, version, effective='terminate'):
        calls=[]; records={}
        def host(command,**kwargs):calls.append(command);return R(stdout='',stderr='',returncode=0)
        def ctl(command):
            calls.append('systemctl '+command)
            if command=='show --property=Version':return R(stdout=f'Version={version}\n')
            if command.startswith('cat '):return R(stdout='[Service]\n# vendor service.d/10-timeout-abort.conf preserved\n')
            if '--property=TimeoutStopFailureMode' in command:return R(stdout=f'TimeoutStopFailureMode={effective}\n')
            return R(stdout='')
        return host,ctl,calls,records

    def test_228_and_245_stage_nothing_and_246_modern_verify_without_vendor_mutation(self):
        for version in (228,245,246,262):
            host,ctl,calls,records=self.fake_install(version)
            record=install(host,ctl,'fm-notify-1.service',records)
            self.assertEqual(record['selected'],version>=246)
            if version<246:
                self.assertTrue(record['verified_absent'])
                self.assertFalse(any('mkdir ' in c for c in calls))
            else:
                self.assertEqual(record['effective'],'terminate')
                self.assertTrue(any(NAME in c and 'cat >' in c for c in calls))
                install(host,ctl,'fm-notify-1.service',records) # reuse must reverify, not overwrite
                self.assertEqual(sum('cat >' in c for c in calls),1)
            self.assertFalse(any('> /usr/lib/' in c or 'rm -- /usr/lib/' in c for c in calls))

    def test_conflicting_site_policy_removes_only_owned_dropin_and_refuses(self):
        host,ctl,calls,records=self.fake_install(262,'abort')
        with self.assertRaisesRegex(RuntimeError,'not terminate'):install(host,ctl,'fm-notify-1.service',records)
        self.assertTrue(records['fm-notify-1.service']['removed_after_refusal'])
        removes=[c for c in calls if 'rm -- ' in c]
        self.assertEqual(len(removes),1)
        self.assertIn('sha256sum',removes[0])
        self.assertTrue(removes[0].endswith('/fm-notify-1.service.d/'+NAME))
        for unit in ('file-mover.service','fm-notify-../x.service','fm-notify-1.service;bad'):
            with self.assertRaises(AssertionError):install(host,ctl,unit,{})

    def test_precedence_fixture_restores_own_policy_and_preserves_vendor_bytes(self):
        import hashlib,re
        from systemd_stop_timeout import precedence_cases
        unit='fm-notify-2.service'
        vendor='/usr/lib/systemd/system/service.d/10-timeout-abort.conf'
        files={vendor:'[Service]\nTimeoutStopFailureMode=abort\n'}
        original=files[vendor]
        records={}
        def host(command,**kwargs):
            write=re.search(r"cat >([^ ]+) <<'(?:POLICY|FIXTURE)'\n(.*?)\n(?:POLICY|FIXTURE)",command,re.S)
            if write:
                self.assertNotIn(write[1],files)
                files[write[1]]=write[2]+'\n'
            remove=re.search(r'rm -- (\S+)$',command)
            if remove:
                path=remove[1]
                self.assertIn(hashlib.sha256(files[path].encode()).hexdigest(),command)
                self.assertNotEqual(path,vendor)
                del files[path]
            return R(stdout='',stderr='',returncode=0)
        def ctl(command):
            if command=='show --property=Version':return R(stdout='Version=262\n')
            if '--property=ActiveState' in command:return R(stdout='ActiveState=inactive\n')
            if command.startswith('cat '):return R(stdout=''.join('# '+p+'\n'+v for p,v in sorted(files.items())))
            if '--property=TimeoutStopFailureMode' in command:
                selected={}
                for path,value in files.items():
                    name=path.rsplit('/',1)[1]
                    rank=(unit+'.d/' in path,3 if path.startswith('/etc/') else 2 if path.startswith('/run/') else 1)
                    if name not in selected or rank>selected[name][0]:selected[name]=(rank,value)
                value=selected[sorted(selected)[-1]][1].strip().split('=')[-1]
                return R(stdout='TimeoutStopFailureMode='+value+'\n')
            return R(stdout='')
        install(host,ctl,unit,records)
        results=precedence_cases(host,ctl,unit,records)
        self.assertEqual(len(results),5)
        self.assertTrue(results[-1]['removed'])
        self.assertEqual(files[vendor],original)
        self.assertEqual(set(files),{vendor,'/etc/systemd/system/'+unit+'.d/'+NAME})
        self.assertEqual(records[unit]['effective'],'terminate')

    def test_staged_bundle_selection_and_symlink_no_overwrite(self):
        with tempfile.TemporaryDirectory() as folder:
            base=Path(folder);bundle=base/'bundle';systemd=bundle/'systemd';systemd.mkdir(parents=True)
            (bundle/'verify.sh').write_text('#!/bin/sh\nexit 0\n')
            for name in ('stage-unit.sh','verify-unit.sh','file-mover.service.in','file-mover.service.d/'+NAME):
                target=systemd/name;target.parent.mkdir(exist_ok=True)
                shutil.copyfile(ROOT/'scripts/bundle'/name,target)
            binaries=base/'bin';binaries.mkdir()
            mock=binaries/'systemctl';mock.write_text('#!/bin/sh\ncase "$*" in "show --property=Version") printf "Version=%s\\n" "$MOCK_VERSION";; *LoadState*) printf "LoadState=%s\\n" "$MOCK_LOAD";; *NeedDaemonReload*) printf "NeedDaemonReload=%s\\n" "$MOCK_RELOAD";; *TimeoutStopFailureMode*) printf "TimeoutStopFailureMode=%s\\n" "$MOCK_POLICY";; cat*) printf "[Service]\\n";; *) exit 1;; esac\n');mock.chmod(0o755)
            env=dict(os.environ,PATH=str(binaries)+':'+os.environ['PATH'],MOCK_POLICY='terminate',MOCK_LOAD='loaded',MOCK_RELOAD='no')
            for version in (228,245,246,262):
                output=base/f'selected-{version}';env['MOCK_VERSION']=str(version)
                run=subprocess.run(['sh',str(systemd/'stage-unit.sh'),str(output)],env=env,capture_output=True,text=True)
                self.assertEqual(run.returncode,0,run.stderr)
                self.assertEqual((output/'file-mover.service.d'/NAME).exists(),version>=246)
                self.assertTrue((output/'SHA256SUMS').is_file())
                again=subprocess.run(['sh',str(systemd/'stage-unit.sh'),str(output)],env=env,capture_output=True)
                self.assertNotEqual(again.returncode,0)
                check=subprocess.run(['sh',str(systemd/'verify-unit.sh'),'file-mover.service'],env=env,capture_output=True)
                self.assertEqual(check.returncode,0)
            for version in ('228','262'):
                for variable,value,message in (('MOCK_LOAD','not-found','LoadState=loaded'),
                                               ('MOCK_LOAD','error','LoadState=loaded'),
                                               ('MOCK_RELOAD','yes','daemon-reload'),
                                               ('MOCK_RELOAD','','daemon-reload')):
                    refused=dict(env,MOCK_VERSION=version)
                    refused[variable]=value
                    result=subprocess.run(['sh',str(systemd/'verify-unit.sh'),'file-mover.service'],env=refused,capture_output=True,text=True)
                    self.assertNotEqual(result.returncode,0)
                    self.assertIn(message,result.stderr)
            missing=subprocess.run(['sh',str(systemd/'stage-unit.sh'),str(base/'missing'/'new')],env=env,capture_output=True,text=True)
            self.assertNotEqual(missing.returncode,0)
            self.assertIn('Missing parent directory',missing.stderr)
            for version in ('garbage','0','1234567'):
                result=subprocess.run(['sh',str(systemd/'verify-unit.sh'),'file-mover.service'],env=dict(env,MOCK_VERSION=version),capture_output=True,text=True)
                self.assertNotEqual(result.returncode,0)
                self.assertIn('Refused:',result.stderr)
            env['MOCK_POLICY']='abort'
            self.assertNotEqual(subprocess.run(['sh',str(systemd/'verify-unit.sh'),'file-mover.service'],env=env,capture_output=True).returncode,0)
            alias=base/'alias';alias.symlink_to(base/'selected-262',target_is_directory=True)
            self.assertNotEqual(subprocess.run(['sh',str(systemd/'stage-unit.sh'),str(alias/'new')],env=env,capture_output=True).returncode,0)

    def journal(self,mode):
        unit='fm-notify-1.service'
        def row(t,m):return f'[{t:.3f}] host systemd[1]: {unit}: {m}'
        rows=[row(1,'Forked /tmp/debug as 41'),row(2,'Got notification message from PID 41 (READY=1, STATUS=Ready)')]
        if mode=='manager':
            rows += [row(3,'Killing process 41 (debug) with signal SIGTERM.'),
                     f'[3.005] host {unit}[41]: file-mover: lab_signal_received pid=41 signal=SIGTERM sequence=1']
        status='Stopping after service failure' if mode=='error' else 'Stopping'
        rows += [row(3.01,f'Got notification message from PID 41 (STOPPING=1, STATUS={status})'),
                 row(11.02,"State 'stop-sigterm' timed out. Skipping SIGKILL."),
                 row(11.03,'Killing process 41 (debug) with signal SIGTERM.'),
                 f'[11.035] host {unit}[41]: file-mover: lab_signal_received pid=41 signal=SIGTERM sequence={2 if mode == "manager" else 1}',
                 row(11.04,'Changed stop-sigterm -> final-sigterm'),
                 row(19.05,"State 'final-sigterm' timed out. Skipping SIGKILL."),
                 row(19.06,"Failed with result 'timeout'.")]
        return '\n'.join(rows)

    def test_both_timer_intervals_and_signal_counts_for_each_stop_origin(self):
        for mode in ('manager','operator','error'):
            text=self.journal(mode)
            record=timeout_evidence(text,'fm-notify-1.service','41',mode,8)
            self.assertGreaterEqual(record['second_seconds'],8)
            # Real 228 journal has no per-process SIGTERM-send lines.
            legacy='\n'.join(line for line in text.splitlines() if 'Killing process' not in line)
            self.assertEqual(len(timeout_evidence(legacy,'fm-notify-1.service','41',mode,8)['signal_receipts']),2 if mode=='manager' else 1)
            for bad in (text.replace('lab_signal_received','missing_receipt'),
                        text.replace('received pid=41','received pid=99'),
                        text.replace('sequence=1','sequence=3'),
                        text+'\n'+text.splitlines()[-5],
                        text.replace('19.060','15.060'),text.replace('signal SIGTERM.','signal SIGABRT.',1),text.replace('as 41','as 99'),text.replace('STOPPING=1','STATUS=Only')):
                with self.subTest(mode=mode),self.assertRaises(AssertionError):timeout_evidence(bad,'fm-notify-1.service','41',mode,8)

    def test_noncrash_observation_keeps_collector_policy_unqualified_and_fails_closed(self):
        def read(args):
            if args==['cat','/proc/sys/kernel/random/boot_id']:return R(returncode=0,stdout='a'*32,stderr='')
            if args==['date','+%s']:return R(returncode=0,stdout='100',stderr='')
            if args[0].startswith('mover-'):return R(returncode=0,stdout='empty\n',stderr='')
            if args[0]=='coredumpctl':return R(returncode=1,stdout='',stderr='No coredumps found.\n')
            return R(returncode=0,stdout='',stderr='')
        before=noncrash_observation(read);after=noncrash_observation(read,before)
        self.assertIn('unqualified',after['scope'])
        def record(args):return R(returncode=0,stdout='{"COREDUMP_PID":41}',stderr='') if args[0]=='journalctl' else read(args)
        with self.assertRaises(AssertionError):noncrash_observation(record,before)
        def unavailable(args):return R(returncode=1,stdout='',stderr='unavailable') if args[0]=='journalctl' else read(args)
        with self.assertRaises(RuntimeError):noncrash_observation(unavailable,before)

if __name__=='__main__': unittest.main()
