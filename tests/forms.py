"""Exercise Dot through HTTP MCP against the OpenCode 2.6.4 wire contract."""
import json
import queue
import sqlite3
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

    def do_PATCH(self):
        self.server.session.update(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
        self.data(self.server.session)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        server = self.server
        server.posts.append((self.path, body))
        if self.path == "/api/session":
            server.session = body
            server.path = "/api/session/" + body["id"]
            self.data(body)
        elif self.path == server.path + '/interrupt':
            server.state = dict(status='interrupted')
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'{"interrupted":true}')
        elif self.path == server.path + "/prompt":
            if body.get('text') == 'replacement': server.state = dict(status='answered')
            if body.get('delivery') == 'steer':
                if hasattr(server, 'entered'):
                    server.entered.set()
                    server.release.wait(2)
                server.steer = body
                self.data(dict(id=body['id'], sessionID=server.session['id'], type='user',delivery='steer'))
                server.state = dict(status='answered')
                return
            server.at_prompt = server.session.get("permissions")
            server.message = body["id"]
            if server.lose_ack:
                self.close_connection = True
                return
            self.data(dict(id=server.message, sessionID=server.session["id"], type="user"))
        elif self.path == server.path + "/permission/per_trial/reply":
            if getattr(server, 'fail_reply', False):
                server.fail_reply = False
                self.send_error(503)
                return
            server.approved = True
            self.send_response(204)
            self.end_headers()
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
        elif self.path == server.path + "/permission":
            self.data([dict(id="per_trial",sessionID=sid,action="edit",resources=["a.txt"],save=["*.txt"])] if not getattr(server,"approved",False) and server.state["status"]=="pending" else [])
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
            if hasattr(server,'steer'): kinds.append('inbox.delivered')
            if server.state['status'] == 'interrupted': kinds.append('execution.interrupted')
            elif server.state["status"] != "pending":
                kinds.extend(["text.ended", "execution.succeeded"])
            for seq, kind in enumerate(kinds, 1):
                event = dict(type="session." + kind, id=f"evt_{seq}", durable=dict(seq=seq),
                             data=dict(sessionID=sid, inboxID=server.steer['id'] if kind=='inbox.delivered' and seq==3 else server.message,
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

    def test_slow_steer_allows_other_sessions_and_reads(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(('127.0.0.1', 0), OpenCode) as server:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            server.posts, server.polls = [], 0
            server.watermark = server.lose_ack = False
            server.state = dict(status='pending')
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            env = dict(SESSION_SCHEDULER_V2_URL=f'http://127.0.0.1:{server.server_port}',
                       SESSION_SCHEDULER_V2_PASSWORD='test', SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate',dict(agent='opencode',workspace=root,prompt='work'))
                for _ in range(100):
                    row = call('inspect_session', first)[1]
                    if row.get('native_run_id'): break
                    time.sleep(.02)
                self.assertTrue(row['capabilities']['steer'])
                from concurrent.futures import ThreadPoolExecutor
                server.entered, server.release = threading.Event(), threading.Event()
                with ThreadPoolExecutor() as pool:
                    pending = pool.submit(call, 'follow_up', dict(first, prompt='change'))
                    try:
                        self.assertTrue(server.entered.wait(1))
                        self.assertEqual(call('queue', dict(first, action='list'))[1]['messages'], [])
                        error, other = call('delegate', dict(workspace=root, prompt='hello'))
                        self.assertFalse(error, other)
                        self.assertFalse(pending.done())
                        self.assertEqual(server.state['status'], 'pending')
                    finally:
                        server.release.set()
                    self.assertEqual(pending.result()[1]['delivery'], 'steered')

    def test_opencode_steer(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(('127.0.0.1', 0), OpenCode) as server:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            server.posts, server.polls = [], 0
            server.watermark = server.lose_ack = False
            server.state = dict(status='pending')
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            env = dict(SESSION_SCHEDULER_V2_URL=f'http://127.0.0.1:{server.server_port}',
                       SESSION_SCHEDULER_V2_PASSWORD='test', SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate',dict(agent='opencode',workspace=root,prompt='work'))
                for _ in range(100):
                    row = call('inspect_session', first)[1]
                    if row.get('native_run_id'): break
                    time.sleep(.02)
                self.assertTrue(row['capabilities']['steer'])
                error, receipt = call('follow_up',dict(session_id=first['session_id'],prompt='change'))
                self.assertFalse(error, receipt)
                self.assertEqual(receipt['delivery'],'steered')
                self.assertEqual(server.steer,dict(text='change',id='msg_'+receipt['message_id'],delivery='steer',resume=False))
                row = http_events.HttpEvents.workspace_session(self,call,first,'completed')
                self.assertEqual(row['turn_id'],first['turn_id'])

    def test_opencode_restart(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(('127.0.0.1', 0), OpenCode) as server:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            server.posts, server.polls = [], 0
            server.watermark = server.lose_ack = False
            server.state = dict(status='pending')
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            env = dict(SESSION_SCHEDULER_V2_URL=f'http://127.0.0.1:{server.server_port}',
                       SESSION_SCHEDULER_V2_PASSWORD='test', SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate',dict(agent='opencode',workspace=root,prompt='work'))
                for _ in range(100):
                    row = call('inspect_session', first)[1]
                    if row.get('native_run_id'): break
                    time.sleep(.02)
                error, receipt = call('follow_up',dict(session_id=first['session_id'],prompt='replacement',mode='restart'))
                self.assertFalse(error,receipt)
                self.assertEqual(receipt['delivery'],'restarted')
                http_events.HttpEvents.wait_queue_end(self, call, receipt)
                self.assertEqual([url for url,_ in server.posts],['/api/session',server.path+'/prompt',server.path+'/interrupt',server.path+'/prompt'])

    def test_opencode_runtime_modes(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(('127.0.0.1', 0), OpenCode) as server:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            server.posts, server.polls = [], 0
            server.watermark = server.lose_ack = False
            server.state = dict(status='answered')
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            env = dict(SESSION_SCHEDULER_V2_URL=f'http://127.0.0.1:{server.server_port}',
                       SESSION_SCHEDULER_V2_PASSWORD='test', SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                args = dict(agent='opencode', workspace=root, prompt='edit', runtimeMode='auto', request_id='first')
                error, ids = call('delegate', args)
                self.assertFalse(error, ids)
                self.assertEqual(ids['runtimeMode'], 'supervised')
                for mode, edit in [('auto', 'ask'), ('full-access', 'allow'), ('supervised', 'ask'), ('auto-accept-edits', 'allow')]:
                    if mode != 'auto':
                        error, ids = call('follow_up', dict(session_id=ids['session_id'], prompt='again', runtimeMode=mode))
                        self.assertFalse(error, ids)
                        self.assertEqual(ids['runtimeMode'], mode)
                    for _ in range(100):
                        row = call('inspect_session', ids)[1]
                        if row['status'] == 'completed': break
                        time.sleep(.02)
                    self.assertEqual(row['status'], 'completed', row)
                    self.assertEqual(row['runtimeMode'], ids['runtimeMode'])
                    expected = {'*':'allow'} if mode == 'full-access' else {'shell':'ask', 'edit':edit, 'external_directory':'ask'}
                    self.assertEqual(server.at_prompt, [dict(action=k, resource='*', effect=v) for k,v in expected.items()])
                self.assertEqual(call('delegate', args)[1]['runtimeMode'], 'supervised')

    def test_reply_after_restart(self):
        self.exercise_question(None)

    def test_native_cancellation_during_restart(self):
        self.exercise_question("cancelled")

    def test_unpersisted_log_uses_message_boundary(self):
        self.exercise_question(None, True)

    def test_lost_prompt_ack_resumes_without_resending(self):
        self.exercise_question(None, lose_ack=True)

    def test_restart_replays_pending_question_once_with_read_only_default(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(
            ("127.0.0.1", 0), http_events.RecoveringReceiver
        ) as receiver:
            receiver.attempts = queue.Queue()
            receiver.recovered = threading.Event()
            receiver.recovered.set()
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            self.addCleanup(receiver.shutdown)
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            policy = Path(root, "environment.json")
            policy.write_text(json.dumps(dict(runtimeModeCeiling='read-only')))
            callback = f"http://127.0.0.1:{receiver.server_port}/callback"
            env = dict(SESSION_SCHEDULER_ENVIRONMENT_FILE=str(policy),
                       SESSION_SCHEDULER_CALLBACK_URL=callback,
                       SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK="1")
            ids = dict(session_id="session", turn_id="turn")
            record = dict(ids, native_adapter=True, agent="opencode", workspace=root,
                          status="completed", messages=[], requests={},
                          question=dict(id="frm_color", status="answered"))
            with self.workspace_mcp(state, root, extra=env):
                pass
            database = state / "registry" / "sessions.sqlite"
            with sqlite3.connect(database) as db:
                db.execute("INSERT INTO sessions VALUES (?,?)", ("session", json.dumps(record)))
            with self.workspace_mcp(state, root, extra=env) as (rpc, call):
                self.assertFalse(call("inspect_session", ids)[0])
                self.assertTrue(call("delegate", dict(prompt="blocked", workspace=root))[0])
                rpc("events/subscribe", dict(
                    name="question.resolved", arguments=dict(session_id="session"),
                    delivery=dict(mode="webhook", url=callback, secret=http_events.SECRET)))
            # Simulate both crash windows, before enqueue and before clearing
            # the flag after the first notification has already been delivered.
            for attempt in range(2):
                with sqlite3.connect(database) as db:
                    db.execute("UPDATE sessions SET metadata=?",
                               (json.dumps(dict(record, question_event_pending=True)),))
                with self.workspace_mcp(state, root, extra=env) as (_, call):
                    if not attempt:
                        status, _, _, event, signed = receiver.attempts.get(timeout=5)
                        self.assertEqual((status, signed), (200, True))
                        self.assertEqual(event["data"], dict(ids, request_id="frm_color"))
                    with self.assertRaises(queue.Empty):
                        receiver.attempts.get(timeout=1.2)
                with sqlite3.connect(database) as db:
                    saved = json.loads(db.execute("SELECT metadata FROM sessions").fetchone()[0])
                    self.assertNotIn("question_event_pending", saved)
            with self.workspace_mcp(state, "", extra=env) as (_, call):
                self.assertFalse(call("inspect_session", ids)[0])
                policy.write_text("{")
                self.assertTrue(call("list_sessions", {})[0])

    def test_opencode_approval_and_question_are_independent(self):
        for choice in ['once', 'always', 'reject']:
            with self.subTest(choice=choice):
                self.exercise_question(None, approval=choice)

    def exercise_question(self, native_status, watermark=False, lose_ack=False, approval=None):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(("127.0.0.1", 0), OpenCode) as server:
            server.watermark = watermark
            server.lose_ack = lose_ack
            server.posts = []
            server.polls = 0
            server.state = dict(status="pending")
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            policy = Path(root, "grant.json")
            http_events.register(state, root)
            policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
            env = dict(SESSION_SCHEDULER_ENVIRONMENT_FILE=str(policy),
                       SESSION_SCHEDULER_V2_URL=f"http://127.0.0.1:{server.server_port}",
                       SESSION_SCHEDULER_V2_PASSWORD="fixture")
            args = dict(agent="opencode", workspace=root, prompt="Choose", request_id="start")
            with self.workspace_mcp(state, "", extra=env) as (_, call):
                error, ids = call("delegate", args)
                self.assertFalse(error, ids)
                row = self.wait_for(call, ids, "pending")
                self.assertEqual(row["question"]["questions"][0]["question"], "Which color?")
                self.assertTrue(row["permission_pending"])
                if approval:
                    ref = dict(session_id=ids['session_id'])
                    request, = call('list_approvals', ref)[1]['approvals']
                    self.assertEqual(request['action']['resources'], ['a.txt'])
                    response = dict(ids, request_id=request['request_id'], decision=approval)
                    body = dict(decision=approval)
                    if approval == 'reject':
                        response['reason'] = body['message'] = 'Keep original'
                    policy.write_text(json.dumps(dict(runtimeModeCeiling='read-only')))
                    self.assertTrue(call('respond_approval', response)[0])
                    policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
                    http_events.register(state)
                    if approval == 'once':
                        server.fail_reply = True
                        self.assertEqual(call('respond_approval', response), (True, dict(status='approval_delivery_failed')))
                        for _ in range(50):
                            waiting = call('list_approvals', ref)[1]['approvals']
                            if waiting: break
                            time.sleep(.05)
                        retry, = waiting
                        self.assertNotEqual(retry['request_id'],response['request_id'])
                        response['request_id'] = retry['request_id']
                    self.assertEqual(call('respond_approval', response), (False, dict(status='resolved', reasonDelivered=approval=='reject')))
                    self.assertEqual(server.posts[2:], [(server.path+'/permission/per_trial/reply', body)] * (2 if approval == 'once' else 1))
                    self.assertTrue(call('respond_approval', response)[0])
                    self.assertEqual(call('inspect_session', ids)[1]['question'], row['question'])
                    self.assertFalse(call('answer_question', dict(ref,request_id='frm_color',answer={'color':'red'}))[0])
                    for _ in range(70):
                        final = call('inspect_session', ids)[1]
                        if final['status'] == 'completed': break
                        time.sleep(.05)
                    self.assertEqual(final['status'], 'completed', final)
                    self.assertEqual(call('list_approvals',ref), (False, {'approvals':[]}))
                    return
                self.assertTrue(call("answer_question",dict(ids,request_id="per_trial",answer={"allow":True}))[0])
                reply = dict(session_id=ids["session_id"], request_id="frm_color", answer={"color": "red"})
                policy.write_text(json.dumps(dict(runtimeModeCeiling='read-only')))
                self.assertTrue(call('answer_question', reply)[0])
            with sqlite3.connect(state / "registry" / "sessions.sqlite") as db:
                saved = json.loads(db.execute("SELECT metadata FROM sessions").fetchone()[0])
                self.assertEqual(saved["requests"]["start"], dict(turn_id=ids["turn_id"], follow=False, runtimeMode="supervised", appliedMode="supervised"))
            if native_status:
                server.state = dict(status=native_status)
            with self.workspace_mcp(state, "", extra=env) as (_, call):
                if native_status:
                    policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
                    self.wait_for(call, ids, native_status)
                    self.assertTrue(call("answer_question", reply)[0])
                    self.assertEqual(len(server.posts), 2)
                    return
                policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
                self.assertEqual(call('delegate', args), (False, ids))
                recovered = self.wait_for(call, ids, "pending")
                self.assertEqual(recovered["question"], row["question"])
                http_events.register(state)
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
                self.assertEqual([(m["author"], m.get("kind"), m["text"]) for m in final["messages"]],
                                 [("Dot", None, "Choose"), ("Agent", "question", "Which color?"),
                                  ("Dot", "question.resolved", '{"color":"red"}'), ("Agent", None, "Done")])
                self.assertEqual(server.posts[2:], [(server.path + "/form/frm_color/reply",
                                                     {"answer": {"color": "red"}})])


if __name__ == "__main__":
    unittest.main()
