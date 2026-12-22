import base64, hashlib, hmac, http.client, json, os, queue, socket, sqlite3, subprocess, tempfile, threading, time, unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
BIN = str(Path(__file__).resolve().parents[1] / 'target/debug/session-scheduler')
FIXTURE = str(Path(__file__).resolve().parent / 'acp_fixture.py')
KEY = b'0123456789abcdef0123456789abcdef'
SECRET = 'whsec_' + base64.b64encode(KEY).decode()
class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        body=self.rfile.read(int(self.headers['Content-Length']))
        ident=self.headers['webhook-id']; timestamp=self.headers['webhook-timestamp']
        signature=base64.b64encode(hmac.new(KEY, ident.encode()+b'.'+timestamp.encode()+b'.'+body, hashlib.sha256).digest()).decode()
        self.server.messages.put((json.loads(body), self.headers.get('webhook-signature'), 'v1,'+signature, self.headers.get('X-MCP-Subscription-Id')))
        payload=json.loads(body)
        if hasattr(self.server, 'acknowledge'):
            self.server.acknowledge.wait(5)
        response=json.dumps({'challenge': 'wrong' if self.server.wrong else payload.get('challenge')}).encode()
        self.send_response(getattr(self.server, 'response_status', 200))
        self.send_header('Content-Length',str(len(response))); self.end_headers(); self.wfile.write(response)
    def log_message(self, *args): pass
class RecoveringReceiver(Receiver):
    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        payload = json.loads(body)
        if payload.get('type') == 'verification':
            status = 200
            response = json.dumps({'challenge': payload['challenge']}).encode()
        else:
            status = 200 if self.server.recovered.is_set() else self.server.failure_status
            response = b''
            event_id = self.headers['webhook-id']
            timestamp = self.headers['webhook-timestamp']
            digest = hmac.digest(KEY, f'{event_id}.{timestamp}.'.encode() + body, 'sha256')
            expected_signature = 'v1,' + base64.b64encode(digest).decode()
            signed = hmac.compare_digest(self.headers.get('webhook-signature', ''), expected_signature)
        self.send_response(status)
        self.send_header('Content-Length', str(len(response)))
        self.end_headers()
        self.wfile.write(response)
        if payload.get('type') != 'verification':
            self.server.attempts.put((status, event_id, self.headers['X-MCP-Subscription-Id'], payload, signed))


def register(state, *paths):
    Path(state, 'workspaces.json').write_text(json.dumps([
        dict(name=Path(path).name, path=str(Path(path).resolve())) for path in paths]))
    Path(state, "workspaces.json").chmod(0o600)

def turn_ref(reply):
    return {key: reply[key] for key in ('session_id', 'turn_id')}


