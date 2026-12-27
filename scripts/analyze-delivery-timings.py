#!/usr/bin/env python3
"""Summarize qualification DELIVERY_PHASE rows; never qualification by itself."""

from gate_python_mode import require_assertions
require_assertions()
import argparse
import collections
import json
from pathlib import Path
import re

FIELDS = {'version', 'pid', 'row', 'role', 'stage', 'job', 'file', 'allocation',
          'started_unix_us', 'elapsed_us'}
REQUIRED = {'allocation_create',
            'allocation_object_sync', 'allocation_parent_sync', 'allocation_root_sync',
            'payload_copy', 'payload_verify', 'payload_publication', 'manifest_allocate',
            'manifest_publication', 'manifest_commit_owner', 'allocation_transfer_attach'}


def analyze(text, expected_samples=None, require_windows=False):
    windows = {}
    samples = collections.defaultdict(list)
    for line in text.splitlines():
        window = re.search(r'DELIVERY_WINDOW sample=(\d+) began_unix_us=(\d+) '
                           r'accepted_unix_us=(\d+) committed_unix_us=(\d+)$', line)
        if window:
            sample, began, accepted, committed = map(int, window.groups())
            if sample in windows or not 0 < began <= accepted <= committed:
                raise ValueError('duplicate/reversed profile window')
            windows[sample] = (accepted, committed)
            continue
        marker = re.search(r'DELIVERY_PHASE sample=(\d+) (\{.*\})$', line)
        if not marker:
            if 'DELIVERY_PHASE' in line:
                raise ValueError('malformed phase capture')
            continue
        try:
            row = json.loads(marker[2])
        except ValueError as error:
            raise ValueError('invalid phase JSON') from error
        if not isinstance(row, dict) or set(row) != FIELDS or type(row['version']) is not int or row['version'] != 1:
            raise ValueError('unknown phase schema')
        if not isinstance(row['stage'], str) or not re.fullmatch('[a-z_]{1,80}', row['stage']):
            raise ValueError('unsafe phase label')
        if row['stage'] == 'profile_cap':
            raise ValueError('capped phase capture')
        if row['role'] not in ('sqlite_owner', 'worker_or_coordinator'):
            raise ValueError('unknown phase role')
        for field in ('pid', 'row', 'job', 'file', 'allocation', 'started_unix_us'):
            if type(row[field]) is not int:
                raise ValueError('invalid phase integer')
        if row['pid'] <= 0 or row['row'] < 0 or row['started_unix_us'] <= 0:
            raise ValueError('invalid phase identity/time')
        if row['elapsed_us'] is not None and (
                type(row['elapsed_us']) is not int or row['elapsed_us'] < 0):
            raise ValueError('invalid elapsed duration')
        samples[int(marker[1])].append(row)
    if not samples or (expected_samples is not None and
                       set(samples) != set(range(expected_samples))):
        raise ValueError('missing profile samples')
    if require_windows and set(windows) != set(samples):
        raise ValueError('missing profile windows')
    result = {}
    for sample, rows in sorted(samples.items()):
        names = {r['stage'] for r in rows if r['elapsed_us'] is not None}
        chained = 'chain_prepare_owner' in names
        extra = ({'chain_prepare_ipc', 'chain_prepare_owner', 'chain_receipt_ipc', 'chain_receipt_buffer'}
                 if chained else {'allocation_prepare_ipc', 'allocation_prepare_owner',
                                  'allocation_receipt_ipc', 'allocation_receipt_owner'})
        if not (REQUIRED | extra).issubset(names):
            raise ValueError('required profile phase missing')
        by_pid = collections.defaultdict(list)
        for row in rows:
            by_pid[row['pid']].append(row)
        stages = collections.defaultdict(list)
        clipped = collections.defaultdict(int)
        commits = collections.defaultdict(list)
        for process in by_pid.values():
            process.sort(key=lambda r: r['row'])
            if [r['row'] for r in process] != list(range(len(process))):
                raise ValueError('lost/duplicate phase datagrams')
            pending = {}
            for row in process:
                if row['elapsed_us'] is not None:
                    stages[row['stage']].append(row['elapsed_us'])
                    if sample in windows:
                        accepted, committed = windows[sample]
                        begin = row['started_unix_us']
                        clipped[row['stage']] += max(0, min(begin + row['elapsed_us'], committed)
                                                    - max(begin, accepted))
                elif row['role'] == 'sqlite_owner':
                    stage = row['stage']
                    if stage.endswith('_before_commit'):
                        key = stage.removesuffix('_before_commit')
                        if key in pending:
                            raise ValueError('duplicate commit start')
                        pending[key] = row['started_unix_us']
                    elif stage.endswith('_after_commit'):
                        key = stage.removesuffix('_after_commit')
                        began = pending.pop(key, None)
                        if began is None or row['started_unix_us'] < began:
                            raise ValueError('missing/reversed commit bracket')
                        commits[key].append(row['started_unix_us'] - began)
            if pending:
                raise ValueError('incomplete commit bracket')
        if not commits:
            raise ValueError('no SQLite COMMIT checkpoint brackets')
        prepare_ipc = 'chain_prepare_ipc' if chained else 'allocation_prepare_ipc'
        prepare_owner = 'chain_prepare_owner' if chained else 'allocation_prepare_owner'
        receipt_ipc = 'chain_receipt_ipc' if chained else 'allocation_receipt_ipc'
        receipt_owner = 'chain_receipt_buffer' if chained else 'allocation_receipt_owner'
        for ipc, owner in [(prepare_ipc, prepare_owner), (receipt_ipc, receipt_owner)]:
            if len(stages[ipc]) != len(stages[owner]):
                raise ValueError('IPC/owner scope counts differ; incomplete profile')
        stats = lambda values: {'count': len(values), 'total_ms': round(sum(values) / 1000, 3),
                                'max_ms': round(max(values) / 1000, 3)}
        durations = {k: stats(v) for k, v in sorted(stages.items())}
        result[sample] = {
            'rows': len(rows), 'processes': len(by_pid),
            'overlapping_spans_not_a_sum_of_job_latency': True,
            'allocation_protocol': 'chain' if chained else 'per_object',
            'bracketed_commits': sum(map(len, commits.values())),
            'brackets_include_normal_attach': chained,
            'stages': durations,
            'span_overlap_with_post202_window_ms': {k: round(v / 1000, 3)
                                                   for k, v in sorted(clipped.items())},
            'sqlite_commit_checkpoint_brackets': {k: stats(v) for k, v in sorted(commits.items())},
            'prepare_ipc_minus_owner_ms': round(
                sum(stages[prepare_ipc]) / 1000 -
                sum(stages[prepare_owner]) / 1000, 3),
            'receipt_ipc_minus_owner_ms': round(
                sum(stages[receipt_ipc]) / 1000 -
                sum(stages[receipt_owner]) / 1000, 3),
        }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('capture', type=Path)
    parser.add_argument('--samples', type=int, default=3)
    args = parser.parse_args()
    if args.capture.stat().st_size > 8 * 1024 * 1024:
        raise SystemExit('capture exceeds 8 MiB bound')
    print(json.dumps(analyze(args.capture.read_text(encoding='utf-8'), args.samples, require_windows=True), indent=2))


if __name__ == '__main__':
    main()
