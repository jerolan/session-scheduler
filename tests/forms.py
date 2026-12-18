"""Exercise Dot through HTTP MCP against the OpenCode 2.6.4 wire contract."""
import json
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import http_events


class OpenCode(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def data(self, value):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps({"data": value}).encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        server = self.server
        server.posts.append((self.path, body))
        if self.path == "/api/session":
            server.session = body
            server.path = "/api/session/" + body["id"]
            self.data(body)
        elif self.path == server.path + "/prompt":
            server.message = body["id"]
            self.data(dict(id=server.message, sessionID=server.session["id"], type="user"))
        elif self.path == server.path + "/form/frm_color/reply":
            server.state = dict(status="answered", answer=body["answer"])
            self.send_response(204)
            self.end_headers()
        else:
            self.send_error(404)

    def do_GET(self):
        server = self.server
        sid = server.session["id"]
        form = dict(id="frm_color", sessionID=sid, title="Palette", fields=[
            dict(key="color", title="Which color?", type="string", required=True,
                 options=[dict(value="red", label="Red")])])
        if self.path == server.path:
            self.data(server.session)
        elif self.path == server.path + "/form":
            server.polls += 1
            self.data([form] if server.polls > 1 and server.state["status"] == "pending" else [])
        elif self.path == server.path + "/form/frm_color":
            self.data(dict(form, state=server.state))
        elif self.path == server.path + "/message?order=desc&limit=200":
            messages = [dict(type="user",id=server.message)]
            if server.state["status"]!="pending":
                messages.extend([dict(type="assistant",content=[dict(type="text",text="Done")]),
                                 dict(type="idle",outcome="succeeded",id="msg_idle")])
            self.data(messages[::-1])
        elif self.path.startswith(f"/api/experimental/session/{sid}/log?"):
            self.send_response(200)
            self.end_headers()
            if server.watermark:
                self.wfile.write(f'data: {json.dumps(dict(type="log.synced", aggregateID=sid, seq=7))}\n\n'.encode())
                return
            kinds = ["execution.started", "inbox.delivered"]
            if server.state["status"] != "pending":
                kinds.extend(["text.ended", "execution.succeeded"])
            for seq, kind in enumerate(kinds, 1):
                event = dict(type="session." + kind, id=f"evt_{seq}", durable=dict(seq=seq),
                             data=dict(sessionID=sid, inboxID=server.message,
                                       assistantMessageID="msg_reply", text="Done"))
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        else:
            self.send_error(404)


class Forms(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def wait_for(self, call, ids, status):
        for _ in range(70):
            error, row = call("inspect_session", ids)
            self.assertFalse(error, row)
            if (row.get("question") or {}).get("status") == status:
                return row
            time.sleep(.05)
        self.fail(row)

    def test_reply_after_restart(self):
        self.exercise_question(None)

    def test_native_cancellation_during_restart(self):
        self.exercise_question("cancelled")

    def test_unpersisted_log_uses_message_boundary(self):
        self.exercise_question(None, True)

    def exercise_question(self, native_status, watermark=False):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(("127.0.0.1", 0), OpenCode) as server:
            server.watermark = watermark
            server.posts = []
            server.polls = 0
            server.state = dict(status="pending")
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            policy = Path(root, "grant.json")
            policy.write_text(json.dumps(dict(workspaces=[root], start=True)))
            env = dict(SESSION_SCHEDULER_ACCESS_FILE=str(policy),
                       SESSION_SCHEDULER_V2_URL=f"http://127.0.0.1:{server.server_port}",
                       SESSION_SCHEDULER_V2_PASSWORD="fixture")
            args = dict(agent="opencode", workspace=root, prompt="Choose", request_id="start")
            with self.workspace_mcp(state, "", extra=env) as (_, call):
                error, ids = call("delegate", args)
                self.assertFalse(error, ids)
                row = self.wait_for(call, ids, "pending")
                self.assertEqual(row["question"]["questions"][0]["question"], "Which color?")
                reply = dict(session_id=ids["session_id"], request_id="frm_color", answer={"color": "red"})
                self.assertTrue(call("answer_question", reply)[0])
            if native_status:
                server.state = dict(status=native_status)
            with self.workspace_mcp(state, "", extra=env) as (_, call):
                if native_status:
                    policy.write_text(json.dumps(dict(workspaces=[root], answer=True)))
                    self.wait_for(call, ids, native_status)
                    self.assertTrue(call("answer_question", reply)[0])
                    self.assertEqual(len(server.posts), 2)
                    return
                self.assertEqual(call("delegate", args), (False, ids))
                recovered = self.wait_for(call, ids, "pending")
                self.assertEqual(recovered["question"], row["question"])
                policy.write_text(json.dumps(dict(workspaces=[root], start=True, answer=True)))
                for change in [dict(session_id="elsewhere"), dict(request_id="frm_other"),
                               dict(answer={"other": "red"}), dict(answer={"color": "blue"}),
                               dict(answer={"color": True}), dict(answer={})]:
                    self.assertTrue(call("answer_question", dict(reply, **change))[0], change)
                self.assertEqual(len(server.posts), 2)
                error, question = call("answer_question", reply)
                self.assertFalse(error, question)
                self.assertEqual(question["answered_by"], "Dot")
                self.assertTrue(call("answer_question", reply)[0])
                for _ in range(70):
                    _, final = call("inspect_session", ids)
                    if final["status"] == "completed":
                        break
                    time.sleep(.05)
                self.assertEqual(final["status"], "completed", final)
                self.assertEqual(final["question"]["answered_by"], "Dot")
                self.assertEqual(server.posts[2:], [(server.path + "/form/frm_color/reply",
                                                     {"answer": {"color": "red"}})])


if __name__ == "__main__":
    unittest.main()
