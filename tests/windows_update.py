"""Disposable Windows runner only. Exercise the per-user installer and real Rune helper."""
import base64
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import threading
import time
import winreg

import psutil
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from http_events import Receiver, ThreadingHTTPServer, SECRET, register
import http.client

assert os.environ.get("GITHUB_ACTIONS") == "true"
ROOT = Path.cwd()
TARGET = ROOT / "target"
APP = Path(os.environ["LOCALAPPDATA"]) / "Programs/SessionSchedulerConnections"
EXE = APP / "scheduler-desktop.exe"
PROFILE = TARGET / "profile"
WORK = TARGET / "workspace"
FEED = TARGET / "feed"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SessionSchedulerConnections"
RUN = r"Software\Microsoft\Windows\CurrentVersion\Run"
ID = "com.jerolan.SessionScheduler"
ARCHIVE = "windows-x86_64.tar.zst"


def value(path, name):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path) as key:
            return winreg.QueryValueEx(key, name)[0]
    except FileNotFoundError:
        return None


def wait(predicate, label, timeout=90):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(.1)
    raise AssertionError(f"Timed out: {label}")


def build(version):
    import re
    manifest = ROOT / "Cargo.toml"
    manifest.write_text(re.sub(r'(?m)^version = ".*?"', f'version = "{version}"', manifest.read_text(), count=1))
    subprocess.check_call([sys.executable, "packaging/release_gate.py", "--sync"])
    subprocess.check_call(["cargo", "build", "--locked"])
    subprocess.check_call(["cargo", "build", "--locked", "--manifest-path", "desktop/Cargo.toml",
                           "--features", "update-fixture"])
    stage = TARGET / "package"
    stage.mkdir(exist_ok=True)
    for binary in [TARGET / "debug/session-scheduler.exe", ROOT / "desktop/target/debug/scheduler-desktop.exe",
                   Path(shutil.which("node.exe"))]:
        shutil.copy(binary, stage)
    for component in ("transport", "adapter", "claude"):
        (stage / component).mkdir(exist_ok=True)
        source = ROOT / component if component == "transport" else ROOT / "packaging" / component
        shutil.copy(source / "package.json", stage / component)
    shutil.copy(ROOT / "packaging/claude/ask.mjs", stage / "claude")
    # The real bundled node.exe receives the normal configuration over stdin.
    (stage / "transport/main.js").write_text("""
import {createInterface} from 'node:readline';
import {writeFileSync} from 'node:fs';
const lines = createInterface({input: process.stdin});
lines.once('line', line => {
    const {port, key, directory} = JSON.parse(line);
    writeFileSync(directory + '/fixture.json', JSON.stringify({port, key, pid:process.pid}));
});
""")
    (stage / "codex-acp.cmd").write_text(f'@echo off\n"{sys.executable}" -u "{ROOT / "tests/acp_fixture.py"}"\n')


def sign(key, version, sequence):
    # The production signer requires both targets even for a Windows-only exercise.
    (TARGET / "macos-arm64.zip").write_bytes(b"unused Mac fixture")
    env = dict(os.environ, RUNE_PUBLIC_KEY=key.public_key().public_bytes_raw().hex(),
               RUNE_SIGNING_SEED=base64.b64encode(key.private_bytes_raw()).decode())
    subprocess.check_call([ROOT / "packaging/release/target/debug/scheduler-release.exe",
                           "jerolan/session-scheduler", version, str(sequence)], cwd=TARGET, env=env)
    for name in ["latest.json", ARCHIVE]:
        shutil.copy(TARGET / name, FEED)


