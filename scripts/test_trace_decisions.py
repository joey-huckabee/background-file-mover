"""Original decision membership survives implementation/status changes."""
from pathlib import Path
import unittest
from check_trace_decisions import check

ROOT = Path(__file__).resolve().parents[1]


class DecisionHistory(unittest.TestCase):
    def test_implemented_backlog_keeps_original_cohort(self):
        trace=(ROOT/'docs/TRACE-L2.md').read_text()
        sheet=(ROOT/'docs/TRACE-DECISIONS.md').read_text()
        self.assertEqual(check(trace,sheet),[])
        for status in ('Inspection','Partly tested','Tested'):
            rows=trace.splitlines()
            for i,row in enumerate(rows):
                if row.startswith('| L2-CTL-019 |'):
                    cells=row.split('|')
                    cells[2]=' '+status+' '
                    rows[i]='|'.join(cells)
            self.assertEqual(check('\n'.join(rows),sheet),[])

    def test_missing_dated_membership_is_not_silently_accepted(self):
        trace=(ROOT/'docs/TRACE-L2.md').read_text()
        sheet=(ROOT/'docs/TRACE-DECISIONS.md').read_text()
        rows=trace.splitlines()
        for i,row in enumerate(rows):
            if row.startswith('| L2-CTL-019 |'):
                rows[i]=row.replace('**Backlog (approved 2026-11-22), D12:**','removed marker')
        self.assertTrue(check('\n'.join(rows),sheet))

if __name__=='__main__':unittest.main()
