import json, sqlite3, tempfile, time, unittest
from pathlib import Path
import http_events

class NativeCodex(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_codex_runtime_modes(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access',
                       SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                ids = None
                for mode, sandbox, policy, reviewer in [
                    ('full-access', 'dangerFullAccess', 'never', 'user'),
                    ('supervised', 'readOnly', 'untrusted', 'user'),
                    ('auto-accept-edits', 'workspaceWrite', 'on-request', 'user'),
                    ('auto', 'workspaceWrite', 'on-request', 'auto_review'),
                ]:
                    args = dict(session_id=ids['session_id']) if ids else dict(agent='codex', workspace=root)
                    error, ids = call('follow_up' if ids else 'delegate', dict(args, prompt='hello', runtimeMode=mode))
                    self.assertFalse(error, ids)
                    self.assertEqual(ids['runtimeMode'], mode)
                    for _ in range(100):
                        row = call('inspect_session', ids)[1]
                        if row['status'] == 'completed': break
                        time.sleep(.02)
                    self.assertEqual(row['status'], 'completed', row)
                    self.assertEqual(row['runtimeMode'], mode)
                    params = json.loads(Path(root, 'turn.json').read_text())
                    expected = dict(type=sandbox)
                    if sandbox != 'dangerFullAccess': expected.update(networkAccess=False)
                    if sandbox == 'workspaceWrite': expected.update(writableRoots=[], excludeSlashTmp=False, excludeTmpdirEnvVar=False)
                    self.assertEqual(params['sandboxPolicy'], expected)
                    self.assertEqual(params['approvalPolicy'], policy)
                    self.assertEqual(params['approvalsReviewer'], reviewer)
                # A restored policy must match exactly, including the network restriction.
                params['sandboxPolicy']['networkAccess'] = True
                Path(root, 'turn.json').write_text(json.dumps(params))
                self.assertEqual(call('follow_up', dict(session_id=ids['session_id'], prompt='hello', runtimeMode='supervised')),
                                 (True, {'status':'codex_settings_changed'}))
                self.assertEqual(call('inspect_session', ids)[1]['turn_id'], ids['turn_id'])

    def test_archived_thread_is_readable_but_must_not_be_resumed(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            trace = path / "methods"
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)
            extra = {"SESSION_SCHEDULER_ENVIRONMENT_FILE":str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND":str(Path(__file__).with_name("codex_fixture.py").resolve())}

            def prepare(case):
                trace.write_text("")
                (path / "codex-scenario").write_text(case)
                policy.write_text(json.dumps({"runtimeModeCeiling":"supervised"}))

            with self.workspace_mcp(state,root,extra=extra) as (_,call):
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
                prepare("archived")
                self.assertEqual(call("follow_up",dict(session_id=row["session_id"],prompt="hello")),
                                 (True,{"status":"codex_thread_archived"}))
                self.assertEqual(trace.read_text().splitlines(),
                                 ["initialize","initialized","thread/read","thread/list","thread/list"])

    def test_attach_and_retry_one_turn(self):
        with tempfile.TemporaryDirectory() as root:
            state=Path(root,'state')
            state.mkdir(mode=0o700)
            policy=Path(root,'grant.json')
            grant = {"runtimeModeCeiling":"auto-accept-edits"}
            policy.write_text(json.dumps(grant))
            extra={'SESSION_SCHEDULER_ENVIRONMENT_FILE':str(policy),
                   'SESSION_SCHEDULER_CODEX_COMMAND':str(Path(__file__).resolve().with_name('codex_fixture.py'))}
            args=dict(agent='codex',native_session_id='native-thread',workspace=root)
            with self.workspace_mcp(state,root,extra=extra) as (_,call):
                self.assertTrue(call('import_session',dict(args,native_session_id='wrong-workspace'))[0])
                error,row=call('import_session',args)
                self.assertFalse(error,row)
                sid=row['session_id']
                self.assertEqual(call('import_session',args)[1]['session_id'],sid)
                follow=dict(session_id=sid,prompt='hello',request_id='first')
                error,ids=call('follow_up',follow)
                self.assertFalse(error,ids)
                self.assertEqual(call("follow_up",dict(follow,runtimeMode="auto",request_id="first"))[1]["status"], "runtime_mode_exceeds_ceiling")
                self.assertEqual(call("follow_up",dict(follow,runtimeMode="auto-accept-edits")),(True,{"status":"request_conflict"}))
                for _ in range(100):
                    _,row=call('inspect_session',ids)
                    if row['status']=='completed':break
                    time.sleep(.03)
                self.assertEqual(row['status'],'completed',row)
                self.assertEqual([m['author'] for m in row['messages']],['User','Agent','Dot','Agent'])
                self.assertNotIn('native_settings',row)
                self.assertTrue(call('follow_up', dict(follow, request_id='stale-head'))[0])
            with self.workspace_mcp(state,root,extra=extra) as (_,call):
                self.assertEqual(call('follow_up',follow),(False,ids))
                self.assertEqual(call('inspect_session',ids)[1]['messages'],row['messages'])

    def test_scoped_import_does_not_fall_back_to_acp(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            policy = Path(root, "grant.json")
            policy.write_text(json.dumps({"runtimeModeCeiling":"supervised"}))
            extra = {"SESSION_SCHEDULER_ENVIRONMENT_FILE": str(policy)}
            args = dict(agent="codex", native_session_id="external-session", workspace=root)
            for command in (None, str(Path(root, "missing-codex"))):
                if command:
                    extra["SESSION_SCHEDULER_CODEX_COMMAND"] = command
                with self.workspace_mcp(state, root, extra=extra) as (_, call):
                    self.assertEqual(call("import_session", args), (True, {"status": "attach_unavailable"}))

    def test_owned_thread_survives_restart_with_registry(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            policy.write_text(json.dumps({"runtimeModeCeiling":"supervised"}))
            extra = {"SESSION_SCHEDULER_ENVIRONMENT_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            (path / "codex-scenario").write_text("own-thread")
            args = dict(agent="codex", workspace=root, prompt="hello")
            for op in ("delegate", "follow_up"):
                with self.workspace_mcp(state, root, extra=extra) as (_, call):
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

    def test_cold_reader_cannot_take_a_live_thread(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            state = path / "state"
            state.mkdir(mode=0o700)
            policy = path / "grant.json"
            scenario = path / "codex-scenario"
            trace = path / "methods"
            grant = {"runtimeModeCeiling":"supervised"}
            extra = {"SESSION_SCHEDULER_ENVIRONMENT_FILE": str(policy),
                     "SESSION_SCHEDULER_CODEX_COMMAND": str(Path(__file__).with_name("codex_fixture.py").resolve())}
            args = dict(agent="codex", native_session_id="native-thread", workspace=root)

            def prepare(case):
                trace.write_text("")
                scenario.write_text(case)
                policy.write_text(json.dumps(grant))

            def commands():
                return [m for m in trace.read_text().splitlines() if m in ("thread/resume", "turn/start")]

            with self.workspace_mcp(state, root, extra=extra) as (_, call):
                for case in ("secondary-reader", "active", "in-progress", "partial",
                             "missing-close", "invalid-close", "empty", "revoke-read",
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
                prepare("closed")
                error, row = call("import_session", args)
                self.assertFalse(error, row)
                self.assertEqual(commands(), ["thread/resume"])
                sid = row["session_id"]
            with self.workspace_mcp(state, root, extra=extra) as (_, call):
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
                        expected = ["thread/resume", "turn/start"]
                    self.assertEqual(commands(), expected, case)

if __name__=='__main__':unittest.main()
