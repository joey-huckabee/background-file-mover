"""Portable tests only: rendering/evidence parsing and offline synthetic SQL."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

from systemd_acceptance import duration, effective, receipts, render, lifecycle_receipts, receipt_events, startup_timings, require_coverage_complete, PENDING_COVERAGE
from systemd_core import APPROVAL, DECISION, PATTERN, PATTERN_SHA256, host_pids, metadata, policy, proc_pattern, vm_read_command
from systemd_history import checkpoint_gap_bound, identity_digest, parse_http, populate

ROOT = Path(__file__).resolve().parents[1]


class Acceptance(unittest.TestCase):
    def test_common_candidate_preserves_budgets_and_hardening(self):
        unit = render('/tmp/debug', '/tmp/local/c/config.json', '/run/fixture.env')
        self.assertIn('[Service]\nType=notify', unit)
        for line in ('WatchdogSec=120', 'NotifyAccess=main', 'RestartSec=5', 'Restart=on-failure',
                     'StartLimitInterval=300', 'StartLimitBurst=3', 'StartLimitAction=none',
                     'TimeoutStartSec=0', 'LimitCORE=0', 'KillMode=control-group',
                     'SendSIGKILL=no', 'NoNewPrivileges=yes', 'CapabilityBoundingSet=', 'UMask=0077'):
            self.assertIn('\n'+line+'\n', unit)
        self.assertNotIn('StartLimitIntervalSec=', unit)
        self.assertNotIn('ExecStop=', unit)
        comparison = render('/tmp/debug', '/tmp/config', '/run/f.env', canonical=True)
        self.assertIn('[Unit]\nStartLimitIntervalSec=300\nStartLimitBurst=3', comparison)
        self.assertNotIn('StartLimitInterval=', comparison)
        short = render('/tmp/debug', '/tmp/config', '/run/f.env', watchdog=8, stop=8)
        self.assertIn('WatchdogSec=8', short)
        self.assertIn('TimeoutStopSec=8', short)

    def test_effective_properties_require_aliases_to_really_work(self):
        values = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3',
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
        values = dict(Type='notify', NotifyAccess='main', Restart='on-failure', StartLimitBurst='3',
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

    def test_startup_phase_times_require_the_action_main_pid_and_both_phases(self):
        text = ('fm.service[41]: file-mover: lab_startup_timing writer_full_validation_us=123\n'
                'fm.service[41]: file-mover: lab_startup_timing reader_pool_open_us=456\n')
        self.assertEqual(startup_timings(text, 41), {'writer_full_validation': .000123, 'reader_pool_open': .000456})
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

    def test_small_offline_dataset_has_exact_cancelled_claims_and_no_reservations(self):
        with tempfile.TemporaryDirectory(prefix='systemd-test-') as folder:
            path = Path(folder)/'fixture.sqlite'
            with closing(sqlite3.connect(path)) as db, db:
                for name in ('jobs.sql', 'schema.sql', 'claims.sql', 'cancellations.sql'):
                    db.executescript((ROOT/'rust/crates/mover-store/src'/name).read_text(encoding='utf-8'))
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
                self.assertFalse(db.execute('PRAGMA foreign_key_check').fetchall())
            with self.assertRaises(AssertionError):
                populate(path, config, jobs=3, files=2)


if __name__ == '__main__':
    unittest.main()
