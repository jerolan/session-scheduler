import json
import subprocess
import unittest


class ReleaseGate(unittest.TestCase):
    def test_only_a_complete_draft_is_ready(self):
        import tempfile
        import hashlib
        from pathlib import Path
        cmd = ['python3', str(Path('packaging/check_draft.py').resolve())]
        with tempfile.TemporaryDirectory() as root:
            assets = []
            for name in ('SessionSchedulerSetup.exe', 'windows-x86_64.tar.zst', 'SessionScheduler.pkg', 'macos-arm64.zip', 'latest.json'):
                data = name.encode()
                if name == 'latest.json':
                    data = json.dumps({'release': {'targets': {
                        key: {'signature': 'signed', 'url_signature': 'bound'}
                        for key in ('windows-x86_64', 'macos-arm64')}}}).encode()
                (Path(root) / name).write_bytes(data)
                assets.append(dict(name=name, state='uploaded', size=len(data),
                                   digest='sha256:' + hashlib.sha256(data).hexdigest()))

            def ready(items):
                return subprocess.run(cmd, cwd=root, input=json.dumps(items), text=True, capture_output=True).returncode == 0

            self.assertTrue(ready(assets))
            self.assertFalse(ready(assets[:-1]))
            self.assertFalse(ready([dict(assets[0], state='starter'), *assets[1:]]))
            self.assertFalse(ready([dict(assets[0], size=1), *assets[1:]]))
            self.assertFalse(ready([dict(assets[0], digest='sha256:' + '00' * 32), *assets[1:]]))

            incomplete = b'{"release":{"targets":{"windows-x86_64":{}}}}'
            (Path(root) / 'latest.json').write_bytes(incomplete)
            assets[-1].update(size=len(incomplete), digest='sha256:' + hashlib.sha256(incomplete).hexdigest())
            self.assertFalse(ready(assets))

    def test_root_version_generates_desktop_and_cargo_lock_versions(self):
        import shutil
        import tempfile
        import tomllib
        from pathlib import Path
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'desktop').mkdir()
            for path in ['desktop/Cargo.toml', 'desktop/Cargo.lock', 'Cargo.lock']:
                shutil.copy(path, root / path)
            (root / 'Cargo.toml').write_text('[package]\nname="session-scheduler"\nversion="9.8.7"\n')
            cmd = ['python3', str(Path('packaging/release_gate.py').resolve())]
            self.assertNotEqual(subprocess.run(cmd + ['v9.8.7'], cwd=root, input=b'[]', capture_output=True).returncode, 0)
            subprocess.run(cmd + ['--sync'], cwd=root, check=True)
            self.assertEqual(subprocess.check_output(cmd + ['--version'], cwd=root, text=True).strip(), '9.8.7')
            self.assertEqual(tomllib.loads((root / 'desktop/Cargo.toml').read_text())['package']['version'], '9.8.7')
            for path, name in [('Cargo.lock', 'session-scheduler'), ('desktop/Cargo.lock', 'scheduler-desktop')]:
                packages = tomllib.loads((root / path).read_text())['package']
                self.assertEqual([p['version'] for p in packages if p['name'] == name], ['9.8.7'])

    def test_semver_boundaries(self):
        import sys
        sys.path.insert(0, "packaging")
        from release_gate import sequence
        tags = ["v0.0.1", "v0.0.65535", "v0.1.0", "v0.65535.65535", "v1.0.0"]
        self.assertEqual(list(map(sequence, tags)), [1, 65535, 65536, 4294967295, 4294967296])
        for invalid in ["v1.2.65536", "v01.2.3", "v1.2.3-beta"]:
            with self.assertRaises(ValueError):
                sequence(invalid)

    def test_only_a_new_matching_tag_can_publish(self):
        def gate(tag, previous):
            return subprocess.run(['python3', 'packaging/release_gate.py', tag],
                                  input=json.dumps([[{"tag_name": t} for t in previous]]), text=True, capture_output=True)

        import tomllib
        with open('Cargo.toml', 'rb') as f:
            tag = 'v' + tomllib.load(f)['package']['version']
        first = gate(tag, ['v0.0.0'])
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertGreater(int(first.stdout), 0)
        for candidate, old in [('v0.0.0', []), (tag, [tag]), (tag, ['v65535.65535.65535'])]:
            self.assertNotEqual(gate(candidate, old).returncode, 0)


if __name__ == '__main__':
    unittest.main()
