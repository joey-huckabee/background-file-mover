import importlib.util
import json
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('delivery_timings',
                                             Path(__file__).with_name('analyze-delivery-timings.py'))
timing = importlib.util.module_from_spec(spec)
spec.loader.exec_module(timing)


def rows():
    result = []
    for stage in sorted(timing.REQUIRED | {'allocation_prepare_ipc', 'allocation_receipt_ipc',
                                          'allocation_prepare_owner', 'allocation_receipt_owner'}):
        result.append(dict(version=1, pid=100, row=len(result), role='worker_or_coordinator',
                           stage=stage, job=1, file=0, allocation=1,
                           started_unix_us=10000, elapsed_us=200))
    for stage, timestamp in [('directory_allocation_prepare_before_commit', 10000),
                             ('directory_allocation_prepare_after_commit', 14000)]:
        result.append(dict(version=1, pid=100, row=len(result), role='sqlite_owner',
                           stage=stage, job=0, file=-1, allocation=0,
                           started_unix_us=timestamp, elapsed_us=None))
    return result


def capture(values):
    return '\n'.join('DELIVERY_PHASE sample=0 ' + json.dumps(v) for v in values)


class DeliveryTimings(unittest.TestCase):
    def test_commit_bracket_and_spans_are_separate(self):
        result = timing.analyze(capture(rows()), 1)[0]
        self.assertEqual(result['sqlite_commit_checkpoint_brackets']
                         ['directory_allocation_prepare']['total_ms'], 4)
        self.assertTrue(result['overlapping_spans_not_a_sum_of_job_latency'])

    def test_missing_duplicate_or_capped_rows_refuse(self):
        base = rows()
        for bad in [base[1:], base + [base[0]], base[:-1]]:
            with self.assertRaises(ValueError):
                timing.analyze(capture(bad), 1)
        base[0]['stage'] = 'profile_cap'
        with self.assertRaisesRegex(ValueError, 'capped'):
            timing.analyze(capture(base), 1)

    def test_unknown_schema_unsafe_label_and_missing_phase_refuse(self):
        for change in [lambda r: r.update(secret='CANARY'),
                       lambda r: r.update(stage='/private/CANARY'),
                       lambda r: r.update(stage='unknown')]:
            base = rows()
            change(base[0])
            with self.assertRaises(ValueError):
                timing.analyze(capture(base), 1)

    def test_chain_profile_counts_combined_attach_commits(self):
        base = rows()
        mapping = {'allocation_prepare_ipc': 'chain_prepare_ipc',
                   'allocation_prepare_owner': 'chain_prepare_owner',
                   'allocation_receipt_ipc': 'chain_receipt_ipc',
                   'allocation_receipt_owner': 'chain_receipt_buffer',
                   'directory_allocation_prepare_before_commit': 'destination_chain_prepare_before_commit',
                   'directory_allocation_prepare_after_commit': 'destination_chain_prepare_after_commit'}
        for r in base:
            r['stage'] = mapping.get(r['stage'], r['stage'])
        result = timing.analyze(capture(base), 1)[0]
        self.assertEqual(result['allocation_protocol'], 'chain')
        self.assertEqual(result['bracketed_commits'], 1)
        self.assertTrue(result['brackets_include_normal_attach'])

    def test_post202_window_clips_spans_and_is_required_by_cli(self):
        text = capture(rows()) + ('\nDELIVERY_WINDOW sample=0 began_unix_us=9900 '
                                  'accepted_unix_us=10100 committed_unix_us=10500')
        result = timing.analyze(text, 1, require_windows=True)[0]
        self.assertEqual(result['span_overlap_with_post202_window_ms']['payload_copy'], 0.1)
        with self.assertRaisesRegex(ValueError, 'windows'):
            timing.analyze(capture(rows()), 1, require_windows=True)

    def test_reversed_clock_and_missing_sample_refuse(self):
        base = rows()
        base[-1]['started_unix_us'] = 1
        with self.assertRaisesRegex(ValueError, 'reversed'):
            timing.analyze(capture(base), 1)
        with self.assertRaisesRegex(ValueError, 'samples'):
            timing.analyze(capture(rows()), 3)


if __name__ == '__main__':
    unittest.main()
