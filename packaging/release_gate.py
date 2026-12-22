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


if __name__ == '__main__':
    tag = sys.argv[1]
    version = tomllib.loads(Path('Cargo.toml').read_text())['package']['version']
    desktop = tomllib.loads(Path('desktop/Cargo.toml').read_text())['package']['version']
    if tag != 'v' + version or desktop != version:
        sys.exit('Tag and desktop must match the root Cargo.toml version')
    current = sequence(tag)
    pages = json.load(sys.stdin)
    if current <= max((sequence(old) for page in pages for old in page), default=0):
        sys.exit('Release version must advance')
    print(current)
