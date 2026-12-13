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

    def generate_with_replacement(self, filename, before, after):
        original = Path.read_text

        def changed(path, *args, **kwargs):
            text = original(path, *args, **kwargs)
            if path == reference.SRC / filename:
                self.assertIn(before, text)
                text = text.replace(before, after)
            return text

        with patch.object(Path, 'read_text', changed):
            return reference.generated()

    def test_stale_numeric_diagnostics_refuse_generation(self):
        for field, low, high in [
            ('database_readers', 1, 8),
            ('shutdown_wait_seconds', 1, 3600),
            ('delivery_concurrency', 1, 8),
            ('delivery_file_concurrency', 1, 8),
            ('missing_file_settle_seconds', 1, 300),
        ]:
            text = f'{field} must be an integer from {low} through {high}'
            with self.subTest(field=field), self.assertRaisesRegex(AssertionError, 'numeric diagnostic drift'):
                self.generate_with_replacement('lib.rs', text, text + '0')
        with self.assertRaisesRegex(AssertionError, 'numeric diagnostic drift'):
            self.generate_with_replacement('config_options.rs',
                                           '("shutdown_wait_seconds", 60, 1, 3600)',
                                           '("shutdown_wait_seconds", 60, 1, 3601)')
        with self.assertRaisesRegex(AssertionError, 'numeric diagnostic drift: copy_buffer_bytes'):
            self.generate_with_replacement('lib.rs', '64 KiB to 64 MiB', '32 KiB to 64 MiB')

    def test_boolean_helpers_and_extra_serde_attributes_refuse_generation(self):
        for filename, field in [
            ('lib.rs', 'check_expected_sizes'),
            ('lib.rs', 'delete_source_after_commit'),
            ('logging.rs', 'enabled'),
            ('admin.rs', 'allow_data_deletion'),
        ]:
            for attr in ['#[serde(default = "default_true")]', '#[serde(default, rename = "other")]']:
                before = f'#[serde(default)]\n    pub {field}: bool,'
                after = f'{attr}\n    pub {field}: bool,'
                with self.subTest(filename=filename, field=field, attr=attr), self.assertRaisesRegex(AssertionError, 'unhandled boolean default'):
                    self.generate_with_replacement(filename, before, after)

    def test_total_logging_budget_is_independent_and_wiring_is_checked(self):
        text = self.generate_with_replacement('config_options.rs',
                                              '("logging.max_file_bytes", 67108864, 65536, 1073741824)',
                                              '("logging.max_file_bytes", 67108864, 65536, 2147483648)')
        self.assertIn('65536–2147483648', text)
        self.assertIn('is at most 1073741824 bytes', text)
        with self.assertRaisesRegex(AssertionError, 'total logging budget wiring drift'):
            self.generate_with_replacement('logging.rs', 'config_options::LOG_TOTAL_BYTES',
                                           'config_options::LOG_BYTES.max')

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
