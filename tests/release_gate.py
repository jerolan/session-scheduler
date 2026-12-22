import json
import subprocess
import unittest


class ReleaseGate(unittest.TestCase):
    def test_only_a_new_matching_tag_can_publish(self):
        def gate(tag, previous):
            return subprocess.run(['python3', 'packaging/release_gate.py', tag],
                                  input=json.dumps([previous]), text=True, capture_output=True)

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
