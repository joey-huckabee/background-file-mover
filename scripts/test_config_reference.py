"""Portable definition/parser/drift checks; runtime Serde controls are Rust tests."""
from pathlib import Path
import unittest
from unittest.mock import patch

import config_reference as reference


class ConfigReferenceTests(unittest.TestCase):
    def test_committed_reference_matches_and_links_exist(self):
        text = reference.generated()
        self.assertEqual(text, reference.OUTPUT.read_text(encoding="utf-8"))
        import re
        for target in re.findall(r'\]\(([^)]+)\)', text):
            self.assertTrue((reference.OUTPUT.parent / target).is_file(), target)

    def test_all_source_reads_use_utf8_and_output_uses_lf(self):
        original = Path.read_text

        def utf8_only(path, *args, **kwargs):
            self.assertEqual(kwargs.get('encoding'), 'utf-8', str(path))
            return original(path, *args, **kwargs)

        with patch.object(Path, 'read_text', utf8_only):
            expected = reference.generated()
        with patch('sys.argv', ['config_reference.py', '--write']), \
                patch.object(Path, 'write_text', autospec=True) as write, \
                patch('builtins.print'):
            reference.main()
        write.assert_called_once_with(reference.OUTPUT, expected, encoding='utf-8', newline='\n')

    def test_definitions_refuse_unknown_duplicate_and_invalid_rows(self):
        for row in [
            '    UNKNOWN SYNTAX',
            '    A: u8 = ("x", 2, 1, 256);',
            '    A: u8 = ("x", 0, 1, 8);',
            '    A: u8 = ("x", 2, 1, 8);\n    B: u8 = ("x", 2, 1, 8);',
        ]:
            with self.subTest(row=row), self.assertRaises(AssertionError):
                reference.numbers('options! {\n' + row + '\n}')

    def test_changed_runtime_default_wiring_refuses_generation(self):
        original = Path.read_text

        def changed(path, *args, **kwargs):
            text = original(path, *args, **kwargs)
            if path == reference.SRC / 'lib.rs':
                text = text.replace('config_options::SHUTDOWN.default', 'config_options::DELIVERY.default')
            return text

        with patch.object(Path, 'read_text', changed), self.assertRaisesRegex(AssertionError, 'default wiring drift'):
            reference.generated()

    def test_new_field_requires_documented_omission_rule(self):
        fields = reference.fields('pub struct Example {\n    #[serde(default)]\n    pub feature: bool,\n}', 'Example')
        self.assertEqual(fields, [('feature', 'bool', '#[serde(default)]')])
        with self.assertRaisesRegex(AssertionError, 'unrecognized'):
            reference.fields('pub struct Example {\n    unexpected syntax\n}', 'Example')

    def test_arithmetic_never_evaluates_code(self):
        self.assertEqual(reference.arithmetic('64 * 1024'), 65536)
        with self.assertRaises(ValueError):
            reference.arithmetic('__import__("os").getcwd()')


if __name__ == '__main__':
    unittest.main()
