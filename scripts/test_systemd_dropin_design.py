"""Portable lexical design regression, NOT a systemd-manager acceptance test.

Only temporary fixture files are created by these tests. The separate bundle
now ships the reviewed drop-in; these lexical tests are not manager evidence.
The real-manager effective-property cases run through systemd_stop_timeout.py.
"""
import configparser
from pathlib import Path
import re
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DropInDesign(unittest.TestCase):
    def test_type_wide_vendor_abort_precedes_proposed_unit_dropin(self):
        design=(ROOT/'docs/SYSTEMD-INTEGRATION-DESIGN.md').read_text()
        names=set(re.findall(r'scripts/bundle/file-mover\.service\.d/([A-Za-z0-9.-]+\.conf)',design))
        self.assertEqual(names,{'99-file-mover-stop-timeout.conf'})
        name=next(iter(names))
        with tempfile.TemporaryDirectory() as folder:
            base=Path(folder)
            vendor=base/'usr/lib/systemd/system/service.d/10-timeout-abort.conf'
            own=base/'etc/systemd/system/file-mover.service.d'/name
            for path,value in ((vendor,'abort'),(own,'terminate')):
                path.parent.mkdir(parents=True,exist_ok=True)
                path.write_text('[Service]\nTimeoutStopFailureMode='+value+'\n')
            def lexical_value(paths):
                # Two DISTINCT basenames: model only the documented global
                # lexical rule, not systemd specificity/masking or live policy.
                merged=configparser.ConfigParser()
                merged.read([str(p) for p in sorted(paths,key=lambda p:p.name)])
                return merged['Service']['TimeoutStopFailureMode']
            self.assertGreater(own.name,vendor.name)
            self.assertEqual(lexical_value([own,vendor]),'terminate')
            old=own.with_name('10-stop-timeout.conf');old.write_text(own.read_text())
            self.assertEqual(lexical_value([vendor,old]),'abort') # original review counterexample
            later=own.with_name('99-zz-site-policy.conf')
            later.write_text(vendor.read_text())
            self.assertEqual(lexical_value([vendor,own,later]),'abort') # still requires effective-property refusal


if __name__=='__main__': unittest.main()
