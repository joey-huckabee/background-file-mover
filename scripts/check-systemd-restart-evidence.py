"""Read-only recheck of stricter RestartSec assertions against saved manager runs.

No manager commands, report modification, or new qualification evidence.
"""

from gate_python_mode import require_assertions
require_assertions()
import argparse
import hashlib
import json
from pathlib import Path
from systemd_acceptance import startup_error_restarts


def recheck(path):
    original=path.read_bytes()
    report=json.loads(original)
    assert report['manager_profile'] in ('228','modern'), 'unsupported manager report'
    assert report['status'].startswith('PARTIAL:'), 'expected completed successful partial run'
    cases=[c for c in report['cases'] if c['case']=='pre-ready']
    assert cases and all(c['passed'] for c in cases), 'no successful pre-ready cases'
    checks=[]
    for case in cases:
        name=case['journal_file']
        assert Path(name).name == name, 'journal must be in report directory'
        unit=name.removesuffix('.journal')
        journal=(path.parent/name).read_bytes()
        proof=startup_error_restarts(journal.decode('utf-8'),unit)
        assert proof['pids'] == case['pre_ready_error_restart']['pids'], 'saved invocation identity mismatch'
        checks.append(dict(profile=case['profile'],production=case['production'],unit=unit,
                           journal_sha256=hashlib.sha256(journal).hexdigest(),
                           restart_intervals=proof['restart_intervals']))
    assert path.read_bytes()==original, 'report changed during read-only recheck'
    return dict(report=str(path),report_sha256=hashlib.sha256(original).hexdigest(),checks=checks,
                label='offline RestartSec assertion recheck; no new manager run or qualification evidence')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('reports',nargs='+',type=Path,metavar='REPORT_JSON')
    args=parser.parse_args()
    print(json.dumps([recheck(p) for p in args.reports],indent=2))
