"""Print the release sequence after checking the tag against all published releases."""
import json
import re
import sys
import tomllib
from pathlib import Path


def sequence(tag):
    if not re.fullmatch(r'v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)', tag):
        raise ValueError(f'Expected stable vX.Y.Z: {tag}')
    major, minor, patch = map(int, tag[1:].split('.'))
    if max(major, minor, patch) > 65535:
        raise ValueError('NSIS version component exceeds 65535')
    return (major << 32) | (minor << 16) | patch


def sync_version(version):
    # Keep the two independent Cargo builds and their locked dependency graphs intact.
    sequence('v' + version)
    for path, name in [('Cargo.lock', 'session-scheduler'), ('desktop/Cargo.toml', 'scheduler-desktop'),
                       ('desktop/Cargo.lock', 'scheduler-desktop')]:
        file = Path(path)
        text = file.read_bytes().decode()
        pattern = rf'(?m)(^name = "{name}"\r?\nversion = )"[^"]+"'
        updated, count = re.subn(pattern, lambda m: m[1] + f'"{version}"', text)
        if count != 1:
            sys.exit(f'Expected one {name} version in {path}')
        if text != updated:
            file.write_bytes(updated.encode())


if __name__ == '__main__':
    tag = sys.argv[1]
    version = tomllib.loads(Path('Cargo.toml').read_text())['package']['version']
    if tag == '--sync':
        sync_version(version)
        sys.exit(0)
    desktop = tomllib.loads(Path('desktop/Cargo.toml').read_text())['package']['version']
    if tag == "--version" and version == desktop:
        sequence("v" + version)
        print(version)
        sys.exit(0)
    if tag != 'v' + version or desktop != version:
        sys.exit('Tag and desktop must match the root Cargo.toml version')
    current = sequence(tag)
    pages = json.load(sys.stdin)
    if current <= max((sequence(old["tag_name"]) for page in pages for old in page), default=0):
        sys.exit('Release version must advance')
    print(current)
