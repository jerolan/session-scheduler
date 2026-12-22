"""Run against the installed app on a disposable Apple Silicon runner."""
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from http_events import register

assert os.environ['GITHUB_ACTIONS'] == 'true' and sys.platform == 'darwin'
TARGET = Path.cwd() / 'target'
APP = Path.home() / 'Applications/Session Scheduler.app'
EXE = APP / 'Contents/MacOS/scheduler-desktop'
PROFILE = Path.home() / 'Library/Application Support/Session Scheduler'
TIMING = PROFILE / 'updates/apply-timing.json'
ARCHIVE = TARGET / 'macos-arm64.zip'
SEED = Path(os.environ['RUNNER_TEMP']) / 'fixture.seed'


def build(patch):
    version = f'1.0.{patch}'
    manifest = Path('Cargo.toml')
    manifest.write_text(re.sub(r'(?m)^version = ".*?"', f'version = "{version}"', manifest.read_text(), count=1))
    subprocess.check_call([sys.executable, 'packaging/release_gate.py', '--sync'])
    ARCHIVE.unlink(missing_ok=True)
    subprocess.check_call(['sh', 'packaging/macos.sh', 'fixture', 'archive' if patch else 'package'])
    if not patch:
        return
    if patch in (3, 5, 6):
        # The helper still runs. A validly sealed replacement fails its real core probe.
        dest = TARGET / f'broken-{patch}'
        subprocess.check_call(['ditto', '-x', '-k', ARCHIVE, dest])
        bundle = dest / APP.name
        (bundle / 'Contents/MacOS/session-scheduler').unlink()
        subprocess.check_call(['codesign', '--force', '--sign', '-', bundle])
        subprocess.check_call(['codesign', '--verify', '--strict', '--deep', bundle])
        ARCHIVE.unlink()
        subprocess.check_call(['ditto', '-c', '-k', '--zlibCompressionLevel', '0', '--keepParent', '--norsrc', bundle, ARCHIVE])
    key = Ed25519PrivateKey.from_private_bytes(SEED.read_bytes())
    env = dict(os.environ, RUNE_PUBLIC_KEY=key.public_key().public_bytes_raw().hex(),
               RUNE_SIGNING_SEED=base64.b64encode(key.private_bytes_raw()).decode())
    subprocess.check_call([Path.cwd() / 'packaging/release/target/debug/scheduler-release',
                           'jerolan/session-scheduler', version, str((1 << 32) + patch)], cwd=TARGET, env=env)


def wait(predicate, label):
    deadline = time.monotonic() + 240
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(.2)
    for path in (PROFILE / 'status', PROFILE / 'updates/apply.log', TIMING):
        if path.exists():
            print(path.name, path.read_text()[-2000:])
    raise AssertionError(label)


def launch(expected):
    for name in ('status', 'quit', 'restart', 'menu.json'):
        (PROFILE / name).unlink(missing_ok=True)
    TIMING.unlink(missing_ok=True)
    proc = subprocess.Popen([EXE], env=dict(os.environ, UPDATE_FIXTURE=str(TARGET)))
    status = PROFILE / 'status'
    wait(lambda: proc.poll() is not None or (status.exists() and expected in status.read_text()), expected)
    assert proc.poll() is None, (expected, proc.returncode)
    return proc


def keychain(action):
    return subprocess.check_output(['./node', Path.cwd() / 'tests/macos_grant.mjs', PROFILE, action],
                                   cwd=EXE.parent, timeout=20)


def installed(version, saved, fingerprint):
    assert keychain('check') == fingerprint, 'OAuth Keychain entry changed'
    assert subprocess.check_output([EXE, '--version'], text=True).strip() == version
    subprocess.check_call(['codesign', '--verify', '--deep', '--strict', APP])
    for path, data in saved.items():
        assert path.read_bytes() == data, path.name
    for path in (APP, EXE):
        assert 'com.apple.quarantine' not in subprocess.check_output(['xattr', path], text=True)
    print('Verified installed', version, 'and preserved profile')


def run():
    assert not PROFILE.exists()
    state = PROFILE / 'state'
    state.mkdir(parents=True, mode=0o700)
    register(state, TARGET)
    route = dict(mode='https', port=49211, generation='a'*32, resource='https://scheduler.example/mcp')
    (PROFILE / 'environment.json').write_text(json.dumps(dict(connection=route)))
    fingerprint = keychain('seed')
    (PROFILE / 'login-initialized').touch()
    saved = {p: p.read_bytes() for p in PROFILE.rglob('*') if p.is_file()}
    subprocess.check_call(['cargo', 'build', '--locked', '--manifest-path', 'packaging/release/Cargo.toml'])
    (TARGET / 'package').mkdir()
    (TARGET / 'package/unused.exe').write_bytes(b'Windows fixture')
    build(1)
    # Keep the same signed digest and sequence for the subsequent retry.
    with ARCHIVE.open('r+b') as stream:
        original = stream.read(1)
        stream.seek(0)
        stream.write(bytes([original[0] ^ 1]))
    proc = launch('checksum mismatch')
    (PROFILE / 'quit').touch()
    proc.wait(timeout=30)
    installed('1.0.0', saved, fingerprint)
    with ARCHIVE.open('r+b') as stream:
        stream.write(original)
    for patch, action in [(1, 'quit'), (2, 'restart'), (3, 'quit'), (4, 'quit'), (5, 'restart'), (6, 'quit')]:
        if patch >= 4:
            os.environ['UPDATE_FIXTURE_FAIL_DIRECT'] = 'nsworkspace'
        if patch > 1:
            build(patch)
        version = f'1.0.{patch}'
        if patch == 1:
            core = EXE.parent / 'session-scheduler'
            parked = TARGET / 'parked-core'
            core.rename(parked)
            try:
                proc = launch('Ready')
            finally:
                parked.rename(core)
        else:
            proc = launch('Ready')
        menu = PROFILE / 'menu.json'
        wait(lambda: menu.exists() and 'Reiniciar para actualizar' in menu.read_text(), 'restart menu')
        (PROFILE / action).touch()
        proc.wait(timeout=150)
        wait(TIMING.exists, 'Rune supervisor')
        result = json.loads(TIMING.read_text())
        print(result)
        assert result['version'] == version and result['swapped_via']
        assert result['ok'] == (patch not in (3, 5, 6))
        if patch == 4:
            assert result['launched_via'] == 'nsworkspace_fallback'
        installed({3: '1.0.2', 5: '1.0.4', 6: '1.0.4'}.get(patch, version), saved, fingerprint)
        if action == 'restart':
            if patch == 5:
                wait(lambda: subprocess.call(['pgrep', '-fx', re.escape(str(EXE)) + '.*'],
                                             stdout=subprocess.DEVNULL) == 0, 'restored app running')
            else:
                wait(lambda: 'UpToDate' in (PROFILE / 'status').read_text(), 'running replacement')
            (PROFILE / 'quit').touch()
        wait(lambda: subprocess.run(['pgrep', '-fx', re.escape(str(EXE)) + '.*'], stdout=subprocess.DEVNULL).returncode == 1,
             'closed after exit')


if sys.argv[1:] == ['prepare']:
    key = Ed25519PrivateKey.generate()
    SEED.write_bytes(key.private_bytes_raw())
    Path('packaging/update-public-key.hex').write_text(key.public_key().public_bytes_raw().hex())
    build(0)
else:
    run()
