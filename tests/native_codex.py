import json, tempfile, time, unittest
from pathlib import Path
import http_events

class NativeCodex(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_attach_and_retry_one_turn(self):
        with tempfile.TemporaryDirectory() as root:
            state=Path(root,'state')
            state.mkdir(mode=0o700)
            policy=Path(root,'grant.json')
            policy.write_text(json.dumps({'workspaces':[root],'start':True,'continue':True,'codex_handoffs':{'native-thread':'finished'}}))
            extra={'SESSION_SCHEDULER_ACCESS_FILE':str(policy),
                   'SESSION_SCHEDULER_CODEX_COMMAND':str(Path(__file__).resolve().with_name('codex_fixture.py'))}
            args=dict(agent='codex',native_session_id='native-thread',workspace=root)
            with self.workspace_mcp(state,'',extra=extra) as (_,call):
                self.assertTrue(call('import_session',dict(args,native_session_id='wrong-workspace'))[0])
                error,row=call('import_session',args)
                self.assertFalse(error,row)
                sid=row['session_id']
                self.assertEqual(call('import_session',args)[1]['session_id'],sid)
                follow=dict(session_id=sid,prompt='hello',request_id='first')
                error,ids=call('follow_up',follow)
                self.assertFalse(error,ids)
                for _ in range(100):
                    _,row=call('inspect_session',ids)
                    if row['status']=='completed':break
                    time.sleep(.03)
                self.assertEqual(row['status'],'completed',row)
                self.assertEqual([m['author'] for m in row['messages']],['User','Agent','Dot','Agent'])
                self.assertNotIn('native_settings',row)
                # The original release cannot authorize an older head once we have
                # a confirmed native turn of our own.
                self.assertTrue(call('follow_up', dict(follow, request_id='stale-head'))[0])
            with self.workspace_mcp(state,'',extra=extra) as (_,call):
                self.assertEqual(call('follow_up',follow),(False,ids))
                self.assertEqual(call('inspect_session',ids)[1]['messages'],row['messages'])

    def test_scoped_import_does_not_fall_back_to_acp(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            policy = Path(root, "grant.json")
            policy.write_text(json.dumps({"workspaces": [root], "start": True}))
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy)}
            args = dict(agent="codex", native_session_id="external-session", workspace=root)
            for command in (None, str(Path(root, "missing-codex"))):
                if command:
                    extra["SESSION_SCHEDULER_CODEX_COMMAND"] = command
                with self.workspace_mcp(state, "", extra=extra) as (_, call):
                    self.assertEqual(call("import_session", args), (True, {"status": "attach_unavailable"}))

    def test_cold_reader_cannot_take_a_live_thread(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            scenario = path / "codex-scenario"
            trace = path / "methods"
            grant = {"workspaces": [root], "start": True, "continue": True}
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)

            def prepare(case):
                trace.write_text("")
                scenario.write_text(case)
                policy.write_text(json.dumps(grant))

            def commands():
                return [m for m in trace.read_text().splitlines() if m in ("thread/resume", "turn/start")]

            with self.workspace_mcp(state, "", extra=extra) as (_, call):
                grant["codex_handoffs"] = {"native-thread": "finished"}
                for case in ("secondary-reader", "active", "in-progress", "partial",
                             "missing-close", "invalid-close", "empty", "other-head", "revoke-read",
                             "no-items", "no-view", "duplicate", "older-incomplete"):
                    prepare(case)
                    error, _ = call("import_session", args)
                    self.assertIn("thread/read", trace.read_text().splitlines(), case)
                    self.assertEqual((error, commands()), (True, []), case)
                for case in ("cold-on-resume", "changed-on-resume", "partial-on-resume", "revoke-resume"):
                    prepare(case)
                    self.assertTrue(call("import_session", args)[0], case)
                    self.assertEqual(commands(), ["thread/resume"], case)
                grant.pop("codex_handoffs")
                prepare("closed")
                self.assertTrue(call("import_session", dict(args, codex_handoffs={"native-thread":"finished"}))[0])
                self.assertEqual(commands(), [])
                grant["codex_handoffs"] = {"native-thread": "finished"}
                prepare("closed")
                error, row = call("import_session", args)
                self.assertFalse(error, row)
                self.assertEqual(commands(), ["thread/resume"])
                sid = row["session_id"]
                grant.pop("codex_handoffs")
                prepare("closed")
                self.assertTrue(call("follow_up", dict(session_id=sid, prompt="hello"))[0])
                self.assertEqual(commands(), [])
                grant["codex_handoffs"] = {"native-thread": "finished"}
            with self.workspace_mcp(state, "", extra=extra) as (_, call):
                for case in ("secondary-reader", "active", "other-head", "revoke-read", "cold-on-resume",
                             "busy-on-resume", "partial-on-resume", "changed-on-resume", "revoke-resume", "closed"):
                    prepare(case)
                    error, reply = call("follow_up", dict(session_id=sid, prompt="hello", request_id=case))
                    self.assertEqual(error, case != "closed", case)
                    if not error:
                        for _ in range(150):
                            denied, result = call("inspect_session", reply)
                            if denied or result["status"] != "running":
                                break
                            time.sleep(.02)
                    expected = ["thread/resume"] if case.endswith("resume") else []
                    if case == "closed":
                        self.assertFalse(denied)
                        self.assertEqual(result["status"], "completed")
                        self.assertEqual([m["author"] for m in result["messages"]], ["User", "Agent", "Dot", "Agent"])
                        self.assertNotIn("codex_handoff", result)
                        expected = ["thread/resume", "turn/start"]
                    self.assertEqual(commands(), expected, case)

if __name__=='__main__':unittest.main()