def launch(expected, visible=False):
    for name in ["fixture.json", "status", "quit", "restart", "draining", "menu.json"]:
        (PROFILE / name).unlink(missing_ok=True)
    proc = subprocess.Popen([EXE] if visible else [EXE, "--login"])
    def ready():
        assert proc.poll() is None, f"desktop exited {proc.returncode}"
        status = PROFILE / "status"
        if not status.exists():
            return False
        text = status.read_text()
        if text.startswith(("Ready", "Error", "Disabled", "UpToDate")):
            assert text.startswith(expected), text
            if (PROFILE / "fixture.json").exists():
                print(text)
                return True
        return False
    try:
        wait(ready, expected)
    except Exception:
        print("Desktop children:", [c.name() for c in psutil.Process(proc.pid).children()] if proc.poll() is None else [])
        print("Profile entries:", [file.name for file in PROFILE.iterdir()])
        raise
    return proc


def menu():
    path = PROFILE / "menu.json"
    wait(lambda: path.exists() and path.stat().st_size, "tray menu")
    return json.loads(path.read_text(encoding="utf-8"))


def diagnostics(pid, version, message):
    subprocess.check_call(["pwsh.exe", "-NoProfile", "-File", "tests/windows_update_ui.ps1",
                           str(pid), f"Versión instalada: v{version}", message], timeout=45)


def restart(version):
    title = f"Reiniciar para actualizar a v{version}"
    assert title in menu(), menu()
    for name in ("draining", "menu.json"):
        (PROFILE / name).unlink(missing_ok=True)
    # Prefer Explorer's native menu. Hosted sessions can lack a notification area.
    result = subprocess.run(["pwsh.exe", "-NoProfile", "-File", "tests/windows_update_ui.ps1",
                             "0", title, "restart"], timeout=30)
    if result.returncode == 2:
        print("No accessible tray icon; dispatching the same restart action via fixture")
        (PROFILE / "restart").touch()
    else:
        result.check_returncode()


def reopened(version, message):
    path = PROFILE / "fixture.json"
    wait(lambda: path.exists() and path.stat().st_size, "replacement route")
    node = psutil.Process(json.loads(path.read_text())["pid"])
    desktop = node.parent()
    assert Path(desktop.exe()) == EXE
    assert any(p.name() == "session-scheduler.exe" for p in desktop.children())
    diagnostics(desktop.pid, version, message)
    assert WORK.name in json.dumps(call("list_workspaces"))
    print("Running with restored route:", version)
    quit_app(desktop)


def quit_app(proc):
    (PROFILE / "quit").touch()
    assert proc.wait(30) == 0


def rpc(method, **params):
    cfg = json.loads((PROFILE / "fixture.json").read_text())
    con = http.client.HTTPConnection("127.0.0.1", cfg["port"], timeout=10)
    try:
        con.request("POST", "/mcp", json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params)),
                    {"Authorization": "Bearer " + cfg["key"], "Content-Type": "application/json"})
        response = json.load(con.getresponse())
        assert "result" in response, response.get("error")
        return response["result"]
    finally:
        con.close()


def call(name, **arguments):
    result = rpc("tools/call", name=name, arguments=arguments, _schedulerGrant="b"*64)
    assert not result["isError"], result
    return json.loads(result["content"][0]["text"])


def installed(version, image, login, uninstaller):
    assert EXE.read_bytes() == image
    assert (APP / "Uninstall.exe").read_bytes() == uninstaller
    assert value(UNINSTALL, "DisplayVersion") == version
    assert value(RUN, ID) == login


