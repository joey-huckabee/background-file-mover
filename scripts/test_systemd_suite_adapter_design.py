"""Offline design-contract model only: no controller, journal or unit operations.

Ordinal positions stand in for a cursor-scoped export. Real journal cursors are
opaque; this model is NOT proof that a real capture is complete or loss-free.
"""
from pathlib import Path
import tempfile
import unittest


class SuiteLogContract(unittest.TestCase):
    def export_model(self, path, records, *, complete=True, loss=False, split=False):
        if not complete or loss or split:
            raise AssertionError('incomplete invocation log; absence cannot be credited')
        # Synthetic window (10, 20], unit and actual MainPID, not an old process.
        selected = [r['message'] for r in records
                    if 10 < r['ordinal'] <= 20 and r['unit'] == 'fixture.service'
                    and r['pid'] == 41]
        path.write_bytes(b''.join(line + b'\n' for line in selected))
        return path.read_bytes()

    def record(self, message, *, ordinal=12, pid=41, unit='fixture.service'):
        return dict(message=message, ordinal=ordinal, pid=pid, unit=unit)

    def checked_secret_absence(self, path, needle):
        data = path.read_bytes()
        if not any(line.startswith(b'Ready on native producer ') for line in data.splitlines()):
            raise AssertionError('current invocation readiness witness missing')
        if needle in data:
            raise AssertionError('secret emitted in service output (value withheld)')

    def test_planted_secret_is_preserved_and_caught_in_same_ready_log(self):
        needle = b'SYNTHETIC_PRIVATE_CANARY'
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'service.log'
            output = self.export_model(path, [
                self.record(b'Ready on native producer fixture'),
                self.record(b'wrongly printed ' + needle, ordinal=13),
            ])
            self.assertIn(needle, output)  # no pre-assertion redaction
            with self.assertRaisesRegex(AssertionError, 'secret emitted') as failed:
                self.checked_secret_absence(path, needle)
            self.assertNotIn(needle.decode(), str(failed.exception))

    def test_old_or_other_invocation_readiness_cannot_credit_absence(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'service.log'
            self.export_model(path, [
                self.record(b'Ready on native producer old', ordinal=9),
                self.record(b'Ready on native producer wrong-pid', pid=40),
                self.record(b'Ready on native producer wrong-unit', unit='other.service'),
                self.record(b'Ready on native producer later', ordinal=21),
                self.record(b'current output with no readiness'),
            ])
            with self.assertRaisesRegex(AssertionError, 'readiness witness missing'):
                self.checked_secret_absence(path, b'needle')

    def test_incomplete_rate_limited_or_split_output_never_counts_as_absence(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'service.log'
            for flags in [dict(complete=False), dict(loss=True), dict(split=True)]:
                with self.subTest(flags=flags), self.assertRaisesRegex(AssertionError, 'incomplete'):
                    self.export_model(path, [], **flags)

    def test_failed_start_needs_positive_failure_capture_not_fake_readiness(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'refusal.log'
            data = self.export_model(path, [self.record(b'file-mover: expected startup refusal')])
            self.assertIn(b'expected startup refusal', data)
            self.assertNotIn(b'Ready on', data)  # supplementary, not complete proof
            with self.assertRaisesRegex(AssertionError, 'readiness witness missing'):
                self.checked_secret_absence(path, b'needle')
            # A real adapter additionally needs the nonzero exit + end-cursor
            # ledger, not model inputs/absence alone, before crediting refusal.


if __name__ == '__main__':
    unittest.main()
