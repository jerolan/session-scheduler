"""Verify GitHub's stored assets against the exact files submitted by this run."""
import hashlib
import json
import sys
from pathlib import Path


expected = {'SessionSchedulerSetup.exe', 'windows-x86_64.tar.zst', 'SessionScheduler.pkg', 'macos-arm64.zip', 'latest.json'}
assets = json.load(sys.stdin)
if len(assets) != len(expected) or {a['name'] for a in assets} != expected:
    sys.exit('Incomplete or unexpected draft asset list')
for asset in assets:
    path = Path(asset['name'])
    if asset['state'] != 'uploaded' or asset['size'] != path.stat().st_size:
        sys.exit(f'Incomplete upload: {path}')
    with path.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    if asset.get('digest') != 'sha256:' + digest:
        sys.exit(f'Unconfirmed SHA-256 for {path}')
