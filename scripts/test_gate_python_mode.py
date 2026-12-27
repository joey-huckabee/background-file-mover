"""No VM actions: optimized entry points must refuse before imports/arguments."""
import ast
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
MESSAGE = 'Refusing optimized Python: gate safety assertions are required'


def entries():
    for path in sorted(ROOT.glob('*.py')):
        if path.name.startswith('test_') or path.name == 'gate_python_mode.py': continue
        text = path.read_text(encoding='utf-8')
        if ('__main__' in text or path.name.startswith(('check-','verify-','check_'))
                or path.name in ['nfs_io_trace.py','nfs_syscall_trace.py']):
            yield path


class GatePythonMode(unittest.TestCase):
    def test_every_entry_refuses_O_and_OO_before_any_actions(self):
        selected = list(entries())
        self.assertGreaterEqual(len(selected), 50)
        for path in selected:
            for flag in ['-O','-OO']:
                with self.subTest(path=path.name, flag=flag):
                    reply = subprocess.run([sys.executable, flag, str(path), '--help'],
                        capture_output=True, text=True, encoding='utf-8', timeout=10)
                    self.assertNotEqual(reply.returncode, 0)
                    self.assertEqual(reply.stdout, '')
                    self.assertEqual(reply.stderr.strip(), MESSAGE)

    def test_environment_optimization_and_rmtree_verifiers_preserve_sentinel(self):
        with tempfile.TemporaryDirectory() as directory:
            sentinel = Path(directory)/'must-survive'
            sentinel.write_text('kept', encoding='utf-8')
            for path in ROOT.glob('verify-*.py'):
                if 'rmtree' not in path.read_text(encoding='utf-8'): continue
                reply = subprocess.run([sys.executable, str(path), directory],
                    env=dict(os.environ, PYTHONOPTIMIZE='1'), capture_output=True,
                    text=True, encoding='utf-8', timeout=10)
                self.assertEqual(reply.stderr.strip(), MESSAGE)
                self.assertNotEqual(reply.returncode,0)
                self.assertEqual(sentinel.read_text(encoding='utf-8'),'kept')

    def test_guard_is_first_after_docstring_and_future_imports(self):
        for path in entries():
            body = ast.parse(path.read_text(encoding='utf-8')).body
            while body and ((isinstance(body[0], ast.Expr) and isinstance(body[0].value, ast.Constant)
                            and isinstance(body[0].value.value,str)) or
                            (isinstance(body[0],ast.ImportFrom) and body[0].module=='__future__')):
                body=body[1:]
            self.assertEqual(ast.unparse(body[0]), 'from gate_python_mode import require_assertions')
            self.assertEqual(ast.unparse(body[1]), 'require_assertions()')

    def test_copied_helpers_receive_guard_and_refuse_before_other_imports(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ['gate_python_mode.py','tls_proof_fixture.py','nfs_reply_proxy.py',
                         'nfs_io_trace.py','nfs_syscall_trace.py']:
                shutil.copyfile(ROOT/name, Path(directory)/name)
            for name in ['tls_proof_fixture.py','nfs_reply_proxy.py','nfs_io_trace.py','nfs_syscall_trace.py']:
                reply=subprocess.run([sys.executable,'-O',str(Path(directory)/name)],
                    capture_output=True,text=True,encoding='utf-8',timeout=10)
                self.assertEqual(reply.stderr.strip(),MESSAGE)
            for name in ['check-rust-sles.py','nfs_reply_relay.py','nfs_sync_support.py']:
                self.assertIn('gate_python_mode.py',(ROOT/name).read_text(encoding='utf-8'))


if __name__ == '__main__': unittest.main()