class HttpEvents(unittest.TestCase):
    def test_import_native_session_is_scoped_durable_and_nonexecuting(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            other = Path(root, 'other'); other.mkdir()
            alias = Path(root, 'alias'); alias.symlink_to(project, target_is_directory=True)
            native = 'ses_outside'
            (project / 'reconciliation-session').write_text(json.dumps({'session': native, 'request': None}))
            (project / 'reconciliation-state').write_text('busy')
            args = {'agent': 'opencode', 'native_session_id': native, 'workspace': str(project)}
            configured = os.pathsep.join(map(str, (project, other)))
            with self.workspace_mcp(state, configured) as (rpc, call):
                self.assertIn('import_session', [t['name'] for t in rpc('tools/list', {})['tools']])
                rpc('tools/call', {'name': 'import_session', 'arguments': args}, authenticated=False)
                self.assertEqual(call('list_sessions', {}), (False, []))
                with ThreadPoolExecutor(max_workers=4) as pool:
                    imports = list(pool.map(lambda _: call('import_session', args), range(4)))
                error, imported = imports[0]
                self.assertFalse(error, imported)
                self.assertEqual(imports, [(False, imported)] * 4)
                session_id = {'session_id': imported['session_id']}
                self.assertEqual(imported['status'], 'pending_confirmation')
                self.assertEqual(call('import_session', dict(args, workspace=str(alias))), (False, imported))
                self.assertEqual(call('import_session', dict(args, native_session_id='ses_missing')),
                                 (True, {'status': 'native_session_not_found'}))
                self.assertEqual(call('import_session', dict(args, workspace=str(other))),
                                 (True, {'status': 'native_session_not_found'}))
                self.assertTrue(call('import_session', dict(args, native_session_id=' '))[0])
                self.assertTrue(call('import_session', dict(args, agent='unknown'))[0])
                self.assertEqual(len(call('list_sessions', {})[1]), 1)
                for tool, extra in (('follow_up', {'prompt': 'blocked prompt'}), ('reconnect_session', {})):
                    self.assertTrue(call(tool, dict(session_id, **extra))[0])

            # Simulate pending references from before provider verification was required.
            with sqlite3.connect(state / 'registry' / 'sessions.sqlite') as registry:
                metadata, = registry.execute('SELECT metadata FROM sessions WHERE id = ?',
                                             (imported['session_id'],)).fetchone()
                legacy = json.loads(metadata)
                del legacy['native_id_verified']
                registry.execute('UPDATE sessions SET metadata = ? WHERE id = ?',
                                 (json.dumps(legacy), imported['session_id']))
                rejected = dict(legacy, session_id='legacy-missing', acp_session_id='ses_missing')
                registry.execute('INSERT INTO sessions VALUES (?, ?)',
                                 (rejected['session_id'], json.dumps(rejected)))

            with self.workspace_mcp(state, configured) as (_, call):
                self.assertEqual(call('import_session', args), (False, imported))
                self.assertEqual(call('import_session', dict(args, native_session_id='ses_missing')),
                                 (True, {'status': 'native_session_not_found'}))
                self.assertEqual(call('inspect_session', {'session_id': 'legacy-missing'})[1]['status'],
                                 'pending_confirmation')
                self.assertIn(dict(session_id, workspace=str(project), turn_id=None,
                                   status='pending_confirmation'), call('list_sessions', {})[1])
                error, record = call('inspect_session', session_id)
                self.assertFalse(error)
                self.assertEqual(record['agent'], 'opencode')
                self.assertEqual(record['acp_session_id'], native)
                self.assertEqual(record['status'], 'pending_confirmation')
                self.assertIsNone(record['turn_id'])
                self.assertIsNone(record['stop_reason'])
                self.assertEqual(record['history'], [])
                self.assertFalse((project / 'reconciliation-prompts').exists())
                register(state)
                self.assertEqual(call('import_session', args),
                                 (True, {'status': 'workspace_not_registered', 'workspace': str(project)}))

    def test_import_requires_matching_workspace_and_handles_listing_pages(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            calls = Path(root, 'calls')
            adapter = Path(root, 'adapter')
            adapter.write_text("""#!/usr/bin/python3
import json, sys
from pathlib import Path
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    with Path(%r).open('a') as log:
        print(method, file=log)
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}}}}
    elif method == 'session/list':
        if request['params'].get('cursor') == 'second':
            result = {'sessions': [{'sessionId': 'ses_external', 'cwd': str(Path.cwd())}]}
        else:
            result = {'sessions': [{'sessionId': 'ses_external', 'cwd': '/wrong'}], 'nextCursor': 'second'}
    else:
        raise RuntimeError('unexpected request')
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
""" % str(calls))
            adapter.chmod(0o700)
            with self.workspace_mcp(state, project, adapter) as (_, call):
                error, imported = call('import_session', {
                    'agent': 'opencode', 'native_session_id': 'ses_external', 'workspace': str(project),
                })
                self.assertFalse(error, imported)
                self.assertEqual(imported['status'], 'pending_confirmation')
                self.assertEqual(calls.read_text().splitlines(), ['initialize', 'session/list', 'session/list'])

    def test_import_preserves_observed_outcome_without_emitting_turn_events(self):
        with self.recovery_mcp() as (state, call, expect_event, receiver):
            error, ids = call('delegate', {'workspace': state, 'prompt': 'hello'})
            self.assertFalse(error)
            expect_event('turn.completed', ids, 'end_turn')
            observed = self.workspace_session(call, ids, 'completed')
            args = {'agent': 'codex', 'workspace': state,
                    'native_session_id': observed['acp_session_id']}
            self.assertEqual(call('import_session', args),
                             (False, {'session_id': ids['session_id'], 'status': 'completed'}))
            self.assertEqual(call('inspect_session', ids), (False, observed))
            Path(state, 'reconciliation-session').write_text(json.dumps({'session': 'external-session', 'request': None}))
            error, imported = call('import_session', dict(args, native_session_id='external-session'))
            self.assertFalse(error, imported)
            self.assertEqual(imported['status'], 'pending_confirmation')
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=.5)

    def test_session_registry_survives_restart(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            with self.workspace_mcp(state, project) as (_, call):
                error, ids = call('delegate', {'workspace':str(project), 'prompt':'private-prompt-sentinel'})
                self.assertFalse(error)
                finished = self.workspace_session(call, ids, 'completed')
                self.assertIsNotNone(finished['acp_session_id'])
            with self.workspace_mcp(state, project) as (_, call):
                error, restored = call('inspect_session', ids)
                self.assertFalse(error)
                self.assertEqual(restored['session_id'], ids['session_id'])
                self.assertEqual(restored['turn_id'], ids['turn_id'])
                self.assertEqual(restored['status'], 'completed')
                self.assertEqual(restored['acp_session_id'], finished['acp_session_id'])
                self.assertEqual(len(call('list_sessions', {})[1]), 1)
            persisted = b''.join(path.read_bytes() for path in state.rglob('sessions.sqlite*') if path.is_file())
            self.assertNotIn(b'private-prompt-sentinel', persisted)
            self.assertNotIn(b'fixture result', persisted)

    def test_interrupted_turn_is_blocked_after_restart(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            with self.workspace_mcp(state, project) as (_, call):
                error, ids = call('delegate', {'workspace':str(project), 'prompt':'hold_turn'})
                self.assertFalse(error)
                deadline = time.monotonic() + 5
                while not (project / 'prompt-ready').exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                before = call('inspect_session', ids)[1]
                self.assertIsNotNone(before['acp_session_id'])
            with self.workspace_mcp(state, project) as (_, call):
                error, after = call('inspect_session', ids)
                self.assertFalse(error)
                self.assertEqual(after['status'], 'pending_confirmation')
                self.assertEqual(after['acp_session_id'], before['acp_session_id'])
                self.assertTrue(call('follow_up', {'session_id':ids['session_id'], 'prompt':'unexpected'})[0])
                self.assertTrue(call('reconnect_session', ids)[0])
                self.assertEqual(call('inspect_session', ids)[1]['status'], 'pending_confirmation')

    def test_reconcile_restored_turn_only_with_scoped_idle_evidence(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            with self.workspace_mcp(state, project) as (_, call):
                error, ids = call('delegate', {'workspace': str(project), 'prompt': 'hold_turn'})
                self.assertFalse(error)
                deadline = time.monotonic() + 5
                while not (project / 'prompt-ready').exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                native = call('inspect_session', ids)[1]['acp_session_id']

            with self.workspace_mcp(state, project) as (rpc, call):
                self.assertIn('reconcile_session', [t['name'] for t in rpc('tools/list', {})['tools']])
                rpc('tools/call', {'name': 'reconcile_session', 'arguments': ids}, authenticated=False)
                pending = self.workspace_session(call, ids, 'pending_confirmation')
                follow = dict(session_id=ids['session_id'], prompt='fresh request')
                self.assertTrue(call('follow_up', follow)[0])
                self.assertTrue(call('reconnect_session', ids)[0])
                self.assertTrue(call('reconcile_session', dict(ids, turn_id='obsolete'))[0])
                evidence = project / 'reconciliation-state'
                for invalid in ('missing', 'busy', 'wrong-native', 'wrong-workspace', 'wrong-turn'):
                    with self.subTest(evidence=invalid):
                        evidence.write_text(invalid)
                        self.assertTrue(call('reconcile_session', ids)[0])
                        self.assertEqual(call('inspect_session', ids), (False, pending))
                        self.assertTrue(call('follow_up', follow)[0])
                evidence.write_text('idle')
                error, correction = call('reconcile_session', ids)
                self.assertFalse(error, correction)
                reconciled = self.workspace_session(call, ids, 'completed')
                self.assertEqual(reconciled['reconciliation']['source'], 'acp_session_load')
                self.assertEqual(reconciled['reconciliation']['turn_id'], ids['turn_id'])
                self.assertEqual(reconciled['acp_session_id'], native)
                self.assertEqual(reconciled['history'], [])
                self.assertTrue(call('reconcile_session', ids)[0])
                self.assertEqual(call('inspect_session', ids), (False, reconciled))

            with self.workspace_mcp(state, project) as (_, call):
                restored = self.workspace_session(call, ids, 'completed')
                self.assertEqual(restored['reconciliation'], reconciled['reconciliation'])
                for changed in ('busy', 'conflicting-outcome'):
                    evidence.write_text(changed)
                    self.assertTrue(call('follow_up', follow)[0])
                    self.assertEqual(call('inspect_session', ids), (False, restored))
                evidence.write_text('idle')
                error, next_ids = call('follow_up', follow)
                self.assertFalse(error, next_ids)
                self.assertEqual(next_ids['session_id'], ids['session_id'])
                self.assertNotEqual(next_ids['turn_id'], ids['turn_id'])
                continued = self.workspace_session(call, next_ids, 'completed')
                self.assertEqual(continued['acp_session_id'], native)
                self.assertEqual(len(call('list_sessions', {})[1]), 1)
                self.assertTrue(call('reconcile_session', ids)[0])
                self.assertEqual((project / 'reconciliation-prompts').read_text().splitlines(),
                                 ['hold_turn', 'fresh request'])

    def test_reconcile_imported_session_confirms_idle_without_inventing_turn(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            native = 'ses_external_fixture'
            imported = {'agent': 'codex', 'native_session_id': native, 'workspace': str(project)}
            (project / 'reconciliation-session').write_text(json.dumps({'session': native, 'request': None}))
            (project / 'reconciliation-state').write_text('idle')
            with self.workspace_mcp(state, project) as (_, call):
                error, registration = call('import_session', imported)
                self.assertFalse(error, registration)
                ids = {'session_id': registration['session_id']}
            with self.workspace_mcp(state, project) as (_, call):
                error, correction = call('reconcile_session', ids)
                self.assertFalse(error, correction)
                self.assertIsNone(correction['turn_id'])
                record = self.workspace_session(call, dict(ids, turn_id=None), 'idle')
                self.assertEqual(record['agent'], 'codex')
                self.assertEqual(record['acp_session_id'], native)
                self.assertIsNone(record['turn_id'])
                self.assertIsNone(record['stop_reason'])
                self.assertFalse((project / 'reconciliation-prompts').exists())
                self.assertTrue(call('archive_session', ids)[0])
                self.assertEqual(call('import_session', imported), (False, dict(ids, status='idle')))
            with self.workspace_mcp(state, project) as (_, call):
                error, new = call('follow_up', dict(ids, prompt='first Scheduler message'))
                self.assertFalse(error, new)
                self.assertEqual(new['session_id'], ids['session_id'])
                record = self.workspace_session(call, new, 'completed')
                self.assertEqual(record['acp_session_id'], native)
                self.assertEqual((project / 'reconciliation-prompts').read_text().splitlines(),
                                 ['first Scheduler message'])

    def test_unowned_opencode_import_remains_pending(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            native = 'ses_external_fixture'
            (project / 'reconciliation-session').write_text(json.dumps({'session': native, 'request': None}))
            (project / 'reconciliation-state').write_text('idle')
            with self.workspace_mcp(state, project) as (_, call):
                error, registration = call('import_session', {
                    'agent': 'opencode', 'native_session_id': native, 'workspace': str(project),
                })
                self.assertFalse(error, registration)
                ids = {'session_id': registration['session_id']}
            with self.workspace_mcp(state, project) as (_, call):
                self.assertEqual(call('reconcile_session', ids),
                                 (True, {'status': 'idle_evidence_unavailable'}))
                self.assertTrue(call('follow_up', dict(ids, prompt='must stay blocked'))[0])
                self.assertTrue(call('reconnect_session', ids)[0])
                record = self.workspace_session(call, dict(ids, turn_id=None), 'pending_confirmation')
                self.assertEqual(record['acp_session_id'], native)
                self.assertFalse((project / 'reconciliation-prompts').exists())

    def test_reconcile_historical_turn_preserves_newer_confirmed_outcome(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            with self.workspace_mcp(state, project) as (_, call):
                error, original = call('delegate', {'workspace': str(project), 'prompt': 'recover_late'})
                self.assertFalse(error, original)
                self.workspace_session(call, original, 'unknown')
                self.assertEqual(call('queue', dict(original, action='resume')), (False, dict(resumed=True)))
                follow = {'session_id': original['session_id'], 'prompt': 'cancelled'}
                error, latest = call('follow_up', follow)
                self.assertFalse(error, latest)
                before = self.workspace_session(call, latest, 'cancelled')

            with self.workspace_mcp(state, project) as (_, call):
                self.assertTrue(call('follow_up', follow)[0])
                (project / 'reconciliation-state').write_text('idle')
                error, correction = call('reconcile_session', original)
                self.assertFalse(error, correction)
                self.assertEqual(correction['turn_id'], original['turn_id'])
                self.assertEqual(correction['status'], 'completed')
                after = self.workspace_session(call, latest, 'cancelled')
                self.assertEqual(after['turn_id'], latest['turn_id'])
                self.assertEqual(after['stop_reason'], 'cancelled')
                self.assertEqual(after['unresolved_turn_ids'], [])
                self.assertEqual(after['acp_session_id'], before['acp_session_id'])
                self.assertTrue(call('reconcile_session', original)[0])
                contradiction = project / 'contradictory-latest-turn'
                contradiction.write_text(latest['turn_id'])
                self.assertEqual(call('follow_up', dict(follow, prompt='must not run')),
                                 (True, {'status': 'turn_evidence_conflicts'}))
                self.assertEqual(call('inspect_session', latest), (False, after))
                contradiction.unlink()
                error, new = call('follow_up', dict(follow, prompt='newest'))
                self.assertFalse(error, new)
                self.workspace_session(call, new, 'completed')

            with self.workspace_mcp(state, project) as (_, call):
                error, newest = call('follow_up', dict(follow, prompt='after another restart'))
                self.assertFalse(error, newest)
                continued = self.workspace_session(call, newest, 'completed')
                self.assertEqual(continued['acp_session_id'], before['acp_session_id'])
                register(state)
                self.assertEqual(call('follow_up', follow)[1]['status'], 'workspace_not_registered')

    @contextmanager
    def workspace_mcp(self, state, configured, adapter=FIXTURE, read_port=None, extra=None):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        env = dict(PATH=os.defpath, SESSION_SCHEDULER_HTTP_PORT=str(port),
                   SESSION_SCHEDULER_BEARER_TOKEN='test-token',
                   SESSION_SCHEDULER_ACCOUNT='test-account',
                   SESSION_SCHEDULER_STATE_DIR=str(state),
                   SESSION_SCHEDULER_RUNTIME_MODE_CEILING='supervised',
                   SESSION_SCHEDULER_ACP_COMMAND=str(adapter),
                   SESSION_SCHEDULER_OPENCODE_COMMAND=str(adapter))

        if configured: register(state, *str(configured).split(os.pathsep))
        env.update(extra or {})
        if read_port:
            env.update(SESSION_SCHEDULER_LOCAL_READ_PORT=str(read_port),
                       SESSION_SCHEDULER_LOCAL_READ_TOKEN='reader')
            self.mcp_port = port

        def rpc(method, params, authenticated=True):
            headers = {'Content-Type': 'application/json'}
            if authenticated:
                headers['Authorization'] = 'Bearer test-token'
            conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
            try:
                conn.request('POST', '/mcp', json.dumps({
                    'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params,
                }), headers)
                response = conn.getresponse()
                self.assertEqual(response.status, 200 if authenticated else 401)
                return json.loads(response.read())['result'] if authenticated else None
            finally:
                conn.close()

        def call(name, arguments):
            if name in ('delegate','follow_up') and not getattr(self, 'raw_modes', False):
                arguments = dict({'runtimeMode':'supervised'}, **arguments)
            result = rpc('tools/call', {'name': name, 'arguments': arguments})
            return result['isError'], json.loads(result['content'][0]['text'])

        pipe = subprocess.PIPE if env.get('SESSION_SCHEDULER_PARENT_PIPE') == '1' else None
        with subprocess.Popen([BIN], env=env, stdin=pipe) as process:
            try:
                for _ in range(100):
                    try:
                        rpc('ping', {})
                        break
                    except OSError:
                        time.sleep(.02)
                else:
                    self.fail('isolated scheduler did not start')
                yield rpc, call
            finally:
                if process.stdin:
                    process.stdin.close()
                    self.assertEqual(process.wait(timeout=3), 0)
                else:
                    process.kill()

    def test_desktop_server_stops_when_its_owner_disappears(self):
        with tempfile.TemporaryDirectory() as root, socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
            sock.close()
            env = dict(PATH=os.defpath, SESSION_SCHEDULER_HTTP_PORT=str(port),
                       SESSION_SCHEDULER_BEARER_TOKEN='owner-test',
                       SESSION_SCHEDULER_ACCOUNT='test-account',
                       SESSION_SCHEDULER_STATE_DIR=root,
                       SESSION_SCHEDULER_PARENT_PIPE='1')
            with subprocess.Popen([BIN], stdin=subprocess.PIPE, env=env) as process:
                try:
                    for _ in range(100):
                        try:
                            with socket.create_connection(('127.0.0.1', port), timeout=1):
                                break
                        except OSError:
                            time.sleep(.02)
                    else:
                        self.fail('server unavailable')
                    process.stdin.close()
                    self.assertEqual(process.wait(timeout=3), 0)
                finally:
                    process.kill()

    def test_desktop_reads_only_session_metadata_including_archived_outcomes(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]

        def request(path='/sessions', token='reader', method='GET', destination=port):
            conn = http.client.HTTPConnection('127.0.0.1', destination, timeout=3)
            try:
                conn.request(method, path, headers={'Authorization': 'Bearer ' + token})
                response = conn.getresponse()
                return response.status, response.read()
            finally:
                conn.close()

        with tempfile.TemporaryDirectory() as root:
            with self.workspace_mcp(root, root, read_port=port) as (_, call):
                self.assertEqual(request(token='test-token')[0], 401)
                self.assertEqual(request(method='POST')[0], 405)
                self.assertEqual(request('/quit', token='test-token', method='POST')[0], 401)
                self.assertEqual(request('/quit', method='GET')[0], 404)
                self.assertEqual(request('/mcp')[0], 404)
                self.assertEqual(request(token='test-token', destination=self.mcp_port)[0], 404)
                self.assertEqual(request('/mcp', destination=self.mcp_port)[0], 401)
                self.assertEqual(json.loads(request()[1]), {'sessions': []})
                error, ids = call('delegate', {'workspace': root, 'prompt': 'hello'})
                self.assertFalse(error, ids)
                self.workspace_session(call, ids, 'completed')
                expected = dict(session_id=ids['session_id'], turn_id=ids['turn_id'],
                                workspace=root, agent='codex', status='completed',
                                archived=False, stop_reason='end_turn')
                listed = json.loads(request()[1])['sessions']
                created = listed[0].pop('created_at')
                self.assertRegex(created, r'^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}')
                self.assertEqual(listed, [expected])
                # The creation time orders the desktop list, so it must survive a restart unchanged.
                expected['created_at'] = created
                self.assertFalse(call('archive_session', ids)[0])
                self.assertEqual(call('list_sessions', {}), (False, []))
            with self.workspace_mcp(root, root, read_port=port):
                snapshot = json.loads(request()[1])
                self.assertIn('last_read_at', snapshot)
                snapshot.pop('last_read_at')
                self.assertEqual(snapshot, {'sessions': [dict(expected, archived=True)]})

    def workspace_session(self, call, ids, status):
        deadline = time.monotonic() + 5
        while True:
            error, session = call('inspect_session', ids)
            self.assertFalse(error)
            if session['status'] == status:
                self.assertEqual(session['turn_id'], ids['turn_id'])
                return session
            self.assertLess(time.monotonic(), deadline, f'expected {status}, got {session["status"]}')
            time.sleep(.02)

    def test_completion_waits_for_storage_and_survives_scheduler_restart(self):
        for prompt, final_status, reason in (
            ('pong', 'completed', 'end_turn'),
            ('wait_cancel', 'cancelled', 'cancelled'),
        ):
            with self.subTest(reason=reason):
                self.check_durable_completion(prompt, final_status, reason)

    def test_request_timeout_retains_signed_completion_across_restart(self):
        self.check_durable_completion('pong', 'completed', 'end_turn', failure_status=408)

    def test_rate_limited_completion_survives_scheduler_restart(self):
        self.check_durable_completion('pong', 'completed', 'end_turn', failure_status=429)

    def test_permanently_rejected_completion_is_not_retried(self):
        for status in (410, 413):
            with self.subTest(status=status):
                self.check_durable_completion('pong', 'completed', 'end_turn',
                                              failure_status=status, retry=False)

    def test_recovery_notice_survives_scheduler_restart(self):
        self.check_durable_completion('recover_manual', 'unknown', 'outcome_unknown',
                                      event_name='turn.recovery_required')

    def check_durable_completion(self, prompt, final_status, reason, event_name='turn.completed',
                                 *, failure_status=503, retry=True):
        with ExitStack() as cleanup:
            receiver = cleanup.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), RecoveringReceiver))
            state = cleanup.enter_context(tempfile.TemporaryDirectory())
            receiver.attempts = queue.Queue()
            receiver.failure_status = failure_status
            receiver.recovered = threading.Event()
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            cleanup.callback(receiver.shutdown)
            with socket.socket() as sock:
                sock.bind(('127.0.0.1', 0))
                port = sock.getsockname()[1]
            callback = f'http://127.0.0.1:{receiver.server_port}/callback'
            register(state,state)
            env = {'PATH': os.defpath}
            env.update(SESSION_SCHEDULER_HTTP_PORT=str(port),
                       SESSION_SCHEDULER_BEARER_TOKEN='test-token',
                       SESSION_SCHEDULER_ACCOUNT='test-account',
                       SESSION_SCHEDULER_STATE_DIR=state,
                       SESSION_SCHEDULER_CALLBACK_URL=callback,
                       SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1',
                       SESSION_SCHEDULER_RUNTIME_MODE_CEILING='supervised',
                       SESSION_SCHEDULER_ACP_COMMAND=FIXTURE)
            headers = {'Content-Type': 'application/json', 'Authorization': 'Bearer test-token'}

            def rpc(method, params):
                conn = http.client.HTTPConnection('127.0.0.1', port, timeout=2)
                try:
                    request = {'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params}
                    conn.request('POST', '/mcp', json.dumps(request), headers)
                    response = conn.getresponse()
                    self.assertEqual(response.status, 200)
                    return json.loads(response.read())['result']
                finally:
                    conn.close()

            def wait_for_scheduler():
                for _ in range(100):
                    try:
                        rpc('ping', {})
                        return
                    except OSError:
                        time.sleep(.05)
                self.fail('isolated scheduler did not start')

            def next_attempt(phase):
                try:
                    attempt = receiver.attempts.get(timeout=5)
                except queue.Empty:
                    self.fail(f'receiver did not observe a completion attempt {phase} within 5 seconds')
                self.assertTrue(attempt[-1], 'webhook signature did not match the received body')
                return attempt[:-1]

            log_path = Path(state) / 'scheduler.log'
            log = cleanup.enter_context(log_path.open('wb'))

            def start():
                return subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=log)

            def call(name, arguments):
                if name in ('delegate','follow_up') and not getattr(self, 'raw_modes', False):
                    arguments = dict({'runtimeMode':'supervised'}, **arguments)
                result = rpc('tools/call', {'name': name, 'arguments': arguments})
                return result['isError'], json.loads(result['content'][0]['text'])

            with start() as scheduler:
                try:
                    wait_for_scheduler()
                    subscription = rpc('events/subscribe', {
                        'name': event_name, 'arguments': {},
                        'delivery': {'mode': 'webhook', 'url': callback, 'secret': SECRET},
                    })
                    # A directory at the destination makes the real atomic replacement fail.
                    pending_path = Path(state) / 'pending-events.json'
                    pending_path.mkdir()
                    error, ids = call('delegate', {'workspace': state, 'prompt': prompt})
                    self.assertFalse(error)
                    session = {'session_id': ids['session_id']}
                    error, sessions = call('list_sessions', {})
                    self.assertFalse(error)
                    self.assertEqual([item['session_id'] for item in sessions], [ids['session_id']])
                    error, current = call('inspect_session', session)
                    self.assertFalse(error)
                    self.assertEqual((current['session_id'], current['turn_id']),
                                     (ids['session_id'], ids['turn_id']))
                    if prompt == 'wait_cancel':
                        prompt_ready = Path(state) / 'prompt-ready'
                        deadline = time.monotonic() + 5
                        while not prompt_ready.exists():
                            if time.monotonic() >= deadline:
                                self.fail('fixture prompt was not submitted')
                            time.sleep(.02)
                        self.assertEqual(call('cancel_turn', ids),
                                         (False, dict(turn_ref(ids), status='cancelling')))
                        (Path(state) / 'release-cancel').write_text('go')
                    kind = 'completion of' if event_name == 'turn.completed' else 'recovery notice for'
                    diagnostic = f'could not persist {kind} turn {ids["turn_id"]}:'
                    deadline = time.monotonic() + 5
                    while diagnostic not in log_path.read_text():
                        if time.monotonic() >= deadline:
                            self.fail('scheduler did not report the local persistence failure')
                        time.sleep(.02)

                    error, record = call('inspect_session', session)
                    self.assertFalse(error)
                    self.assertEqual((record['status'], record['stop_reason']),
                                     ('completion_pending' if event_name == 'turn.completed' else 'recovering', None))
                    self.assertEqual(call('follow_up', dict(session, prompt='recall')),
                                     (True, 'Session is not available'))
                    self.assertEqual(call('archive_session', session),
                                     (True, 'Session cannot be archived'))
                    with self.assertRaises(queue.Empty):
                        receiver.attempts.get(timeout=1.5)

                    pending_path.rmdir()
                    status, event_id, subscription_id, event = next_attempt('before restart')
                    error, record = call('inspect_session', session)
                    self.assertFalse(error)
                    self.assertEqual((record['status'], record['stop_reason']),
                                     (final_status, None if final_status == 'unknown' else reason))
                    self.assertEqual(status, failure_status)
                    self.assertEqual(subscription_id, subscription['id'])
                    self.assertEqual(event['eventId'], event_id)
                    self.assertEqual(event['name'], event_name)
                    self.assertEqual(event['data'], {
                        'session_id': ids['session_id'], 'turn_id': ids['turn_id'], 'reason': reason,
                    })
                    if final_status == 'unknown':
                        self.assertEqual(call('archive_session', session),
                                         (True, 'Session cannot be archived'))
                    else:
                        self.assertEqual(call('archive_session', session),
                                         (False, dict(session, archived=True)))
                        error, archived = call('inspect_session', session)
                        self.assertFalse(error)
                        self.assertTrue(archived['archived'])
                        self.assertEqual((archived['status'], archived['stop_reason']),
                                         (final_status, reason))
                    # A second request proves the worker processed the first response.
                    # If it dropped the event, wait for that decision to reach disk before restarting.
                    deadline = time.monotonic() + 5
                    while receiver.attempts.empty() and json.loads(pending_path.read_text()):
                        if time.monotonic() >= deadline:
                            self.fail(f'outbox did not settle after HTTP {failure_status}')
                        time.sleep(.02)
                    persisted = json.loads(pending_path.read_text())
                finally:
                    scheduler.kill()
            # Model a crash after the event was durably queued but before the
            # corresponding registry commit, using the real pending event.
            crash_window = failure_status == 408 and final_status == 'completed'
            if crash_window:
                database = next(Path(state).rglob('sessions.sqlite'))
                with sqlite3.connect(database) as db:
                    metadata = json.loads(db.execute('SELECT metadata FROM sessions WHERE id = ?', (ids['session_id'],)).fetchone()[0])
                    metadata['status'] = 'completion_pending'
                    metadata['stop_reason'] = None
                    metadata['archived'] = False
                    db.execute('UPDATE sessions SET metadata = ? WHERE id = ?', (json.dumps(metadata), ids['session_id']))
            receiver.recovered.set()
            with start() as scheduler:
                try:
                    wait_for_scheduler()
                    error, restored = call('inspect_session', session)
                    self.assertFalse(error)
                    self.assertEqual(restored['turn_id'], ids['turn_id'])
                    self.assertEqual(restored['status'], 'pending_confirmation' if final_status == 'unknown' else final_status)
                    listed = [item['session_id'] for item in call('list_sessions', {})[1]]
                    self.assertEqual(ids['session_id'] in listed, final_status == 'unknown' or crash_window)
                    if not retry:
                        self.assertEqual(persisted, [])
                        with self.assertRaises(queue.Empty):
                            receiver.attempts.get(timeout=1.5)
                        return
                    status, retried_id, retried_subscription, retried_event = next_attempt(
                        f'after restart (HTTP {failure_status}, {len(persisted)} pending on disk)')
                    while status == failure_status:
                        self.assertEqual((retried_id, retried_subscription, retried_event),
                                         (event_id, subscription_id, event))
                        status, retried_id, retried_subscription, retried_event = next_attempt('after restart')
                    self.assertEqual([(entry['event_id'], entry['subscription_id'], entry['session_id'],
                                       entry['turn_id']) for entry in persisted],
                                     [(event_id, subscription_id, ids['session_id'], ids['turn_id'])])
                    self.assertEqual((status, retried_id, retried_subscription, retried_event),
                                     (200, event_id, subscription_id, event))
                    with self.assertRaises(queue.Empty):
                        receiver.attempts.get(timeout=1.5)
                    self.assertEqual(json.loads(pending_path.read_text()), [])
                finally:
                    scheduler.kill()

    def test_authenticated_discovery(self):
        with socket.socket() as s:
            s.bind(('127.0.0.1', 0)); port = s.getsockname()[1]
        with tempfile.TemporaryDirectory() as state:
            env = dict(os.environ, SESSION_SCHEDULER_HTTP_PORT=str(port), SESSION_SCHEDULER_BEARER_TOKEN='test-token', SESSION_SCHEDULER_ACCOUNT='test-account', SESSION_SCHEDULER_STATE_DIR=state, SESSION_SCHEDULER_CALLBACK_URL='http://127.0.0.1:65432/callback', SESSION_SCHEDULER_CALLBACK_IP='127.0.0.1', SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1')
            p = subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                for _ in range(50):
                    try:
                        conn = http.client.HTTPConnection('127.0.0.1',port,timeout=1); conn.connect(); break
                    except OSError: time.sleep(.05)
                else: self.fail('HTTP listener did not start')
                body = json.dumps({'jsonrpc':'2.0','id':1,'method':'initialize','params':{'protocolVersion':'2025-03-26','capabilities':{},'clientInfo':{'name':'test','version':'1'}}})
                headers = {'Content-Type':'application/json','Accept':'application/json, text/event-stream','Authorization':'Bearer test-token'}
                conn.request('POST','/mcp',body,headers); response=conn.getresponse(); payload=json.loads(response.read())
                self.assertEqual(response.status,200); self.assertIn('events',payload['result']['capabilities'])
                def post(value, extra=None):
                    conn.request('POST','/mcp',json.dumps(value),dict(headers, **(extra or {})))
                    r=conn.getresponse(); return r.status, r.read()
                status, data=post({'jsonrpc':'2.0','id':2,'method':'events/list','params':{}})
                self.assertEqual(status, 200)
                events=json.loads(data)['result']['events']
                self.assertEqual([event['name'] for event in events], ['turn.completed', 'turn.recovery_required', 'question.asked', 'question.resolved', 'queue.paused', 'approval.requested'])
                for event in events:
                    self.assertIn('session_id', event['inputSchema']['properties'])
                for event in events[2:]:
                    detail = 'reason' if event['name'] == 'queue.paused' else 'request_id'
                    self.assertEqual(set(event['payloadSchema']['required']), {'session_id','turn_id',detail})
                self.assertEqual(events[0]['delivery'], ['webhook'])
                self.assertEqual(set(events[0]['payloadSchema']['required']), {'session_id','turn_id','reason'})
                self.assertEqual(post({'jsonrpc':'2.0','method':'notifications/initialized'})[0],202)
                self.assertEqual(post({'jsonrpc':'2.0','id':3,'method':'ping'}, {'MCP-Protocol-Version':'unsupported'})[0],400)
                self.assertEqual(post({'jsonrpc':'2.0','id':3,'method':'ping'}, {'MCP-Protocol-Version':'2025-11-25'})[0],200)
                self.assertEqual(post({'jsonrpc':'2.0','id':3,'method':'ping'}, {'Authorization':'Bearer wrong'})[0],401)
                self.assertEqual(post({'jsonrpc':'2.0','id':3,'method':'ping'}, {'Origin':'https://evil.example'})[0],403)
                conn.request('GET','/mcp',headers=headers); r=conn.getresponse(); r.read(); self.assertEqual(r.status,405)
            finally:
                p.kill(); p.wait(); conn.close()
    @contextmanager
    def recovery_mcp(self, guard=None, notices=False, read_port=None):
        with ExitStack() as cleanup:
            receiver = cleanup.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Receiver))
            receiver.messages = queue.Queue()
            receiver.wrong = False
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            cleanup.callback(receiver.shutdown)
            state = cleanup.enter_context(tempfile.TemporaryDirectory())
            with socket.socket() as sock:
                sock.bind(('127.0.0.1', 0))
                port = sock.getsockname()[1]
            callback = f'http://127.0.0.1:{receiver.server_port}/callback'
            register(state,state)
            env = dict(PATH=os.defpath, SESSION_SCHEDULER_HTTP_PORT=str(port),
                       SESSION_SCHEDULER_BEARER_TOKEN='test-token',
                       SESSION_SCHEDULER_ACCOUNT='test-account',
                       SESSION_SCHEDULER_STATE_DIR=state,
                       SESSION_SCHEDULER_CALLBACK_URL=callback,
                       SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1',
                       SESSION_SCHEDULER_RUNTIME_MODE_CEILING='supervised',
                       SESSION_SCHEDULER_ACP_COMMAND=FIXTURE)
            if read_port:
                env.update(SESSION_SCHEDULER_LOCAL_READ_PORT=str(read_port), SESSION_SCHEDULER_LOCAL_READ_TOKEN="reader")
            if guard:
                env['SESSION_SCHEDULER_DELIVERY_PORT'] = str(guard.server_port)
            scheduler = cleanup.enter_context(subprocess.Popen([BIN], env=env))
            cleanup.callback(scheduler.kill)

            def rpc(method, params):
                connection = http.client.HTTPConnection('127.0.0.1', port, timeout=7)
                try:
                    connection.request('POST', '/mcp', json.dumps({
                        'jsonrpc': '2.0', 'id': 1, 'method': method, 'params': params,
                    }), {'Authorization': 'Bearer test-token', 'Content-Type': 'application/json'})
                    response = connection.getresponse()
                    self.assertEqual(response.status, 200)
                    return json.loads(response.read())['result']
                finally:
                    connection.close()

            def call(name, arguments):
                if name in ('delegate','follow_up') and not getattr(self, 'raw_modes', False):
                    arguments = dict({'runtimeMode':'supervised'}, **arguments)
                response = rpc('tools/call', {'name': name, 'arguments': arguments})
                return response['isError'], json.loads(response['content'][0]['text'])

            subscriptions = {}

            def expect_event(name, ids, reason):
                event, signature, expected, subscription = receiver.messages.get(timeout=5)
                self.assertEqual(signature, expected)
                self.assertEqual(subscription, subscriptions[name])
                self.assertEqual(event['name'], name)
                self.assertEqual(event['data'], dict(turn_ref(ids), reason=reason))
                self.assertTrue(event['eventId'])
                return event['eventId']

            for _ in range(100):
                try:
                    rpc('ping', {})
                    break
                except OSError:
                    time.sleep(.05)
            else:
                self.fail('isolated scheduler did not start')

            self.assertIn('reconnect_session', [tool['name'] for tool in rpc('tools/list', {})['tools']])
            for name in (('queue.paused',) if notices else ('turn.completed', 'turn.recovery_required')):
                subscriptions[name] = rpc('events/subscribe', {
                    **({'_schedulerGrant': 'test-grant'} if guard else {}),
                    'name': name, 'arguments': {},
                    'delivery': {'mode': 'webhook', 'url': callback, 'secret': SECRET},
                })['id']
                challenge, signature, expected, subscription = receiver.messages.get(timeout=3)
                self.assertEqual(challenge['type'], 'verification')
                self.assertEqual(signature, expected)
                self.assertEqual(subscription, subscriptions[name])
            self.assertEqual(len(set(subscriptions.values())), len(subscriptions))

            yield state, call, expect_event, receiver

    def test_restart_reports_both_turns(self):
        with self.recovery_mcp() as (state, call, expect, receiver):
            _, first = call('delegate', dict(workspace=state, prompt='wait_cancel'))
            args = dict(session_id=first['session_id'], mode='restart', prompt='hello', clientRequestId='replace')
            error, second = call('follow_up', args)
            self.assertFalse(error, second)
            self.assertEqual(second['delivery'], 'restarted')
            self.assertNotEqual(second['turn_id'], first['turn_id'])
            self.assertEqual(call('follow_up', args), (False, second))
            Path(state, 'release-cancel').touch()
            expect('turn.completed', first, 'cancelled')
            expect('turn.completed', second, 'end_turn')
            self.assertEqual(call('follow_up', args), (False, second))
            self.assertEqual(call('inspect_session', first)[1]['turn_id'], second['turn_id'])

    def test_desktop_rechecks_the_grant_before_sending_each_notification(self):
        class Guard(BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length']))
                check = json.loads(body)
                self.server.checked.put(check['grant'])
                proof = hmac.digest(b'test-token', body, 'sha256').hex().encode()
                self.send_response(200 if self.server.active else 403)
                self.end_headers()
                self.wfile.write(proof)
            def log_message(self, *args):
                pass

        with ThreadingHTTPServer(('127.0.0.1', 0), Guard) as guard:
            guard.active = True
            guard.checked = queue.Queue()
            threading.Thread(target=guard.serve_forever, daemon=True).start()
            self.addCleanup(guard.shutdown)
            with self.recovery_mcp(guard) as (root, call, expect_event, receiver):
                _, ids = call('delegate', {'workspace': root, 'prompt': 'hello'})
                expect_event('turn.completed', ids, 'end_turn')
                self.assertEqual(guard.checked.get(timeout=2), 'test-grant')
                guard.active = False
                _, ids = call('delegate', {'workspace': root, 'prompt': 'hello'})
                self.workspace_session(call, ids, 'completed')
                self.assertEqual(guard.checked.get(timeout=3), 'test-grant')
                with self.assertRaises(queue.Empty):
                    receiver.messages.get(timeout=1.2)

    def queued(self, call, root, *texts):
        error, first = call('delegate', dict(workspace=root, prompt='hold_turn'))
        self.assertFalse(error, first)
        ids = []
        for text in texts:
            error, reply = call('follow_up', dict(first, prompt=text))
            self.assertFalse(error, reply)
            self.assertEqual(reply['delivery'], 'queued')
            ids.append(reply['message_id'])
        return first['session_id'], ids

    @contextmanager
    def activity_across_restart(self, root, extra=None):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with self.workspace_mcp(root, root, read_port=port, extra=extra) as (rpc, call):
            rpc('tools/call', {'name': 'list_sessions'}, authenticated=False)
            self.assertNotIn('last_read_at', self.desktop_snapshot(port))
            self.assertEqual(call('list_sessions', {}), (False, []))
            read = self.desktop_snapshot(port)['last_read_at']
            self.assertRegex(read, r'^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}')
            yield rpc, port
            before = self.desktop_snapshot(port)
        with self.workspace_mcp(root, root, read_port=port, extra=extra):
            reopened = self.desktop_snapshot(port)
            self.assertEqual(reopened['last_read_at'], read)
            self.assertEqual(reopened.get('last_subscription_at'), before.get('last_subscription_at'))

    def test_last_read_survives_restart(self):
        with tempfile.TemporaryDirectory() as root:
            with self.activity_across_restart(root) as (_, port):
                self.assertNotIn('last_subscription_at', self.desktop_snapshot(port))

    def test_last_completion_subscription_and_read_survive_restart(self):
        with ExitStack() as cleanup:
            root = cleanup.enter_context(tempfile.TemporaryDirectory())
            receiver = cleanup.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Receiver))
            receiver.messages = queue.Queue()
            receiver.wrong = False
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            cleanup.callback(receiver.shutdown)
            callback = f'http://127.0.0.1:{receiver.server_port}/callback'
            extra = dict(SESSION_SCHEDULER_CALLBACK_URL=callback, SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1')
            with self.activity_across_restart(root, extra) as (rpc, port):
                delivery = dict(mode='webhook', url=callback, secret=SECRET)
                params = dict(name='turn.completed', arguments={}, delivery=delivery)
                rpc('events/subscribe', dict(params, name='question.asked'))
                self.assertNotIn('last_subscription_at', self.desktop_snapshot(port))
                subscription = rpc('events/subscribe', params)
                self.assertTrue(subscription['id'])
                accepted = self.desktop_snapshot(port)['last_subscription_at']
                self.assertEqual(rpc('events/unsubscribe', params), {})
                self.assertEqual(self.desktop_snapshot(port)['last_subscription_at'], accepted)
                self.assertRegex(accepted, r'^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}')

    def desktop_rows(self, port):
        return self.desktop_snapshot(port)['sessions']

    def desktop_snapshot(self, port):
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
        try:
            conn.request('GET', '/sessions', headers={'Authorization': 'Bearer reader'})
            return json.loads(conn.getresponse().read())
        finally:
            conn.close()

    def test_pause_access_revoked(self):
        self.check_access_pause(dict(revoked=True))

    def test_pause_access_expired(self):
        self.check_access_pause(dict(expiresAt=int(time.time()) - 1))

    def check_access_pause(self, withdrawal):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root:
            env = Path(root, 'environment.json')
            env.write_text(json.dumps(dict(connection=dict(mode='https', generation='g'))))
            def publish(key, **other):
                data = dict(generation='g', grant=key, runtimeModeCeiling='supervised', **other)
                path = Path(root, 'next')
                path.write_text(json.dumps(data))
                path.replace(Path(root, 'oauth-grant.json'))
            publish('one')
            with self.workspace_mcp(root, root, read_port=port, extra=dict(SESSION_SCHEDULER_ENVIRONMENT_FILE=str(env))) as (rpc, _):
                def send(name, args, key='one'):
                    response = rpc('tools/call', dict(name=name, _schedulerGrant=key,
                                   arguments=dict(args, runtimeMode='supervised')))
                    return response['isError'], json.loads(response['content'][0]['text'])
                _, other = send('delegate', dict(workspace=root, prompt='hello'))
                self.workspace_session(send, other, 'completed')
                _, first = send('delegate', dict(workspace=root, prompt='hold_turn'))
                _, second = send('follow_up', dict(first, prompt='B'))
                self.assertEqual(second['delivery'], 'queued')
                publish('one', **withdrawal)
                Path(root, 'release-turn').touch()
                self.assertTrue(send('queue', dict(first, action='resume'))[0])
                deadline = time.monotonic() + 5
                while True:
                    rows = self.desktop_rows(port)
                    if all(r['status'] == 'completed' and r.get('queue_pause') == 'access_revoked' for r in rows):
                        break
                    self.assertLess(time.monotonic(), deadline, rows)
                    time.sleep(.03)
                self.assertEqual({r['turn_id'] for r in rows}, {first['turn_id'], other['turn_id']})
                self.assertEqual(Path(root, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn'])
                publish('two')
                self.wait_queue_end(lambda name, args: send(name, args, 'two'), second)
                self.assertEqual(Path(root, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'B'])

    def test_pause_read_and_desktop(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root, read_port=port) as (_, call):
            _, first = call('delegate', dict(workspace=root, prompt='hold_turn'))
            self.assertEqual(call('follow_up', dict(first, prompt='B'))[1]['delivery'], 'queued')
            Path(root, 'fail-turn').touch()
            Path(root, 'release-turn').touch()
            row = self.workspace_session(call, first, 'failed')
            self.assertEqual(row['queue_pause'], 'provider_failed')
            snapshot, = self.desktop_rows(port)
            self.assertEqual(snapshot['queued_count'], 1)
            self.assertEqual(snapshot['queue_pause'], 'provider_failed')

    def test_pause_notice(self):
        with self.recovery_mcp(notices=True) as (root, call, event, receiver):
            _, first = call('delegate', dict(workspace=root, prompt='error'))
            event('queue.paused', first, 'provider_failed')
            _, other = call('delegate', dict(workspace=root, prompt='recover_manual'))
            event('queue.paused', other, 'recovery_required')

    def test_pause_manual_recovery_resume(self):
        with self.recovery_mcp() as (root, call, event, receiver):
            _, first = call('delegate', dict(workspace=root, prompt='recover_no_evidence'))
            event('turn.recovery_required', first, 'outcome_unknown')
            _, second = call('follow_up', dict(first, prompt='recall'))
            self.assertEqual(second['delivery'], 'queued')
            self.assertEqual(call('queue', dict(first, action='resume')), (False, dict(resumed=True)))
            row = self.wait_queue_end(call, second)
            self.assertEqual(row['unresolved_turn_ids'], [first['turn_id']])
            self.assertEqual(row['result'], 'pong')

    def test_pause_until_recovered(self):
        with self.recovery_mcp() as (root, call, event, receiver):
            _, first = call('delegate', dict(workspace=root, prompt='recover_manual'))
            _, second = call('follow_up', dict(first, prompt='B'))
            event('turn.recovery_required', first, 'outcome_unknown')
            row = self.workspace_session(call, first, 'unknown')
            self.assertEqual(row['queue_pause'], 'recovery_required')
            Path(root, 'outcome-ready').touch()
            self.assertFalse(call('reconnect_session', first)[0])
            event('turn.completed', first, 'end_turn')
            event('turn.completed', dict(session_id=first['session_id'], turn_id=second['message_id']), 'end_turn')
            self.assertIsNone(self.wait_queue_end(call, second)['queue_pause'])

    def test_pause_empty_accepts_follow_up(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            _, first = call('delegate', dict(workspace=root, prompt='error'))
            self.workspace_session(call, first, 'failed')
            error, second = call('follow_up', dict(first, prompt='B'))
            self.assertFalse(error, second)
            self.assertEqual(second['delivery'], 'queued')
            self.assertEqual(call('inspect_session', first)[1]['turn_id'], first['turn_id'])

    def test_pause_provider_failure(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            sid, [mid] = self.queued(call, root, 'B')
            Path(root, 'fail-turn').touch()
            Path(root, 'release-turn').touch()
            args = dict(session_id=sid)
            self.workspace_session(call, call('inspect_session', args)[1], 'failed')
            self.assertEqual(call('inspect_session', args)[1]['queue_pause'], 'provider_failed')
            self.assertEqual(Path(root, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn'])
            self.assertEqual(call('queue', dict(args, action='resume')), (False, dict(resumed=True)))
            self.assertEqual(self.dispatched(root, call, sid, mid), ['hold_turn', 'B'])

    def test_manage_list_in_dispatch_order(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (rpc, call):
            sid, ids = self.queued(call, root, 'B', 'C', 'D')
            self.assertIn('queue', [t['name'] for t in rpc('tools/list', {})['tools']])
            args = dict(session_id=sid, action='list', limit=2)
            error, page = call('queue', args)
            self.assertFalse(error, page)
            self.assertEqual([m['message_id'] for m in page['messages']], ids[:2])
            error, last = call('queue', dict(args, offset=page['next_offset']))
            self.assertFalse(error, last)
            self.assertEqual([m['message_id'] for m in last['messages']], ids[2:])
            self.assertIsNone(last['next_offset'])

    def test_manage_read_only(self):
        with tempfile.TemporaryDirectory() as root:
            policy = Path(root, 'grant.json')
            policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
            with self.workspace_mcp(root, root, extra=dict(SESSION_SCHEDULER_ENVIRONMENT_FILE=str(policy))) as (_, call):
                text = 'á' * 500
                sid, [mid] = self.queued(call, root, text)
                policy.write_text(json.dumps(dict(runtimeModeCeiling='read-only')))
                error, page = call('queue', dict(session_id=sid, action='list'))
                self.assertFalse(error, page)
                self.assertEqual(page['messages'], [dict(message_id=mid, preview='á' * 120)])
                args = dict(session_id=sid, message_id=mid)
                self.assertEqual(call('queue', dict(args, action='read')), (False, dict(message_id=mid, text=text)))
                for mode in ['steer', 'restart']:
                    self.assertEqual(call('follow_up', dict(session_id=sid, mode=mode, prompt='change')), (True, dict(status='read_only')))
                for action in ['edit', 'cancel', 'reorder', 'resume','promote_to_steer']:
                    self.assertEqual(call('queue', dict(args, action=action, text='change')), (True, dict(status='read_only')))

    def dispatched(self, root, call, sid, last):
        Path(root, 'release-turn').touch()
        self.wait_queue_end(call, dict(session_id=sid, message_id=last))
        return Path(root, 'reconciliation-prompts').read_text().splitlines()

    def test_manage_edit_dispatches_replacement(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            sid, [mid] = self.queued(call, root, 'original')
            args = dict(session_id=sid, action='edit', message_id=mid)
            self.assertTrue(call('queue', dict(args, text=''))[0])
            self.assertEqual(call("queue", dict(args, text="  \t")), (True, dict(status="text_required")))
            self.assertFalse(call('queue', dict(args, text='updated'))[0])
            self.assertEqual(self.dispatched(root, call, sid, mid), ['hold_turn', 'updated'])

    def test_manage_rejects_dispatched_message(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            sid, [mid] = self.queued(call, root, 'B')
            self.dispatched(root, call, sid, mid)
            for action in ['edit', 'cancel', 'reorder']:
                args = dict(session_id=sid, action=action, message_id=mid, text='new')
                self.assertEqual(call('queue', args), (True, dict(status='message_not_queued', message_id=mid)))

    def test_manage_cancel_updates_count_and_skips_turn(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root, read_port=port) as (_, call):
            sid, [b, c] = self.queued(call, root, 'B', 'C')
            self.assertFalse(call('queue', dict(session_id=sid, action='cancel', message_id=b))[0])
            conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
            try:
                conn.request('GET', '/sessions', headers={'Authorization': 'Bearer reader'})
                self.assertEqual(json.loads(conn.getresponse().read())['sessions'][0]['queued_count'], 1)
            finally:
                conn.close()
            self.assertEqual(self.dispatched(root, call, sid, c), ['hold_turn', 'C'])

    def test_manage_reorder_before_and_end(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            sid, [b, c, d, e] = self.queued(call, root, 'B', 'C', 'D', 'E')
            args = dict(session_id=sid, action='reorder')
            self.assertTrue(call('queue', dict(args, message_id=e, before_message_id='gone'))[0])
            self.assertFalse(call('queue', dict(args, message_id=d, before_message_id=b))[0])
            self.assertFalse(call('queue', dict(args, message_id=c, before_message_id=None))[0])
            self.assertEqual(self.dispatched(root, call, sid, c), ['hold_turn', 'D', 'B', 'E', 'C'])

    def test_manage_resume_without_pause(self):
        with tempfile.TemporaryDirectory() as root, self.workspace_mcp(root, root) as (_, call):
            sid, [mid] = self.queued(call, root, 'B')
            self.assertEqual(call('queue', dict(session_id=sid, action='resume')), (False, dict(resumed=False)))
            self.assertFalse(call('queue', dict(session_id=sid, action='read', message_id=mid))[0])
            self.assertEqual(self.dispatched(root, call, sid, mid), ['hold_turn', 'B'])

    def test_manage_resume_idle_queue(self):
        with tempfile.TemporaryDirectory() as root:
            with self.workspace_mcp(root, root) as (_, call):
                sid, [mid] = self.queued(call, root, 'B')
                deadline = time.monotonic() + 4
                while not Path(root, 'prompt-ready').exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
            # Seed an idle paused session offline; pause triggers belong to #66.
            with sqlite3.connect(next(Path(root).rglob('sessions.sqlite'))) as db:
                db.execute("UPDATE sessions SET metadata=json_set(metadata, '$.status','idle', '$.stop_reason','end_turn', '$.queue_pause','provider_failed') WHERE id=?", (sid,))
            Path(root, 'reconciliation-state').write_text('idle')
            with self.workspace_mcp(root, root) as (_, call):
                self.assertEqual(call('queue', dict(session_id=sid, action='resume')), (False, dict(resumed=True)))
                self.assertEqual(self.dispatched(root, call, sid, mid), ['hold_turn', 'B'])

    def test_queue_rechecks_original_grant(self):
        with tempfile.TemporaryDirectory() as root:
            policy = Path(root, 'grant.json')
            def grant(key):
                policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised', grant=key)))
            grant('one')
            with self.workspace_mcp(root, root, extra=dict(SESSION_SCHEDULER_ENVIRONMENT_FILE=str(policy))) as (rpc, _):
                def send(name, key, **args):
                    response = rpc('tools/call', dict(name=name, _schedulerGrant=key,
                                   arguments=dict(runtimeMode='supervised', **args)))
                    self.assertFalse(response['isError'], response)
                    return json.loads(response['content'][0]['text'])
                first = send('delegate', 'one', workspace=root, prompt='hold_turn')
                second = send('follow_up', 'one', session_id=first['session_id'], prompt='B')
                self.assertEqual(second['delivery'], 'queued')
                grant('two')
                Path(root, 'release-turn').touch()
                deadline = time.monotonic() + 4
                while True:
                    row = send('inspect_session', 'two', session_id=first['session_id'])
                    self.assertEqual(row['turn_id'], first['turn_id'])
                    if row['status'] == 'completed': break
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                # A separate session drains while the old grant's item stays put.
                other = send('delegate', 'two', workspace=root, prompt='hello')
                last = send('follow_up', 'two', session_id=other['session_id'], prompt='C')
                self.wait_queue_end(lambda name, args: (False, send(name, 'two', **args)), last)
                self.assertEqual(Path(root, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'hello', 'C'])

    def test_queue_snapshot_counts_waiting_only(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root:
            with self.workspace_mcp(root, root, read_port=port) as (_, call):
                _, first = call('delegate', dict(workspace=root, prompt='hold_turn'))
                for prompt in ['private B', 'private C']:
                    self.assertFalse(call('follow_up', dict(first, prompt=prompt))[0])
                conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
                try:
                    conn.request('GET', '/sessions', headers={'Authorization': 'Bearer reader'})
                    data = conn.getresponse().read()
                    self.assertNotIn(b'private', data)
                    self.assertEqual(json.loads(data)['sessions'][0]['queued_count'], 2)
                finally:
                    conn.close()

    def test_queue_recovers_without_resending(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state'); state.mkdir(mode=0o700)
            project = Path(root, 'project'); project.mkdir()
            with self.workspace_mcp(state, project) as (_, call):
                error, first = call('delegate', dict(workspace=str(project), prompt='hold_turn'))
                self.assertFalse(error, first)
                deadline = time.monotonic() + 5
                while not (project / 'prompt-ready').exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.02)
                args = dict(first, prompt='B', clientRequestId='durable')
                error, second = call('follow_up', args)
                self.assertFalse(error, second)
            with self.workspace_mcp(state, project) as (_, call):
                self.assertEqual(call('follow_up', args), (False, second))
                (project / 'reconciliation-state').write_text('idle')
                self.wait_queue_end(call, second)
            with self.workspace_mcp(state, project) as (_, call):
                self.assertEqual(call('follow_up', args), (False, second))
                self.assertEqual((project / 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'B'])

    def wait_queue_end(self, call, receipt):
        deadline = time.monotonic() + 7
        while True:
            error, row = call('inspect_session', dict(session_id=receipt['session_id']))
            self.assertFalse(error, row)
            if row['turn_id'] == receipt['message_id'] and row['status'] == 'completed':
                return row
            self.assertLess(time.monotonic(), deadline, row)
            time.sleep(.03)

    def test_queue_retry_keeps_original_receipt(self):
        with self.recovery_mcp() as (state, call, event, receiver):
            _, first = call('delegate', dict(workspace=state, prompt='hold_turn'))
            args = dict(first, prompt='B', mode='queue', clientRequestId='retry')
            error, second = call('follow_up', args)
            self.assertFalse(error, second)
            self.assertEqual(call('follow_up', args), (False, second))
            Path(state, 'release-turn').touch()
            self.wait_queue_end(call, second)
            self.assertEqual(call('follow_up', args), (False, second))
            direct = dict(first, prompt='C', clientRequestId='direct')
            error, third = call('follow_up', direct)
            self.assertFalse(error, third)
            self.assertEqual(third['delivery'], 'started')
            self.assertEqual(call('follow_up', direct), (False, third))
            self.wait_queue_end(call, third)
            self.assertEqual(Path(state, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'B', 'C'])

    def quit_remaining(self, port):
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=3)
        try:
            conn.request('POST', '/quit', headers={'Authorization': 'Bearer reader'})
            response = conn.getresponse()
            self.assertEqual(response.status, 200)
            return json.loads(response.read())['remaining']
        finally:
            conn.close()

    def test_quit_counts_all_turns_and_preserves_other_pauses(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root:
            projects = [Path(root, str(i)) for i in range(2)]
            for path in projects:
                path.mkdir()
            configured = os.pathsep.join(map(str, projects))
            with self.workspace_mcp(root, configured, read_port=port) as (_, call):
                first, other = [call('delegate', dict(workspace=str(path), prompt='hold_turn'))[1] for path in projects]
                _, waiting = call('follow_up', dict(first, prompt='B', mode='queue'))
                self.assertEqual(self.quit_remaining(port), 2)
                (projects[0] / 'fail-turn').touch()
                (projects[0] / 'release-turn').touch()
                self.workspace_session(call, first, 'failed')
                self.assertEqual(self.quit_remaining(port), 1)
                self.assertEqual(call('inspect_session', first)[1]['queue_pause'], 'app_exiting')
                self.assertTrue(call('queue', dict(session_id=first['session_id'], action='resume'))[0])
                (projects[1] / 'release-turn').touch()
                self.workspace_session(call, other, 'completed')
                self.assertEqual(self.quit_remaining(port), 0)
            with self.workspace_mcp(root, configured, extra={'SESSION_SCHEDULER_DESKTOP_START':'1'}) as (_, call):
                self.assertEqual(call('inspect_session', first)[1]['queue_pause'], 'provider_failed')
                self.assertEqual(call('queue', dict(session_id=first['session_id'], action='list'))[1]['messages'][0]['message_id'], waiting['message_id'])

    def test_quit_rejects_recovery_after_zero_count(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with self.recovery_mcp(read_port=port) as (state, call, event, _):
            _, turn = call('delegate', dict(workspace=state, prompt='recover_manual'))
            event('turn.recovery_required', turn, 'outcome_unknown')
            deadline = time.monotonic() + 5
            while self.quit_remaining(port):
                self.assertLess(time.monotonic(), deadline)
                time.sleep(.03)
            self.assertEqual(call('reconnect_session', turn), (True, {'status': 'app_exiting'}))
            self.assertEqual(call('inspect_session', turn)[1]['status'], 'unknown')

    def test_quit_waits_for_signed_completion_delivery(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with self.recovery_mcp(read_port=port) as (state, call, event, receiver):
            _, first = call('delegate', dict(workspace=state, prompt='hold_turn'))
            self.assertEqual(self.quit_remaining(port), 1)
            receiver.acknowledge = threading.Event()
            try:
                Path(state, 'release-turn').touch()
                event('turn.completed', first, 'end_turn')
                self.assertEqual(self.quit_remaining(port), 1)
            finally:
                receiver.acknowledge.set()
            deadline = time.monotonic() + 5
            while self.quit_remaining(port):
                self.assertLess(time.monotonic(), deadline)
                time.sleep(.03)

    def test_quit_retries_transient_completion_on_reopen(self):
        with ExitStack() as cleanup:
            receiver = cleanup.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), RecoveringReceiver))
            receiver.attempts = queue.Queue()
            receiver.failure_status = 503
            receiver.recovered = threading.Event()
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            cleanup.callback(receiver.shutdown)
            root = cleanup.enter_context(tempfile.TemporaryDirectory())
            with socket.socket() as sock:
                sock.bind(('127.0.0.1', 0))
                port = sock.getsockname()[1]
            url = f'http://127.0.0.1:{receiver.server_port}/callback'
            env = dict(SESSION_SCHEDULER_CALLBACK_URL=url, SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1',
                       SESSION_SCHEDULER_DESKTOP_START='1', SESSION_SCHEDULER_PARENT_PIPE='1')
            with self.workspace_mcp(root, root, read_port=port, extra=env) as (rpc, call):
                sub = rpc('events/subscribe', dict(name='turn.completed', arguments={},
                          delivery=dict(mode='webhook', url=url, secret=SECRET)))
                _, turn = call('delegate', dict(workspace=root, prompt='hold_turn'))
                self.assertEqual(self.quit_remaining(port), 1)
                Path(root, 'release-turn').touch()
                status, ident, subscription, payload, signed = receiver.attempts.get(timeout=5)
                self.assertEqual((status, ident, subscription, signed), (503, payload['eventId'], sub['id'], True))
                self.assertEqual(payload['data'], dict(turn_ref(turn), reason='end_turn'))
                deadline = time.monotonic() + 5
                while self.quit_remaining(port):
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.03)
            receiver.attempts = queue.Queue()
            receiver.recovered.set()
            with self.workspace_mcp(root, root, read_port=port, extra=env):
                self.assertEqual(receiver.attempts.get(timeout=5), (200, ident, subscription, payload, True))

    def test_quit_drains_completion_and_holds_until_desktop_reopens(self):
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as root:
            with self.workspace_mcp(root, root, read_port=port) as (_, call):
                _, first = call('delegate', dict(workspace=root, prompt='hold_turn'))
                self.assertEqual(self.quit_remaining(port), 1)
                self.assertEqual(self.desktop_rows(port)[0]['queue_pause'], 'app_exiting')
                self.assertEqual(call('delegate', dict(workspace=root, prompt='new')),
                                 (True, {'status': 'app_exiting'}))
                args = dict(session_id=first['session_id'], prompt='B', mode='restart', clientRequestId='quit')
                error, second = call('follow_up', args)
                self.assertFalse(error, second)
                self.assertEqual(second['delivery'], 'queued')
                Path(root, 'release-turn').touch()
                deadline = time.monotonic() + 5
                while self.quit_remaining(port):
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.03)
                self.assertEqual(self.desktop_rows(port)[0]['queued_count'], 1)
            with self.workspace_mcp(root, root, read_port=port) as (_, call):
                self.assertEqual(self.desktop_rows(port)[0]['queue_pause'], 'app_exiting')
                self.assertEqual(call('follow_up', args), (False, second))
            Path(root, 'reconciliation-state').write_text('idle')
            with self.workspace_mcp(root, root, read_port=port, extra={'SESSION_SCHEDULER_DESKTOP_START':'1'}) as (_, call):
                self.wait_queue_end(call, second)
                self.assertEqual(Path(root, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'B'])
                self.assertEqual(self.quit_remaining(port), 0)

    def test_queue_delivers_both_completions(self):
        with self.recovery_mcp() as (state, call, event, receiver):
            error, first = call('delegate', dict(workspace=state, prompt='hold_turn'))
            self.assertFalse(error, first)
            error, second = call('follow_up', dict(first, prompt='B'))
            self.assertFalse(error, second)
            Path(state, 'release-turn').touch()
            event('turn.completed', first, 'end_turn')
            event('turn.completed', dict(session_id=first['session_id'], turn_id=second['message_id']), 'end_turn')
            self.assertEqual(Path(state, 'reconciliation-prompts').read_text().splitlines(), ['hold_turn', 'B'])

    def test_recovery_events_and_explicit_reconnection_correlate_with_original_turn(self):
        with self.recovery_mcp() as (state, call, expect_event, receiver):
            error, auto = call('delegate', {'workspace': state, 'prompt': 'recover_auto'})
            self.assertFalse(error)
            expect_event('turn.completed', auto, 'end_turn')
            _, automatic = call('inspect_session', auto)
            self.assertEqual((automatic['status'], automatic['result']), ('completed', 'pong completo'))
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')
            self.assertFalse(call('archive_session', auto)[0])
            Path(state, 'interrupted.json').unlink()

            error, original = call('delegate', {'workspace': state, 'prompt': 'recover_manual'})
            self.assertFalse(error)
            notice = expect_event('turn.recovery_required', original, 'outcome_unknown')
            _, unresolved = call('inspect_session', original)
            self.assertEqual((unresolved['status'], unresolved['stop_reason']), ('unknown', None))
            self.assertEqual(json.loads(Path(state, 'interrupted.json').read_text())['loads'], 3)
            self.assertEqual(call('reconnect_session', original),
                             (False, dict(turn_ref(original), status='recovering')))
            for _ in range(100):
                _, current = call('inspect_session', original)
                if current['status'] == 'unknown':
                    break
                time.sleep(.05)
            self.assertEqual(current, unresolved)
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=1.2)

            Path(state, 'outcome-ready').touch()
            self.assertEqual(call('reconnect_session', original),
                             (False, dict(turn_ref(original), status='recovering')))
            completed = expect_event('turn.completed', original, 'end_turn')
            self.assertNotEqual(completed, notice)
            _, resolved = call('inspect_session', original)
            self.assertEqual(resolved, dict(unresolved, status='completed', stop_reason='end_turn', queue_pause=None))
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')
            self.assertTrue(call('reconnect_session', original)[0])
            error, follow_up = call('follow_up', dict(original, prompt='recall'))
            self.assertFalse(error)
            self.assertEqual(follow_up['session_id'], original['session_id'])
            self.assertNotEqual(follow_up['turn_id'], original['turn_id'])
            expect_event('turn.completed', follow_up, 'end_turn')
            _, continued = call('inspect_session', follow_up)
            self.assertEqual(continued['result'], 'pong')
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=1.2)

            Path(state, 'interrupted.json').unlink()
            Path(state, 'outcome-ready').unlink()
            error, original = call('delegate', {'workspace': state, 'prompt': 'recover_no_evidence'})
            self.assertFalse(error)
            expect_event('turn.recovery_required', original, 'outcome_unknown')
            _, unresolved = call('inspect_session', original)
            self.assertEqual((unresolved['status'], unresolved['stop_reason']), ('unknown', None))
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=1.2)

            self.assertEqual(call('queue', dict(original, action='resume')), (False, dict(resumed=True)))
            error, follow_up = call('follow_up', dict(original, prompt='recall'))
            self.assertFalse(error)
            self.assertEqual(follow_up['session_id'], original['session_id'])
            self.assertNotEqual(follow_up['turn_id'], original['turn_id'])
            expect_event('turn.completed', follow_up, 'end_turn')
            _, continued = call('inspect_session', follow_up)
            self.assertEqual((continued['result'], continued['acp_session_id']),
                             ('pong', unresolved['acp_session_id']))
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=1.2)

    def test_recovery_preserves_repeated_tool_observations_across_text(self):
        with self.recovery_mcp() as (state, call, expect_event, receiver):
            prompt = 'recover_repeated_tool'
            error, original = call('delegate', {'workspace': state, 'prompt': prompt})
            self.assertFalse(error)
            expect_event('turn.recovery_required', original, 'outcome_unknown')
            expected = [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                {'role': 'agent', 'text': ' listo'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'completed'},
            ]
            _, before = call('inspect_session', original)
            self.assertEqual((before['status'], before['result'], before['history']),
                             ('unknown', 'pong listo', expected))
            self.assertEqual(json.loads(Path(state, 'interrupted.json').read_text())['loads'], 3)
            Path(state, 'outcome-ready').touch()
            self.assertEqual(call('reconnect_session', original),
                             (False, dict(turn_ref(original), status='recovering')))
            expect_event('turn.completed', original, 'end_turn')
            _, after = call('inspect_session', original)
            self.assertEqual(after, dict(before, status='completed', stop_reason='end_turn', queue_pause=None))
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=.3)

    def test_recovery_preserves_observed_subsequence_and_adds_final_tool_states(self):
        with self.recovery_mcp() as (state, call, expect_event, _):
            prompt = 'recover_history_multiplicity'
            error, original = call('delegate', {'workspace': state, 'prompt': prompt})
            self.assertFalse(error)
            expect_event('turn.recovery_required', original, 'outcome_unknown')
            before = call('inspect_session', original)[1]['history']
            self.assertEqual(before, [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'completed'},
                {'role': 'agent', 'text': ' otra'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                {'role': 'agent', 'text': ' otra'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
            ])

            Path(state, 'outcome-ready').touch()
            self.assertFalse(call('reconnect_session', original)[0])
            expect_event('turn.completed', original, 'end_turn')
            after = call('inspect_session', original)[1]
            self.assertEqual(after['result'], 'pong otra otra final')
            self.assertEqual([entry['text'] for entry in after['history']
                              if entry.get('role') == 'agent'],
                             ['pong', ' otra', ' otra', ' final'])
            remaining = iter(after['history'])
            for entry in before:
                self.assertIn(entry, remaining)
            for tool, statuses in (('A', ['completed', 'in_progress', 'completed']),
                                   ('B', ['in_progress', 'in_progress', 'failed'])):
                self.assertEqual([entry['status'] for entry in after['history']
                                  if entry.get('tool_call_id') == tool], statuses)
            self.assertEqual(len(after['history']), len(before) + 3)
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')

    def test_recovery_does_not_treat_conflicting_or_obsolete_tool_status_as_final(self):
        with self.recovery_mcp() as (state, call, expect_event, _):
            prompt = 'recover_conflicting_tools'
            error, original = call('delegate', {'workspace': state, 'prompt': prompt})
            self.assertFalse(error)
            expect_event('turn.completed', original, 'end_turn')
            record = call('inspect_session', original)[1]
            self.assertEqual(record['history'], [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'C', 'status': 'completed'},
            ])

    def test_recovery_merges_interleaved_tool_updates(self):
        with self.recovery_mcp() as (state, call, expect_event, _):
            prompt = 'recover_interleaved_tools'
            error, original = call('delegate', {'workspace': state, 'prompt': prompt})
            self.assertFalse(error)
            expect_event('turn.completed', original, 'end_turn')
            _, record = call('inspect_session', original)
            self.assertEqual((record['status'], record['result'], record['history']), (
                'completed', 'pong completo', [
                    {'role': 'user', 'text': prompt},
                    {'role': 'agent', 'text': 'pong'},
                    {'role': 'agent', 'text': ' completo'},
                    {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                    {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                    {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'completed'},
                    {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'completed'},
                ],
            ))
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')

    def test_recovery_preserves_text_between_tools_and_across_turns(self):
        with self.recovery_mcp() as (state, call, expect_event, _):
            error, first = call('delegate', {'workspace': state, 'prompt': 'remember:repeat'})
            self.assertFalse(error)
            expect_event('turn.completed', first, 'end_turn')
            _, before = call('inspect_session', first)
            self.assertEqual(before['result'], 'pong completo')

            prompt = 'recover_interleaved_text'
            error, second = call('follow_up', dict(first, prompt=prompt))
            self.assertFalse(error)
            self.assertNotEqual(second['turn_id'], first['turn_id'])
            expect_event('turn.completed', second, 'end_turn')
            _, after = call('inspect_session', second)
            self.assertEqual(after['result'], 'pong completo')
            self.assertEqual(after['history'], before['history'] + [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                {'role': 'agent', 'text': ' com'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'completed'},
                {'role': 'agent', 'text': 'pleto'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'completed'},
            ])

    def test_partial_recovery_keeps_observed_text_without_confirming_outcome(self):
        with self.recovery_mcp() as (state, call, expect_event, receiver):
            prompt = 'recover_partial'
            error, original = call('delegate', {'workspace': state, 'prompt': prompt})
            self.assertFalse(error)
            expect_event('turn.recovery_required', original, 'outcome_unknown')
            _, record = call('inspect_session', original)
            self.assertEqual((record['status'], record['result'], record['stop_reason']),
                             ('unknown', 'pong completo', None))
            self.assertEqual(record['history'], [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'in_progress'},
                {'role': 'agent', 'text': ' com'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'B', 'status': 'completed'},
                {'type': 'tool_call', 'tool_call_id': 'A', 'status': 'completed'},
                {'role': 'agent', 'text': 'pleto'},
            ])
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=.3)

    def test_unmarked_replay_does_not_replace_a_turn_in_multi_turn_history(self):
        with self.recovery_mcp() as (state, call, expect_event, _):
            error, first = call('delegate', {'workspace': state, 'prompt': 'remember:repeat'})
            self.assertFalse(error)
            expect_event('turn.completed', first, 'end_turn')
            _, before = call('inspect_session', first)
            self.assertEqual(before['result'], 'pong completo')

            prompt = 'recover_unmarked'
            error, second = call('follow_up', dict(first, prompt=prompt))
            self.assertFalse(error)
            expect_event('turn.completed', second, 'end_turn')
            _, after = call('inspect_session', second)
            self.assertEqual((after['status'], after['result']), ('completed', 'pong'))
            self.assertEqual(after['history'], before['history'] + [
                {'role': 'user', 'text': prompt},
                {'role': 'agent', 'text': 'pong'},
            ])

    def test_reconnect_resolves_older_turn_without_replacing_follow_up(self):
        with self.recovery_mcp() as (state, call, expect_event, receiver):
            error, original = call('delegate', {'workspace': state, 'prompt': 'recover_late'})
            self.assertFalse(error)
            expect_event('turn.recovery_required', original, 'outcome_unknown')
            pending = Path(state, 'pending-events.json')
            def wait_for_acknowledgement():
                deadline = time.monotonic() + 7
                while json.loads(pending.read_text()):
                    if time.monotonic() >= deadline:
                        self.fail('event was not acknowledged')
                    time.sleep(.05)

            wait_for_acknowledgement()

            self.assertEqual(call('inspect_session', original)[1]['status'], 'unknown')
            self.assertEqual(call('queue', dict(original, action='resume')), (False, dict(resumed=True)))
            error, newer = call('follow_up', dict(original, prompt='explicit follow-up'))
            self.assertFalse(error)
            self.assertEqual(newer['session_id'], original['session_id'])
            self.assertNotEqual(newer['turn_id'], original['turn_id'])
            self.assertTrue(call('reconnect_session', original)[0])
            expect_event('turn.completed', newer, 'end_turn')
            latest = call('inspect_session', newer)[1]
            self.assertEqual((latest['status'], latest['result']), ('completed', 'fixture result'))
            self.assertEqual(latest['unresolved_turn_ids'], [original['turn_id']])
            self.assertTrue(call('reconnect_session', dict(original, turn_id='unrelated'))[0])
            self.assertTrue(call('archive_session', original)[0])

            ready = Path(state, 'outcome-ready')
            interrupted = Path(state, 'interrupted.json')
            for mismatch in (None, 'session', 'turn'):
                if mismatch:
                    ready.write_text(mismatch)
                self.assertEqual(call('reconnect_session', original),
                                 (False, dict(turn_ref(original), status='recovering')))
                for _ in range(100):
                    current = call('inspect_session', newer)[1]
                    if current == latest:
                        break
                    time.sleep(.02)
                else:
                    self.fail('nonmatching evidence changed the outcome or transcript')
                with self.assertRaises(queue.Empty):
                    receiver.messages.get(timeout=.3)

            wait_for_acknowledgement()
            pending.unlink()
            pending.mkdir()
            ready.write_text('')
            self.assertEqual(call('reconnect_session', original),
                             (False, dict(turn_ref(original), status='recovering')))
            tid = original['turn_id']
            for _ in range(100):
                current = call('inspect_session', newer)[1]
                if current['previous_turns'][tid]['status'] == 'completion_pending':
                    break
                time.sleep(.02)
            else:
                self.fail('historical completion did not wait for the outbox')
            self.assertEqual(current['unresolved_turn_ids'], [tid])
            for key in ('turn_id', 'status', 'stop_reason', 'result'):
                self.assertEqual(current[key], latest[key])
            for _ in range(3):
                self.assertTrue(call('reconnect_session', original)[0])
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=.4)

            pending.rmdir()
            expect_event('turn.completed', original, 'end_turn')
            resolved = call('inspect_session', newer)[1]
            self.assertEqual(resolved['unresolved_turn_ids'], [])
            outcome = resolved['previous_turns'][tid]
            self.assertEqual((outcome['status'], outcome['stop_reason'], outcome['result']),
                             ('completed', 'end_turn', 'pong completo'))
            self.assertEqual(resolved['history'], [
                {'role': 'user', 'text': 'recover_late'},
                {'role': 'agent', 'text': 'pong'},
                {'role': 'agent', 'text': ' completo'},
                {'type': 'tool_call', 'tool_call_id': 'tail-tool', 'status': 'in_progress'},
                {'type': 'tool_call', 'tool_call_id': 'tail-tool', 'status': 'completed'},
                {'role': 'user', 'text': 'explicit follow-up'},
                {'role': 'agent', 'text': 'fixture result'},
            ])
            for key in ('turn_id', 'status', 'stop_reason', 'result'):
                self.assertEqual(resolved[key], latest[key])
            self.assertTrue(call('reconnect_session', original)[0])
            self.assertEqual(call('inspect_session', newer)[1], resolved)
            self.assertFalse(call('archive_session', newer)[0])
            self.assertEqual(Path(state, 'invocations').read_text(), 'x')
            self.assertEqual(json.loads(interrupted.read_text())['follow_ups'],
                             [['explicit follow-up', 'fixture result']])
            with self.assertRaises(queue.Empty):
                receiver.messages.get(timeout=1.2)

    def test_verified_webhooks_for_confirmed_outcomes(self):
        receiver=ThreadingHTTPServer(('127.0.0.1',0),Receiver); receiver.messages=queue.Queue(); receiver.wrong=True
        threading.Thread(target=receiver.serve_forever,daemon=True).start()
        with socket.socket() as sock:
            sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
        with tempfile.TemporaryDirectory() as state:
            callback=f'http://127.0.0.1:{receiver.server_port}/callback'
            register(state, state)
            env = dict(os.environ, SESSION_SCHEDULER_HTTP_PORT=str(port), SESSION_SCHEDULER_BEARER_TOKEN='test-token', SESSION_SCHEDULER_ACCOUNT='test-account', SESSION_SCHEDULER_STATE_DIR=state, SESSION_SCHEDULER_CALLBACK_URL=callback, SESSION_SCHEDULER_CALLBACK_IP='127.0.0.1', SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK='1', SESSION_SCHEDULER_RUNTIME_MODE_CEILING='supervised', SESSION_SCHEDULER_ACP_COMMAND=FIXTURE, CONTROL_PLANE_API_KEY='hidden', OPENAI_ADMIN_KEY='hidden')
            p=subprocess.Popen([BIN],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            try:
                for _ in range(100):
                    try: conn=http.client.HTTPConnection('127.0.0.1',port,timeout=5); conn.connect(); break
                    except OSError: time.sleep(.05)
                else: self.fail('HTTP listener did not start')
                headers={'Content-Type':'application/json','Accept':'application/json, text/event-stream','Authorization':'Bearer test-token'}
                def rpc(method, params):
                    conn.request('POST','/mcp',json.dumps({'jsonrpc':'2.0','id':1,'method':method,'params':params}),headers)
                    response=conn.getresponse(); self.assertEqual(response.status,200); return json.loads(response.read())
                subscription={'name':'turn.completed','arguments':{},'delivery':{'mode':'webhook','url':callback,'secret':SECRET}}
                bad=json.loads(json.dumps(subscription)); bad['delivery']['url']=callback+'-unlisted'
                self.assertIn('error',rpc('events/subscribe',bad))
                receiver.wrong = False
                receiver.response_status = 408
                self.assertEqual(rpc('events/subscribe', subscription)['error'], {
                    'code': -32015, 'message': 'CallbackEndpointError',
                    'data': {'reason': 'challenge_failed'},
                })
                challenge, sig, expected, _ = receiver.messages.get(timeout=3)
                self.assertEqual(challenge['type'], 'verification')
                self.assertEqual(sig, expected)
                receiver.response_status = 200
                receiver.wrong = True
                self.assertIn('error',rpc('events/subscribe',subscription))
                challenge, sig, expected, _=receiver.messages.get(timeout=3)
                self.assertEqual(challenge['type'],'verification'); self.assertEqual(sig,expected)
                receiver.wrong=False
                subscribed=rpc('events/subscribe',subscription)['result']['id']
                challenge, sig, expected, subid=receiver.messages.get(timeout=3)
                self.assertEqual(challenge['type'],'verification'); self.assertEqual(sig,expected); self.assertEqual(subid,subscribed)
                self.assertEqual(rpc('events/subscribe',subscription)['result']['id'],subscribed)
                with self.assertRaises(queue.Empty): receiver.messages.get(timeout=.3)
                for prompt in ('check_scheduler_environment','error'):
                    result=rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':prompt}})['result']
                    ids=json.loads(result['content'][0]['text'])
                    event,sig,expected,subid=receiver.messages.get(timeout=5)
                    self.assertEqual(sig,expected); self.assertEqual(subid,subscribed)
                    self.assertEqual(event['name'],'turn.completed'); self.assertEqual(set(event['data']),{'session_id','turn_id','reason'})
                    self.assertEqual(event['data']['session_id'],ids['session_id']); self.assertEqual(event['data']['turn_id'],ids['turn_id'])
                    self.assertEqual(event['data']['reason'],'end_turn' if prompt=='check_scheduler_environment' else 'failed')
                    self.assertTrue(event['eventId'])
                for prompt, reason in [('wait_cancel', 'cancelled'), ('race_cancel', 'end_turn')]:
                    ids=json.loads(rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':prompt}})['result']['content'][0]['text'])
                    deadline=time.monotonic()+3
                    while not (Path(state)/'prompt-ready').exists() and time.monotonic()<deadline: time.sleep(.01)
                    self.assertTrue((Path(state)/'prompt-ready').exists(), 'fixture prompt was not submitted')
                    (Path(state)/'prompt-ready').unlink()
                    self.assertFalse(rpc('tools/call',{'name':'cancel_turn','arguments':ids})['result']['isError'])
                    deadline=time.monotonic()+3
                    while not (Path(state)/'cancel-ready').exists() and time.monotonic()<deadline: time.sleep(.01)
                    self.assertTrue((Path(state)/'cancel-ready').exists(), 'fixture did not receive cancellation')
                    (Path(state)/'cancel-ready').unlink()
                    current=json.loads(rpc('tools/call',{'name':'inspect_session','arguments':{'session_id':ids['session_id']}})['result']['content'][0]['text'])
                    self.assertEqual(current['status'],'cancelling')
                    self.assertTrue(rpc('tools/call',{'name':'archive_session','arguments':{'session_id':ids['session_id']}})['result']['isError'])
                    with self.assertRaises(queue.Empty): receiver.messages.get(timeout=.2)
                    (Path(state)/'release-cancel').write_text('go')
                    event,sig,expected,subid=receiver.messages.get(timeout=5)
                    self.assertEqual(sig,expected); self.assertEqual(subid,subscribed)
                    self.assertEqual(event['name'],'turn.completed'); self.assertTrue(event['eventId'])
                    self.assertEqual(event['data'], {'session_id':ids['session_id'],'turn_id':ids['turn_id'],'reason':reason})
                    with self.assertRaises(queue.Empty): receiver.messages.get(timeout=.2)
                first = json.loads(rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':'remember:blue'}})['result']['content'][0]['text'])
                event1,sig,expected,subid=receiver.messages.get(timeout=5)
                self.assertEqual(sig,expected); self.assertEqual(subid,subscribed)
                second = json.loads(rpc('tools/call',{'name':'follow_up','arguments':{'runtimeMode':'supervised','session_id':first['session_id'],'prompt':'recall'}})['result']['content'][0]['text'])
                event2,sig,expected,subid=receiver.messages.get(timeout=5)
                self.assertEqual(sig,expected); self.assertEqual(subid,subscribed)
                self.assertEqual(second['session_id'], first['session_id'])
                self.assertNotEqual(second['turn_id'], first['turn_id'])
                self.assertEqual(event1['data'], {'session_id':first['session_id'],'turn_id':first['turn_id'],'reason':'end_turn'})
                self.assertEqual(event2['data'], {'session_id':second['session_id'],'turn_id':second['turn_id'],'reason':'end_turn'})
                self.assertNotEqual(event1['eventId'], event2['eventId'])
                rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':'disconnect'}})
                with self.assertRaises(queue.Empty): receiver.messages.get(timeout=1.5)
                conn.close(); p.kill(); p.wait()
                p=subprocess.Popen([BIN],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                for _ in range(100):
                    try: conn=http.client.HTTPConnection('127.0.0.1',port,timeout=5); conn.connect(); break
                    except OSError: time.sleep(.05)
                else: self.fail('HTTP listener did not restart')
                self.assertEqual(rpc('events/subscribe',subscription)['result']['id'],subscribed)
                with self.assertRaises(queue.Empty): receiver.messages.get(timeout=.3)
                result=rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':'error'}})['result']
                ids=json.loads(result['content'][0]['text'])
                event,sig,expected,subid=receiver.messages.get(timeout=5)
                self.assertEqual(sig,expected); self.assertEqual(subid,subscribed); self.assertEqual(event['data']['turn_id'],ids['turn_id'])
                rotated=json.loads(json.dumps(subscription)); rotated['delivery']['secret']='whsec_'+base64.b64encode(b'abcdefghijklmnopqrstuvwxyz123456').decode()
                self.assertEqual(rpc('events/subscribe',rotated)['result']['id'],subscribed)
                challenge,_,_,_=receiver.messages.get(timeout=3)
                self.assertEqual(challenge['type'],'verification')
                unsub={'name':'turn.completed','arguments':{},'delivery':{'mode':'webhook','url':callback}}
                self.assertEqual(rpc('events/unsubscribe',unsub)['result'],{})
                rpc('tools/call',{'name':'delegate','arguments':{'runtimeMode':'supervised','workspace':state,'prompt':'error'}})
                with self.assertRaises(queue.Empty): receiver.messages.get(timeout=1.5)
                short=json.loads(json.dumps(subscription)); short['ttlMs']=100
                rpc('events/subscribe',short); receiver.messages.get(timeout=3)
                time.sleep(1.5)
                self.assertEqual(json.loads((Path(state)/'event-subscriptions.json').read_text()),[])
            finally:
                conn.close(); p.kill(); p.wait(); receiver.shutdown(); receiver.server_close()
if __name__ == '__main__': unittest.main()
