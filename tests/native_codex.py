import json, sqlite3, tempfile, time, unittest
from pathlib import Path
import http_events

def handoff(root):
    return {"workspace": root, "turn_id": "finished", "settings": {
        "model": "fixture", "modelProvider": "openai", "sandbox": {"type":"readOnly","networkAccess":False},
        "approvalPolicy":"on-request", "approvalsReviewer":None, "reasoningEffort":"medium",
        "serviceTier":None, "disabledPluginIds":[], "activePermissionProfile":None}}

class NativeCodex(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_exact_handoff_without_workspace_write_permissions(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            other = path / "other"
            other.mkdir()
            policy = path / "grant.json"
            trace = path / "methods"
            scenario = path / "codex-scenario"
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)
            release = handoff(root)
            grant = {"workspaces":[root,str(other)], "codex_handoffs":{"native-thread":release}}
            def save(case="closed"):
                trace.write_text("")
                scenario.write_text(case)
                policy.write_text(json.dumps(grant))
            save()
            with self.workspace_mcp(state, "", extra=extra) as (rpc, call):
                rpc("tools/call", {"name":"import_session","arguments":args}, authenticated=False)
                for name, bad in [("delegate",dict(args,prompt="hello")),
                                  ("import_session",dict(args,workspace=str(other))),
                                  ("import_session",dict(args,native_session_id="foreign")),
                                  ("approve_workspace",args),("revoke_workspace",args)]:
                    self.assertTrue(call(name,bad)[0])
                self.assertEqual(trace.read_text(),"")
                error, row = call("import_session",args)
                self.assertFalse(error,row)
                sid = row["session_id"]
                follow = dict(session_id=sid,prompt="hello",request_id="one")
                self.assertTrue(call("follow_up",dict(follow,continue_session_id=sid))[0])
                # Another real registry row in the same workspace cannot borrow the grant.
                grant["codex_handoffs"]["second-thread"] = handoff(root)
                save()
                error, second = call("import_session",dict(args,native_session_id="second-thread"))
                self.assertFalse(error,second)
                release["continue_session_id"] = second["session_id"]
                save()
                self.assertTrue(call("follow_up",follow)[0])
                self.assertTrue(call("follow_up",dict(follow,session_id=second["session_id"]))[0])
                self.assertNotIn("thread/resume",trace.read_text())
                del grant["codex_handoffs"]["second-thread"]
                release["continue_session_id"] = sid
                save()
                self.assertTrue(call("delegate",dict(args,prompt="hello"))[0])
                self.assertTrue(call("reconnect_session",follow)[0])
                self.assertTrue(call("reconcile_session",follow)[0])
                self.assertTrue(call("follow_up",dict(follow,session_id="other"))[0])
                for case in ("model-change","provider-change","effort-change","sandbox-change",
                             "approval-change","revoke-resume","revoke-read"):
                    save(case)
                    self.assertTrue(call("follow_up",follow)[0],case)
                    self.assertNotIn("turn/start",trace.read_text(),case)
                save()
                policy.write_text('{"revoked":true}')
                self.assertTrue(call("follow_up",follow)[0])
                self.assertEqual(trace.read_text(),"")
                save()
                error, ids = call("follow_up",follow)
                self.assertFalse(error,ids)
                for _ in range(150):
                    _, result = call("inspect_session",ids)
                    if result["status"] == "completed": break
                    time.sleep(.02)
                self.assertEqual(result["status"],"completed")
                self.assertEqual(call("follow_up",follow),(False,ids))
                self.assertTrue(call("follow_up",dict(follow,request_id="two"))[0])
                self.assertEqual(trace.read_text().count("turn/start"),1)
                self.assertNotIn("native_settings",result)
                # A broad continuation grant must not resurrect a revoked import,
                # including through a previously successful idempotency key.
                policy.write_text(json.dumps({"workspaces":[root],"continue":True}))
                self.assertTrue(call("follow_up",follow)[0])
                self.assertTrue(call("import_session",args)[0])

    def test_archived_thread_is_readable_but_must_not_be_resumed(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            trace = path / "methods"
            release = handoff(root)
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)
            extra = {"SESSION_SCHEDULER_ACCESS_FILE":str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND":str(Path(__file__).with_name("codex_fixture.py").resolve())}

            def prepare(case):
                trace.write_text("")
                (path / "codex-scenario").write_text(case)
                policy.write_text(json.dumps({"workspaces":[root],"codex_handoffs":{"native-thread":release}}))

            with self.workspace_mcp(state,"",extra=extra) as (_,call):
                for case, status in [("archived","codex_thread_archived"),
                                     ("missing-index","codex_index_unverified"),
                                     ("unrelated-index","codex_index_unverified"),
                                     ("revoke-list","access_denied")]:
                    prepare(case)
                    self.assertEqual(call("import_session",args),(True,{"status":status}),case)
                    if case == "revoke-list":
                        self.assertEqual(call("list_sessions",{}),(True,{"status":"access_denied"}))
                    else:
                        self.assertEqual(call("list_sessions",{}),(False,[]))
                    self.assertLessEqual(set(trace.read_text().splitlines()),
                                         {"initialize","initialized","thread/read","thread/list"})
                prepare("closed")
                self.assertEqual(call("list_sessions",{}),(False,[]))
                error, row = call("import_session",args)
                self.assertFalse(error,row)
                release["continue_session_id"] = row["session_id"]
                prepare("archived")
                self.assertEqual(call("follow_up",dict(session_id=row["session_id"],prompt="hello")),
                                 (True,{"status":"codex_thread_archived"}))
                self.assertEqual(trace.read_text().splitlines(),
                                 ["initialize","initialized","thread/read","thread/list","thread/list"])

    def test_first_resume_cannot_define_its_own_policy(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            args = dict(agent="codex", native_session_id="native-thread",workspace=root)
            extra = {"SESSION_SCHEDULER_ACCESS_FILE":str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND":str(Path(__file__).with_name("codex_fixture.py").resolve())}
            with self.workspace_mcp(state,"",extra=extra) as (_,call):
                (path/"methods").write_text("")
                (path/"codex-scenario").write_text("sandbox-change")
                policy.write_text(json.dumps({"workspaces":[root],"start":True,
                    "codex_handoffs":{"native-thread":"finished"}}))
                self.assertTrue(call("import_session",args)[0],"no original baseline")
                self.assertEqual((path/"methods").read_text(),"")
                incomplete = handoff(root)
                del incomplete["settings"]["approvalPolicy"]
                policy.write_text(json.dumps({"workspaces":[root],"codex_handoffs":{"native-thread":incomplete}}))
                self.assertTrue(call("import_session",args)[0])
                self.assertEqual((path/"methods").read_text(),"")
                for case in ("sandbox-change","approval-change","effort-change","model-change","provider-change"):
                    (path/"codex-scenario").write_text(case)
                    policy.write_text(json.dumps({"workspaces":[root],"start":True,
                        "codex_handoffs":{"native-thread":handoff(root)}}))
                    self.assertEqual(call("import_session",args),(True,{"status":"codex_settings_changed"}),case)
                    self.assertEqual(call("list_sessions",{}),(False,[]))
                self.assertNotIn("turn/start",(path/"methods").read_text())
                self.assertEqual((path/"methods").read_text().count("thread/resume"),5)

    def test_attach_and_retry_one_turn(self):
        with tempfile.TemporaryDirectory() as root:
            state=Path(root,'state')
            state.mkdir(mode=0o700)
            policy=Path(root,'grant.json')
            release = handoff(root)
            grant = {"workspaces":[root], "codex_handoffs":{"native-thread":release}}
            policy.write_text(json.dumps(grant))
            extra={'SESSION_SCHEDULER_ACCESS_FILE':str(policy),
                   'SESSION_SCHEDULER_CODEX_COMMAND':str(Path(__file__).resolve().with_name('codex_fixture.py'))}
            args=dict(agent='codex',native_session_id='native-thread',workspace=root)
            with self.workspace_mcp(state,'',extra=extra) as (_,call):
                self.assertTrue(call('import_session',dict(args,native_session_id='wrong-workspace'))[0])
                error,row=call('import_session',args)
                self.assertFalse(error,row)
                sid=row['session_id']
                self.assertEqual(call('import_session',args)[1]['session_id'],sid)
                release["continue_session_id"] = sid
                policy.write_text(json.dumps(grant))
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
            policy.write_text(json.dumps({"workspaces":[root],"codex_handoffs":{"external-session":handoff(root)}}))
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy)}
            args = dict(agent="codex", native_session_id="external-session", workspace=root)
            for command in (None, str(Path(root, "missing-codex"))):
                if command:
                    extra["SESSION_SCHEDULER_CODEX_COMMAND"] = command
                with self.workspace_mcp(state, "", extra=extra) as (_, call):
                    self.assertEqual(call("import_session", args), (True, {"status": "attach_unavailable"}))

    def test_owned_thread_survives_restart_without_an_external_handoff(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            policy.write_text(json.dumps({"workspaces":[root], "start":True, "continue":True}))
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            (path / "codex-scenario").write_text("own-thread")
            args = dict(agent="codex", workspace=root, prompt="hello")
            for op in ("delegate", "follow_up"):
                with self.workspace_mcp(state, "", extra=extra) as (_, call):
                    error, ids = call(op, args)
                    self.assertFalse(error, ids)
                    for _ in range(150):
                        _, row = call("inspect_session", ids)
                        if row["status"] == "completed":
                            break
                        time.sleep(.02)
                    self.assertEqual(row["status"], "completed")
                    self.assertEqual(row["native_session_id"], "native-thread")
                    args = dict(session_id=ids["session_id"], prompt="hello")
            self.assertEqual((path / "methods").read_text().count("thread/resume"), 1)

    def test_legacy_import_needs_local_release_even_after_a_completed_turn(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            grant = {"workspaces": [root], "start": True, "continue": True}
            policy.write_text(json.dumps(grant))
            extra = {"SESSION_SCHEDULER_ACCESS_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)
            with self.workspace_mcp(state, "", extra=extra):
                pass
            # Synthetic rows matching the two pre-handoff persistence formats.
            with sqlite3.connect(state / "registry" / "sessions.sqlite") as db:
                native = dict(args, session_id="legacy", native_adapter=True, native_run_id="finished",
                              turn_id="prior", status="completed", messages=[], requests={}, archived=False)
                native["native_settings"] = handoff(root)["settings"]
                acp = dict(agent="codex", session_id="legacy-acp", acp_session_id="foreign",
                           workspace=root, native_id_verified=True, status="idle", archived=False)
                for row in (native, acp):
                    db.execute("INSERT INTO sessions VALUES (?,?)", (row["session_id"], json.dumps(row)))
            (path / "codex-scenario").write_text("closed")
            trace = path / "methods"
            trace.write_text("")
            with self.workspace_mcp(state, "", extra=extra) as (_, call):
                self.assertTrue(call("follow_up", dict(session_id="legacy",prompt="hello"))[0])
                self.assertNotIn("thread/resume", trace.read_text())
                self.assertTrue(call("import_session", args)[0])
                for op in ("follow_up","reconnect_session","reconcile_session"):
                    self.assertEqual(call(op, dict(session_id="legacy-acp",prompt="hello")),
                                     (True, {"status":"attach_unavailable"}))
                grant["codex_handoffs"] = {"native-thread":handoff(root)}
                policy.write_text(json.dumps(grant))
                error, adopted = call("import_session", args)
                self.assertFalse(error, adopted)
                self.assertEqual(adopted["session_id"], "legacy")
                self.assertEqual(trace.read_text().count("thread/resume"), 1)
                grant["codex_handoffs"]["native-thread"]["turn_id"] = "other"
                policy.write_text(json.dumps(grant))
                self.assertTrue(call("import_session", args)[0])
                self.assertTrue(call("follow_up", dict(session_id="legacy",prompt="hello"))[0])
                self.assertEqual(trace.read_text().count("thread/resume"), 1)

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
                grant["codex_handoffs"] = {"native-thread": handoff(root)}
                for case in ("secondary-reader", "active", "in-progress", "partial",
                             "missing-close", "invalid-close", "empty", "other-head", "revoke-read",
                             "no-items", "no-view", "duplicate", "older-incomplete"):
                    prepare(case)
                    error, _ = call("import_session", args)
                    self.assertIn("thread/read", trace.read_text().splitlines(), case)
                    self.assertEqual((error, commands()), (True, []), case)
                for case in ("cold-on-resume", "changed-on-resume", "partial-on-resume", "revoke-resume", "resume-error"):
                    prepare(case)
                    reason = {"resume-error":"codex_resume_failed", "cold-on-resume":"codex_not_idle", "changed-on-resume":"codex_history_changed",
                              "partial-on-resume":"codex_resume_invalid", "revoke-resume":"access_denied"}[case]
                    self.assertEqual(call("import_session", args),(True,{"status":reason}),case)
                    self.assertEqual(commands(), ["thread/resume"], case)
                for case in ("writer-on-resume", "other-writer", "wrong-code", "writer-suffix"):
                    prepare(case)
                    status = "codex_writer_active" if case == "writer-on-resume" else "codex_resume_failed"
                    self.assertEqual(call("import_session", args), (True, {"status": status}), case)
                    self.assertEqual(commands(), ["thread/resume"], case)
                grant.pop("codex_handoffs")
                prepare("closed")
                self.assertTrue(call("import_session", dict(args, codex_handoffs={"native-thread":"finished"}))[0])
                self.assertEqual(commands(), [])
                grant["codex_handoffs"] = {"native-thread": handoff(root)}
                prepare("closed")
                error, row = call("import_session", args)
                self.assertFalse(error, row)
                self.assertEqual(commands(), ["thread/resume"])
                sid = row["session_id"]
                grant.pop("codex_handoffs")
                prepare("closed")
                self.assertTrue(call("follow_up", dict(session_id=sid, prompt="hello"))[0])
                self.assertEqual(commands(), [])
                grant["codex_handoffs"] = {"native-thread": handoff(root)}
                grant["codex_handoffs"]["native-thread"]["continue_session_id"] = sid
            with self.workspace_mcp(state, "", extra=extra) as (_, call):
                for case in ("secondary-reader", "active", "other-head", "revoke-read", "cold-on-resume",
                             "busy-on-resume", "partial-on-resume", "changed-on-resume", "revoke-resume", "writer-on-resume", "closed"):
                    prepare(case)
                    error, reply = call("follow_up", dict(session_id=sid, prompt="hello", request_id=case))
                    self.assertEqual(error, case != "closed", case)
                    if case == "writer-on-resume":
                        self.assertEqual(reply, {"status": "codex_writer_active"})
                    if not error:
                        for _ in range(150):
                            denied, result = call("inspect_session", reply)
                            if denied or result["status"] not in ("running", "completion_pending"):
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
