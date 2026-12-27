"""Portable mocks/source controls only: never starts a VM or container."""
import ast
import copy
from pathlib import Path
from types import SimpleNamespace as R
import unittest
from systemd_kernel_settings import SETTINGS, READ_ONLY_PROC_SYS, snapshot, compare
from systemd_core import vm_read_command

ROOT = Path(__file__).resolve().parents[1]


class KernelSettings(unittest.TestCase):
    def read(self, args):
        if args[0] == 'cat':
            return R(returncode=0, stdout='01234567-1234-1234-1234-0123456789ab\n')
        return R(returncode=0, stdout=' 30 0a\n')

    def test_fixed_bytes_and_boot_are_compared(self):
        before = snapshot(self.read)
        self.assertEqual(len(before['bytes']), 18)
        compare(before, copy.deepcopy(before))
        for path in SETTINGS:
            after = copy.deepcopy(before)
            after['bytes'][path] = '31 0a'
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                compare(before, after)
        after = copy.deepcopy(before)
        after['boot_id'] = 'different'
        with self.assertRaises(RuntimeError): compare(before, after)
        del after['bytes'][SETTINGS[0]]
        with self.assertRaises(RuntimeError): compare(before, after)

    def test_unreadable_or_malformed_settings_fail_before_boot(self):
        for status, text in [(1, ''), (0, ''), (0, 'secret'), (0, 'aa '*4097)]:
            def read(args):
                return self.read(args) if args[0] == 'cat' else R(returncode=status, stdout=text)
            with self.subTest(status=status, text=text[:10]), self.assertRaises(RuntimeError):
                snapshot(read)

    def test_vm_transport_only_accepts_fixed_read_queries(self):
        for path in SETTINGS:
            command = vm_read_command(['od','-An','-v','-tx1',path], 'ssh')
            self.assertIn(path, ' '.join(command))
        for args in [['sysctl','-w','kernel.sysrq=0'], ['sh','-c','true'],
                     ['od','-An','-v','-tx1','/proc/sys/kernel/unknown']]:
            with self.assertRaises(ValueError): vm_read_command(args, 'ssh')

    def test_every_suite_and_preflight_keep_read_only_mount_and_postcheck(self):
        driver = (ROOT/'scripts/check-systemd-boundaries.py').read_text(encoding='utf-8')
        tree = ast.parse(driver)
        append = next(n for n in ast.walk(tree) if isinstance(n, ast.Expr)
                      and 'container_arguments' in ast.unparse(n)
                      and '.append(READ_ONLY_PROC_SYS)' in ast.unparse(n))
        for n in ast.walk(tree):
            if isinstance(n, ast.If) and "args.suite" in ast.unparse(n.test):
                self.assertNotIn(append, list(ast.walk(n)))
        self.assertIn("a == '--network=none'", driver)
        for filename in ['check-systemd-boundaries.py','check-systemd228-preflight.py']:
            text = (ROOT/'scripts'/filename).read_text(encoding='utf-8')
            self.assertIn('kernel_snapshot(vm_read)', text)
            self.assertIn('compare_kernel(', text)
            self.assertIn('READ_ONLY_PROC_SYS', text)
            self.assertIn('MASK_CHECK', text)
            self.assertIn("record['kernel_boot_helpers_masked'] = True", text)
        self.assertTrue(READ_ONLY_PROC_SYS.endswith(',readonly'))

    def test_all_manager_images_mask_kernel_boot_helpers(self):
        for name in ['Containerfile','Containerfile.228','Containerfile.228-approved','Containerfile.modern']:
            text = (ROOT/'scripts/systemd'/name).read_text(encoding='utf-8')
            for unit in ['systemd-sysctl.service','systemd-modules-load.service']:
                self.assertIn(unit, text)
            self.assertIn('/dev/null', text)


if __name__ == '__main__': unittest.main()
