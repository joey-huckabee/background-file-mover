"""Portable tests only: rendering/evidence parsing and offline synthetic SQL."""
import hashlib
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

from systemd_acceptance import duration, effective, receipts, render
from systemd_core import host_pids, metadata, policy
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

    def test_identity_framing_matches_all_retained_golden_vectors(self):
        vectors = json.loads((ROOT/'docs/api/request-identity-v1.candidate.vectors.json').read_text())['vectors']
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
        value = policy(pattern, 'systemd-coredump')
        self.assertFalse(value['changed'])
        self.assertEqual(value['approval'], dict(scope='disposable Podman lab VM only',
            approved_by='user', date='2026-12-01', collector=pattern))
        for bad in ('|/tmp/systemd-coredump %c', '| /usr/lib/systemd/systemd-coredump %c',
                    '|/usr/lib/systemd/systemd-coredump-extra %c',
                    '|/usr/lib/systemd/systemd-coredump %P',
                    '|/usr/lib/systemd/systemd-coredump %%c',
                    '|/usr/lib/systemd/systemd-coredump %c\nother'):
            with self.assertRaises(ValueError):
                policy(bad, 'systemd-coredump')
        self.assertNotIn('approval', policy('core'))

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
            with sqlite3.connect(path) as db:
                for name in ('jobs.sql', 'schema.sql', 'claims.sql', 'cancellations.sql'):
                    db.executescript((ROOT/'rust/crates/mover-store/src'/name).read_text())
                db.execute('CREATE TABLE source_enrollment(singleton INTEGER)')
                db.execute('INSERT INTO source_enrollment VALUES(1)')
            config = dict(generator_id='fixture', source_root='/tmp/source', destination_root='/tmp/destination',
                          source_binding={'root_id': 'source'}, destination_binding={'root_id': 'destination'})
            result = populate(path, config, jobs=3, files=2)
            self.assertEqual(result['completed_claims'], 6)
            with sqlite3.connect(path) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM cancellations WHERE state='Cancelled'").fetchone()[0], 3)
                self.assertEqual(db.execute('SELECT count(*) FROM reservations').fetchone()[0], 0)
                self.assertEqual(db.execute('SELECT count(*) FROM claims WHERE done=1').fetchone()[0], 6)
                self.assertFalse(db.execute('PRAGMA foreign_key_check').fetchall())
            with self.assertRaises(AssertionError):
                populate(path, config, jobs=3, files=2)


if __name__ == '__main__':
    unittest.main()
