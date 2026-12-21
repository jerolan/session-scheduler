"""Linux Rune smoke test: python3 tests/desktop_delivery.py path/to/scheduler-desktop."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def capture(binary, output):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        app = shutil.copy(binary, root)
        profile = root / 'profile'
        profile.mkdir()
        (profile / 'environment.json').write_text(json.dumps({'connection': {
            'mode': 'https', 'generation': 'a' * 32, 'port': 49211,
            'resource': 'https://scheduler.example/mcp'}}))
        (root / "transport").mkdir()
        (root / "transport" / "main.js").touch()
        node = root / 'node'
        node.write_text('#!/bin/sh\nread init\necho verified\ncat >/dev/null\n')
        node.chmod(0o700)
        core = root / 'session-scheduler'
        core.write_text('''#!/usr/bin/env python3
import http.server, json, os, sys, threading, time
start = time.monotonic()
class Snapshot(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        elapsed = time.monotonic() - start
        status = 'failed' if 1 < elapsed < 5 else 'callback_accepted'
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(dict(sessions=[], delivery=status)).encode())
server = http.server.HTTPServer(('127.0.0.1', int(os.environ['SESSION_SCHEDULER_LOCAL_READ_PORT'])), Snapshot)
threading.Thread(target=server.serve_forever, daemon=True).start()
sys.stdin.read()
''')
        core.chmod(0o700)
        subprocess.run([app, '--scene', 'connections', '--realtime', '--fps', '4',
                        '--frames', '35', '--tree', output / 'delivery.json',
                        '--tree-at', '0.5,4,8', '--snap', output / 'recovered.png'],
                       env=dict(os.environ, SCHEDULER_DESKTOP_PROFILE=str(profile)),
                       timeout=30, check=True)
        for index, expected in enumerate([False, True, False]):
            tree = (output / f'delivery.{index}.json').read_text()
            assert ('banner-diagnostics' in tree) == expected, index
            assert ('Falló la entrega del aviso a Dot.' in tree) == expected, index


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temp:
        capture(sys.argv[1], Path(sys.argv[2] if len(sys.argv) > 2 else temp))
