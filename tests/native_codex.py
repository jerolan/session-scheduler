import socket, queue, threading, json, sqlite3, tempfile, time, unittest
from pathlib import Path
import http_events

class NativeCodex(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_auto_queues_during_slow_start(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='slow start'))
                args = dict(first, prompt='B', mode='auto', clientRequestId='slow')
                error, receipt = call('follow_up', args)
                self.assertFalse(error, receipt)
                self.assertEqual(receipt['delivery'], 'queued')
                http_events.HttpEvents.wait_queue_end(self, call, receipt)
                self.assertEqual(call('follow_up', args), (False, receipt))
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['slow start', 'B'])

    def test_steer_active_turn(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='active'))
                for mode in ['steer', 'auto']:
                    args = dict(session_id=first['session_id'], mode=mode, prompt=mode, clientRequestId=mode)
                    error, receipt = call('follow_up', args)
                    self.assertFalse(error, receipt)
                    self.assertEqual((receipt['delivery'],receipt['turn_id']), ('steered',first['turn_id']))
                    self.assertEqual(call('follow_up', args), (False, receipt))
                row = http_events.HttpEvents.workspace_session(self, call, first, 'completed')
                self.assertTrue(row['capabilities']['steer'])
                self.assertEqual(row['result'], 'steer auto')
                self.assertEqual(Path(root,'prompts').read_text().splitlines(), ['active'])

    def test_uncertain_promotion(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='active'))
                args = dict(first, mode='queue', prompt='lost ack', clientRequestId='q')
                _, receipt = call('follow_up', args)
                ref = dict(session_id=first['session_id'], message_id=receipt['message_id'])
                error, outcome = call('queue', dict(ref, action='promote_to_steer'))
                self.assertTrue(error)
                self.assertEqual(outcome['status'], 'steer_unconfirmed')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                self.assertEqual(call('follow_up', args), (False, receipt))
                self.assertEqual(call('queue', dict(ref, action='read')), (False, dict(ref, text='lost ack', promotion=outcome)))
                self.assertEqual(call('queue', dict(ref, action='list'))[1]['messages'], [])

    def test_promote_to_steer(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='active'))
                for _ in range(100):
                    row = call('inspect_session', first)[1]
                    if row.get('native_run_id'): break
                    time.sleep(.02)
                self.assertTrue(row['capabilities']['steer'])
                args = dict(session_id=first['session_id'], mode='queue', prompt='promoted', request_id='q')
                _, receipt = call('follow_up', args)
                ref = dict(session_id=first['session_id'], message_id=receipt['message_id'])
                error, promoted = call('queue', dict(ref, action='promote_to_steer'))
                self.assertFalse(error, promoted)
                self.assertEqual(promoted, dict(ref, delivery='steered', turn_id=first['turn_id']))
                self.assertEqual(call('follow_up', args), (False, receipt))
                self.assertEqual(call('queue', dict(first, action='list'))[1]['messages'], [])
                row = http_events.HttpEvents.workspace_session(self, call, first, 'completed')
                self.assertEqual(row['result'], 'promoted')
                self.assertEqual(Path(root,'prompts').read_text().splitlines(), ['active'])

    def test_restart_codex(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='active'))
                for _ in range(100):
                    row = call('inspect_session', first)[1]
                    if row.get('native_run_id'): break
                    time.sleep(.02)
                self.assertTrue(row['capabilities']['steer'])
                args = dict(session_id=first['session_id'], mode='restart', prompt='B', clientRequestId='restart')
                error, receipt = call('follow_up',args)
                self.assertFalse(error, receipt)
                self.assertEqual(receipt['delivery'],'restarted')
                http_events.HttpEvents.wait_queue_end(self, call, receipt)
                self.assertEqual(Path(root,'prompts').read_text().splitlines(), ['active','B'])

    def test_pause_native_recovery_resume_checks_thread(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            scenario = Path(root, 'codex-scenario')
            scenario.write_text('other-head')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='disconnect'))
                row = http_events.HttpEvents.workspace_session(self, call, first, 'unknown')
                self.assertEqual(row['queue_pause'], 'recovery_required')
                _, second = call('follow_up', dict(first, prompt='B'))
                self.assertEqual(second['delivery'], 'queued')
                promote = dict(session_id=first['session_id'], action='promote_to_steer', message_id=second['message_id'])
                self.assertEqual(call('queue', promote), (True, dict(status='no_running_turn')))
                scenario.write_text('own-thread')
                self.assertEqual(call('queue', dict(first, action='resume')), (False, dict(resumed=True)))
                row = http_events.HttpEvents.wait_queue_end(self, call, second)
                self.assertEqual(row.get("unresolved_turn_ids"), [first["turn_id"]])
                self.assertEqual(row["previous_turns"][first["turn_id"]]["status"], "unknown")
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['B'])

    def test_pause_native_failure(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                _, first = call('delegate', dict(agent='codex', workspace=root, prompt='fail'))
                row = http_events.HttpEvents.workspace_session(self, call, first, 'failed')
                self.assertEqual(row['queue_pause'], 'provider_failed')
                _, second = call('follow_up', dict(first, prompt='B'))
                self.assertEqual(second['delivery'], 'queued')
                self.assertEqual(call('queue', dict(first, action='resume')), (False, dict(resumed=True)))
                row = http_events.HttpEvents.wait_queue_end(self, call, second)
                self.assertIsNone(row.get('unavailable_reason'))
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['fail', 'B'])

    def test_queue_fifo_while_waiting_for_approval(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                error, first = call('delegate', dict(agent='codex', workspace=root, prompt='approval'))
                self.assertFalse(error, first)
                ref = dict(session_id=first['session_id'])
                for _ in range(100):
                    approvals = call('list_approvals', ref)[1]['approvals']
                    if approvals: break
                    time.sleep(.02)
                receipts = []
                for prompt in ['B', 'C', 'D']:
                    args = dict(ref, prompt=prompt, mode="queue", request_id=prompt)
                    error, receipt = call('follow_up', args)
                    self.assertFalse(error, receipt)
                    self.assertEqual(receipt['delivery'], 'queued')
                    self.assertEqual(call('follow_up', args), (False, receipt))
                    receipts.append(receipt['message_id'])
                reply = dict(first, request_id=approvals[0]['request_id'], decision='reject')
                self.assertFalse(call('respond_approval', reply)[0])
                row = http_events.HttpEvents.wait_queue_end(self, call, receipt)
                self.assertEqual([m['turn_id'] for m in row['messages'] if m['author'] == 'Dot'],
                                 [first['turn_id'], *receipts])
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['approval', 'B', 'C', 'D'])

    def test_restart_revoked_then_reauthorized(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            policy = Path(root, 'policy.json')
            policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
            env['SESSION_SCHEDULER_ENVIRONMENT_FILE'] = str(policy)
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                error, first = call('delegate', dict(agent='codex', workspace=root, prompt='hold'))
                self.assertFalse(error, first)
                deadline = time.monotonic() + 5
                while not call('inspect_session', first)[1].get('native_run_id'):
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                args = dict(session_id=first['session_id'], prompt='B', mode='queue', clientRequestId='restart')
                error, second = call('follow_up', args)
                self.assertFalse(error, second)
                self.assertEqual(second['delivery'], 'queued')
            policy.write_text(json.dumps(dict(revoked=True)))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                self.assertTrue(call('inspect_session', first)[0])
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['hold'])
                policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
                http_events.HttpEvents.wait_queue_end(self, call, second)
                self.assertEqual(call('follow_up', args), (False, second))
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['hold', 'B'])

    def test_queue_resumes_after_native_turn_is_confirmed_on_restart(self):
        self.check_native_restart(quitting=False)

    def test_quit_now_recovers_before_auto_follow_up(self):
        self.check_native_restart(quitting=True)

    def check_native_restart(self, quitting):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            Path(root, 'codex-scenario').write_text('own-thread')
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with socket.socket() as sock:
                sock.bind(('127.0.0.1', 0))
                port = sock.getsockname()[1]
            with self.workspace_mcp(state, root, extra=env, read_port=port) as (_, call):
                error, first = call('delegate', dict(agent='codex', workspace=root, prompt='hold'))
                self.assertFalse(error, first)
                deadline = time.monotonic() + 5
                while not call('inspect_session', first)[1].get('native_run_id'):
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                if quitting:
                    self.assertEqual(http_events.HttpEvents.quit_remaining(self, port), 1)
                args = dict(session_id=first['session_id'], prompt='B', mode='auto' if quitting else 'queue', clientRequestId='restart')
                error, second = call('follow_up', args)
                self.assertFalse(error, second)
                self.assertEqual(second['delivery'], 'queued')
                self.assertEqual(call('inspect_session', first)[1]['status'], 'running')
            if quitting:
                env['SESSION_SCHEDULER_DESKTOP_START'] = '1'
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                http_events.HttpEvents.wait_queue_end(self, call, second)
                self.assertEqual(call('follow_up', args), (False, second))
                self.assertEqual(Path(root, 'prompts').read_text().splitlines(), ['hold', 'B'])

    def test_command_approval_is_single_use(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            env = dict(SESSION_SCHEDULER_RUNTIME_MODE_CEILING='supervised',
                       SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            receiver = http_events.ThreadingHTTPServer(('127.0.0.1',0), http_events.RecoveringReceiver)
            receiver.attempts = queue.Queue()
            receiver.recovered = threading.Event()
            receiver.recovered.set()
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            self.addCleanup(receiver.server_close)
            self.addCleanup(receiver.shutdown)
            callback = f'http://127.0.0.1:{receiver.server_port}/callback'
            env.update(SESSION_SCHEDULER_CALLBACK_URL=callback, SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1')
            with self.workspace_mcp(state, root, extra=env) as (rpc, call):
                rpc('events/subscribe', dict(name='approval.requested', arguments={},
                    delivery=dict(mode='webhook', url=callback, secret=http_events.SECRET)))
                error, ids = call('delegate', dict(agent='codex', workspace=root, runtimeMode='supervised', prompt='approval'))
                self.assertFalse(error, ids)
                ref = dict(session_id=ids['session_id'])
                for _ in range(100):
                    error, pending = call('list_approvals', ref)
                    self.assertFalse(error, pending)
                    if pending['approvals']: break
                    time.sleep(.02)
                request, = pending['approvals']
                self.assertEqual(request['action']['command'], 'echo test')
                self.assertEqual(request["decisions"], ["reject"])
                self.assertTrue(call("inspect_session", ids)[1]["permission_pending"])
                status, _, _, event, signed = receiver.attempts.get(timeout=5)
                self.assertEqual((status, signed, event['name']), (200, True, 'approval.requested'))
                self.assertEqual(event['data'], dict(ref, turn_id=ids['turn_id'], request_id=request['request_id']))
                self.assertEqual(request['turn_id'], ids['turn_id'])
                reply = dict(ref, turn_id=ids['turn_id'], request_id=request['request_id'], decision='reject', reason='skip')
                self.assertEqual(call('respond_approval', reply), (False, {'status':'resolved','reasonDelivered':False}))
                self.assertEqual(call('respond_approval', reply), (True, {'status':'approval_not_pending'}))
                for _ in range(100):
                    row = call('inspect_session', ids)[1]
                    if row['status'] == 'completed': break
                    time.sleep(.02)
                self.assertEqual(row['status'], 'completed', row)

    def test_file_and_command_have_independent_decisions(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name('codex_fixture.py').resolve()))
            with self.workspace_mcp(state, root, extra=env) as (rpc, call):
                names = {t['name'] for t in rpc('tools/list',{})['tools']}
                self.assertTrue({'list_approvals','respond_approval'} <= names)
                error, ids = call('delegate', dict(agent='codex', workspace=root, prompt='batch'))
                self.assertFalse(error, ids)
                ref = dict(session_id=ids['session_id'])
                for _ in range(100):
                    pending = call('list_approvals',ref)[1]['approvals']
                    if len(pending) == 2: break
                    time.sleep(.02)
                self.assertEqual(len(pending),2)
                edit = next(r for r in pending if r['action'].get('kind') == 'fileChange')
                self.assertEqual(edit['action']['changes'][0]['path'], 'example.txt')
                command = next(r for r in pending if r != edit)
                self.assertNotIn('always',command['decisions'])
                for request, decision in [(command,'once'), (edit,'always')]:
                    reply = dict(ref,turn_id=ids['turn_id'],request_id=request['request_id'],decision=decision)
                    self.assertEqual(call('respond_approval',reply),(False,dict(status='resolved',reasonDelivered=False)))
                final = http_events.HttpEvents.workspace_session(self,call,ids,'completed')
                self.assertEqual(final['result'],'world')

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
                self.assertEqual(call("list_approvals",dict(session_id=sid)), (False,{"approvals":[]}))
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

    def test_removed_workspace_stops_initial_prompt(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, "state")
            state.mkdir(mode=0o700)
            Path(root, "codex-scenario").write_text("remove-at-start")
            env = dict(SESSION_SCHEDULER_CODEX_COMMAND=str(Path(__file__).with_name("codex_fixture.py").resolve()))
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                error, ids = call("delegate", dict(agent="codex", workspace=root, prompt="hello"))
                self.assertFalse(error, ids)
                for _ in range(150):
                    _, row = call("inspect_session", ids)
                    if row["status"] != "running": break
                    time.sleep(.02)
                trace = Path(root, "methods").read_text()
                self.assertIn("thread/start", trace)
                self.assertNotIn("turn/start", trace)
                self.assertEqual(row["status"], "cancelled")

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
                if op == "follow_up":
                    with sqlite3.connect(state / "registry/sessions.sqlite") as db:
                        db.execute("UPDATE sessions SET metadata=json_set(metadata, '$.codex_handoff', 'old', '$.workspace_access', 'old')")
                with self.workspace_mcp(state, root, extra=extra) as (_, call):
                    if op == "follow_up":
                        error, restored = call("inspect_session", ids)
                        self.assertFalse(error, restored)
                        self.assertNotIn("codex_handoff", restored)
                        self.assertNotIn("workspace_access", restored)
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