def run(server):
    assert not APP.exists() and not value(RUN, ID) and not value(UNINSTALL, "DisplayName")
    for d in (PROFILE / "state", FEED, WORK):
        d.mkdir(parents=True)
    key = Ed25519PrivateKey.generate()
    Path("packaging/update-public-key.hex").write_text(key.public_key().public_bytes_raw().hex())
    callback = f"http://127.0.0.1:{server.server_port}/callback"
    os.environ.update(SCHEDULER_DESKTOP_PROFILE=str(PROFILE), UPDATE_FIXTURE=str(FEED), FIXTURE_CALLBACK=callback)
    register(PROFILE / "state", WORK)
    for path in (PROFILE / "state", PROFILE / "state/workspaces.json"):
        subprocess.check_call(["pwsh.exe", "-NoProfile", "-File", "tests/private_registry.ps1", path])
    route = dict(mode="https", port=49211, generation="a"*32, resource="https://scheduler.example/mcp")
    grant = dict(generation=route["generation"], grant="b"*64, runtimeModeCeiling="supervised")
    (PROFILE / "environment.json").write_text(json.dumps(dict(connection=route)))
    (PROFILE / "oauth-grant.json").write_text(json.dumps(grant))
    subprocess.check_call(["cargo", "build", "--locked", "--manifest-path", "packaging/release/Cargo.toml"])
    build("1.0.0")
    setup = TARGET / "setup.exe"
    subprocess.check_call(["makensis", "/DUPDATE_FIXTURE", "/DVERSION=1.0.0", f"/DSTAGE={TARGET / 'package'}",
                           f"/DINSTALLER={setup}", ROOT / "packaging/windows.nsi"])
    subprocess.run([setup], check=True, timeout=90)
    login = value(RUN, ID)
    assert login and "--login" in login
    old = EXE.read_bytes()
    uninstaller = (APP / "Uninstall.exe").read_bytes()
    build("1.0.1")
    new = (TARGET / "package/scheduler-desktop.exe").read_bytes()
    assert old != new
    for case in ("lower sequence", "bad signature", "tampered archive"):
        print(case)
        sign(key, "1.0.1", 4294967295 if case == "lower sequence" else 4294967297)
        if case == "bad signature":
            manifest = FEED / "latest.json"
            doc = json.loads(manifest.read_text())
            target = doc["release"]["targets"]["windows-x86_64"]
            target["signature"] = target["url_signature"]
            manifest.write_text(json.dumps(doc))
        if case == "tampered archive":
            with (FEED / ARCHIVE).open("r+b") as f:
                f.write(b"bad!")
        proc = launch("Error", visible=case == "tampered archive")
        reason = {"lower sequence": "Invalid release sequence", "bad signature": "signature verification failed",
                  "tampered archive": "checksum mismatch"}[case]
        assert reason in (PROFILE / "status").read_text()
        if case == "tampered archive":
            diagnostics(proc.pid, "1.0.0", "Falló la verificación: el archivo no coincide con la descarga esperada.")
            assert not any(item.startswith("Reiniciar") for item in menu())
        quit_app(proc)
        installed("1.0.0", old, login, uninstaller)

    # Restore the exact signed archive. A different digest at this sequence is a replay.
    shutil.copy(TARGET / ARCHIVE, FEED)
    core = TARGET / "package/session-scheduler.exe"
    proc = launch("Ready", visible=True)
    manifest = FEED / "latest.json"
    good = manifest.read_bytes()
    invalid = json.loads(good)
    invalid["release"]["version"] = "1.0.2"
    invalid["sequence"] = 4294967298
    manifest.write_text(json.dumps(invalid))
    (PROFILE / "check").touch()
    status = PROFILE / "status"
    wait(lambda: "signature verification failed" in status.read_text(), "failed refresh")
    diagnostics(proc.pid, "1.0.0", "Falló la verificación: la firma no es válida.")
    assert "Reiniciar para actualizar a v1.0.1" in menu()
    manifest.write_bytes(good)
    (PROFILE / "check").touch()
    wait(lambda: status.read_text().startswith('Ready("1.0.1") None'), "successful refresh clears error")
    children = psutil.Process(proc.pid).children()
    assert {"node.exe", "session-scheduler.exe"} <= {p.name() for p in children}
    sub = rpc("events/subscribe", name="turn.completed", arguments={},
              delivery=dict(mode="webhook", url=callback, secret=SECRET))["id"]
    assert server.messages.get(timeout=5)[0]["type"] == "verification"
    first = call("delegate", workspace=str(WORK), prompt="hold_turn", runtimeMode="supervised")
    wait(lambda: (WORK / "prompt-ready").exists(), "delegated turn", 5)
    (PROFILE / "quit").touch()
    wait(lambda: (PROFILE / "draining").exists(), "quit deferred", 5)
    assert proc.poll() is None
    installed("1.0.0", old, login, uninstaller)
    (WORK / "release-turn").touch()
    event, signature, expected, subscription = server.messages.get(timeout=10)
    assert signature == expected and sub == subscription and event["name"] == "turn.completed"
    assert event["data"]["turn_id"] == first["turn_id"]
    print("Deferred quit: held turn finished and signed webhook delivered")
    assert proc.wait(30) == 0
    assert all(not child.is_running() for child in children)
    wait(lambda: value(UNINSTALL, "DisplayVersion") == "1.0.1", "supervised install")
    installed("1.0.1", (TARGET / "package/scheduler-desktop.exe").read_bytes(), login, uninstaller)
    assert (APP / "session-scheduler.exe").read_bytes() == core.read_bytes()
    assert json.loads((PROFILE / "environment.json").read_text())["connection"] == route
    assert json.loads((PROFILE / "oauth-grant.json").read_text()) == grant
    wait(lambda: not any(p.info["exe"] == str(EXE) for p in psutil.process_iter(["exe"])), "health check exit")
    proc = launch("UpToDate")
    assert call("inspect_session", session_id=first["session_id"])["status"] == "completed"
    assert WORK.name in json.dumps(call("list_workspaces"))
    print("Reopened with history, workspace, login, route and grant intact")
    quit_app(proc)
    print("Explicit restart during a delegated turn")
    build("1.0.2")
    sign(key, "1.0.2", 4294967298)
    image = (TARGET / "package/scheduler-desktop.exe").read_bytes()
    for name in ("prompt-ready", "release-turn"):
        (WORK / name).unlink(missing_ok=True)
    proc = launch("Ready")
    held = call("delegate", workspace=str(WORK), prompt="hold_turn", runtimeMode="supervised")
    wait(lambda: (WORK / "prompt-ready").exists(), "second delegated turn", 5)
    restart("1.0.2")
    wait(lambda: (PROFILE / "draining").exists(), "restart deferred", 10)
    assert proc.poll() is None
    installed("1.0.1", new, login, uninstaller)
    queued = call("follow_up", session_id=held["session_id"], prompt="after restart",
                  mode="restart", runtimeMode="supervised", clientRequestId="restart-queue")
    assert queued["delivery"] == "queued"
    (WORK / "reconciliation-state").write_text("idle")
    server.acknowledge = threading.Event()
    (PROFILE / "fixture.json").unlink()
    (WORK / "release-turn").touch()
    event, signature, expected, subscription = server.messages.get(timeout=10)
    assert signature == expected and sub == subscription and event["data"]["turn_id"] == held["turn_id"]
    assert proc.poll() is None
    assert "after restart" not in (WORK / "reconciliation-prompts").read_text()
    server.acknowledge.set()
    assert proc.wait(30) == 0
    wait(lambda: value(UNINSTALL, "DisplayVersion") == "1.0.2", "restart install")
    installed("1.0.2", image, login, uninstaller)
    event, signature, expected, subscription = server.messages.get(timeout=30)
    assert signature == expected and sub == subscription
    assert event["data"]["turn_id"] == queued["message_id"] and event["data"]["reason"] == "end_turn"
    assert (WORK / "reconciliation-prompts").read_text().splitlines().count("after restart") == 1
    print("Restart waited for the first delivery and resumed the queued follow-up")
    reopened("1.0.2", "Al día")
    print("Rollback after missing core health confirmation")
    build("1.0.3")
    core.rename(TARGET / "broken-core.exe")
    sign(key, "1.0.3", 4294967299)
    for name in ("prompt-ready", "release-turn"):
        (WORK / name).unlink(missing_ok=True)
    proc = launch("Ready")
    held = call("delegate", workspace=str(WORK), prompt="hold_turn", runtimeMode="supervised")
    wait(lambda: (WORK / "prompt-ready").exists(), "turn before rollback", 5)
    restart("1.0.3")
    wait(lambda: (PROFILE / "draining").exists(), "rollback restart deferred", 10)
    queued = call("follow_up", session_id=held["session_id"], prompt="after rollback",
                  mode="restart", runtimeMode="supervised", clientRequestId="rollback-queue")
    assert queued["delivery"] == "queued"
    assert "after rollback" not in (WORK / "reconciliation-prompts").read_text()
    (WORK / "reconciliation-state").write_text("idle")
    (PROFILE / "fixture.json").unlink()
    (WORK / "release-turn").touch()
    event, signature, expected, subscription = server.messages.get(timeout=10)
    assert signature == expected and sub == subscription and event["data"]["turn_id"] == held["turn_id"]
    assert proc.wait(30) == 0
    log = PROFILE / "updates/apply.log"
    wait(lambda: log.exists() and "rollback restored previous install" in log.read_text(), "rollback")
    installed("1.0.2", image, login, uninstaller)
    event, signature, expected, subscription = server.messages.get(timeout=30)
    assert signature == expected and sub == subscription and event["name"] == "turn.completed"
    assert event["data"]["turn_id"] == queued["message_id"] and event["data"]["reason"] == "end_turn"
    reopened("1.0.2", "La versión v1.0.3 no arrancó. Se restauró la versión anterior.")
    assert (WORK / "reconciliation-prompts").read_text().splitlines().count("after rollback") == 1
    assert server.messages.empty(), "unexpected duplicate completion after rollback"
    print("Restored desktop ran the queued follow-up once and delivered its signed completion")
    build("1.0.4")
    sign(key, "1.0.4", 4294967300)
    # Force a pre-handoff failure after the user already chose restart.
    marker = PROFILE / "restart-update"
    marker.unlink(missing_ok=True)
    marker.mkdir()
    proc = launch("Ready")
    (PROFILE / "fixture.json").unlink()
    (PROFILE / "status").unlink()
    (PROFILE / "restart").touch()
    assert proc.wait(30) == 0
    wait(lambda: (PROFILE / "fixture.json").exists() and (PROFILE / "fixture.json").stat().st_size,
         "current app reopened after handoff failure", 30)
    replacement = psutil.Process(json.loads((PROFILE / "fixture.json").read_text())["pid"]).parent()
    assert replacement.pid != proc.pid and Path(replacement.exe()) == EXE
    installed("1.0.2", image, login, uninstaller)
    marker.rmdir()
    wait(lambda: (PROFILE / "status").exists() and (PROFILE / "status").read_text().startswith("Ready"),
         "offer after handoff failure")
    (PROFILE / "quit").touch()
    wait(lambda: value(UNINSTALL, "DisplayVersion") == "1.0.4", "passive retry")
    wait(lambda: not any(p.info["exe"] == str(EXE) for p in psutil.process_iter(["exe"])), "fallback exit")
    subprocess.check_call([APP / "Uninstall.exe", "/S"], timeout=60)
    wait(lambda: not APP.exists(), "uninstall")
    assert not value(RUN, ID) and not value(UNINSTALL, "DisplayVersion")
    assert (PROFILE / "state/workspaces.json").exists()
    print("Windows update and uninstall passed")


with ThreadingHTTPServer(("127.0.0.1", 0), Receiver) as server:
    server.messages = queue.Queue()
    server.wrong = False
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        run(server)
    finally:
        server.shutdown()
        log = PROFILE / "updates/apply.log"
        if log.exists():
            print(log.read_text().replace(str(Path.home()), "<home>"))
