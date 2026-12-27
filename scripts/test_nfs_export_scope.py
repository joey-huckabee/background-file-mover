"""Portable only: no NFSD, engine, VM or export mutations."""
import copy
import json
import os
from pathlib import Path
import subprocess
import shutil
from types import SimpleNamespace
import unittest
from nfs_export_scope import ENV, environment, from_inventory, server_client, validate

ROOT = Path(__file__).resolve().parents[1]
SH = shutil.which('sh')


class ExportScope(unittest.TestCase):
    def inventory(self):
        return [dict(name='owned', internal=True, subnets=[dict(subnet='10.89.1.0/24')])]

    def test_only_one_matching_internal_canonical_private_subnet(self):
        self.assertEqual(from_inventory(self.inventory(), 'owned'), '10.89.1.0/24')
        for value in ('*', '0.0.0.0/0', '10.0.0.0/8', '192.0.2.0/24', '::/0',
                      '10.89.1.3/24', '10.89.1.0/24;echo x', '10.89.1.0/24\n'):
            with self.subTest(value=value), self.assertRaises(ValueError):
                validate(value)
        variants = [[], None, [dict()]]
        for key, value in (('internal', False), ('name', 'foreign'), ('subnets', []),
                           ('subnets', [dict(subnet='10.89.1.0/24')] * 2)):
            candidate = copy.deepcopy(self.inventory())
            candidate[0][key] = value
            variants.append(candidate)
        for candidate in variants:
            with self.subTest(candidate=candidate), self.assertRaises(ValueError):
                from_inventory(candidate, 'owned')

    def test_environment_checks_image_and_inventory_without_mutation(self):
        calls = []

        def run(args):
            calls.append(args)
            if args[:2] == ['image', 'inspect']:
                return SimpleNamespace(stdout='subnet-v1\n')
            self.assertEqual(args, ['network', 'inspect', 'owned'])
            return SimpleNamespace(stdout=json.dumps(self.inventory()))

        self.assertEqual(environment(run, 'owned', 'image'),
                         ['--env', ENV + '=10.89.1.0/24'])
        self.assertEqual(len(calls), 2)
        with self.assertRaisesRegex(ValueError, 'rebuild'):
            environment(lambda _: SimpleNamespace(stdout=''), 'owned', 'stale')

    def test_secondary_exports_revalidate_server_value(self):
        calls = []

        def run(args):
            calls.append(args)
            return SimpleNamespace(stdout='10.89.1.0/24\n')

        self.assertEqual(server_client(run, 'server'), '10.89.1.0/24')
        self.assertEqual(calls, [['exec', 'server', 'printenv', ENV]])
        with self.assertRaises(ValueError):
            server_client(lambda _: SimpleNamespace(stdout='*'), 'server')

    @unittest.skipUnless(SH, 'POSIX shell needed for entrypoint guard control')
    def test_server_guards_refuse_before_any_shell_effect(self):
        for path in ('experiments/e2-rustix/nfs-server.sh', 'scripts/nfs_recovery_server.sh'):
            text = (ROOT / path).read_text(encoding='utf-8')
            guard = text.split('mkdir -p', 1)[0] + '\nprintf GUARD_OK\n'
            for scope in ('', '*', '0.0.0.0/0', '10.0.0.0/24;echo x'):
                env = dict(os.environ, **{ENV: scope})
                result = subprocess.run([SH, '-c', guard], env=env,
                                        capture_output=True, text=True, timeout=3)
                self.assertNotEqual(result.returncode, 0, (path, scope))
                self.assertNotIn('GUARD_OK', result.stdout)
            result = subprocess.run([SH, '-c', guard],
                                    env=dict(os.environ, **{ENV: '10.89.1.0/24'}),
                                    capture_output=True, text=True, timeout=3)
            self.assertEqual(result.stdout, 'GUARD_OK')
            self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(SH, 'POSIX shell needed for entrypoint printf control')
    def test_entrypoint_export_lines_use_only_the_supplied_subnet(self):
        for path, count in (('experiments/e2-rustix/nfs-server.sh', 1),
                            ('scripts/nfs_recovery_server.sh', 3)):
            text = (ROOT / path).read_text(encoding='utf-8')
            line = next(row for row in text.splitlines() if row.startswith("printf '/exports"))
            # Remove the output redirection, not the commands preceding it. No
            # /etc file is written: execute just printf with a disposable env.
            line = line.split('>', 1)[0]
            result = subprocess.run([SH, '-c', line],
                                    env=dict(os.environ, **{ENV: '10.89.1.0/24'}),
                                    capture_output=True, text=True, timeout=3, check=True)
            self.assertEqual(len(result.stdout.splitlines()), count)
            self.assertEqual(result.stdout.count('10.89.1.0/24('), count)
            self.assertNotIn('*', result.stdout)

    def test_no_wildcard_export_remains_in_maintained_fixture_paths(self):
        paths = [ROOT / 'experiments/e2-rustix/nfs-server.sh',
                 ROOT / 'scripts/nfs_recovery_server.sh']
        paths += [ROOT / 'scripts' / ('nfs_' + name + '.py') for name in
                  ('exports', 'endpoints', 'storage', 'source_storage', 'delivery_storage')]
        for path in paths:
            text = path.read_text(encoding='utf-8')
            self.assertNotRegex(text, r'/exports[^\n]* \*\(', str(path))
            self.assertNotIn('*:{export}', text, str(path))


if __name__ == '__main__':
    unittest.main()
