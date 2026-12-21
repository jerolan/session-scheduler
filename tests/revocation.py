import hmac
import json
import queue
import socket
import tempfile
import threading
import unittest
from contextlib import ExitStack, contextmanager
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import http_events


class Revocation(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp
    workspace_session = http_events.HttpEvents.workspace_session

    def test_removal_keeps_completion_delivery_for_an_active_turn(self):
        with self.granted_core() as (start, receiver, guard, _, subscription, workspace, state):
            grant = 'a' * 64
            guard.permitted.add(grant)
            receiver.recovered.set()
            with start() as (rpc, call):
                sub = rpc('events/subscribe', dict(subscription, _schedulerGrant=grant))
                error, ids = call('delegate', dict(workspace=str(workspace),prompt='hold_turn'))
                self.assertFalse(error, ids)
                http_events.register(state)
                (workspace / 'release-turn').touch()
                code, _, recipient, event, signed = receiver.attempts.get(timeout=5)
                self.assertEqual((code, recipient, signed), (200, sub['id'], True))
                self.assertEqual(event['data'], dict(http_events.turn_ref(ids), reason='end_turn'))
                self.assertFalse(call('archive_session',ids)[0])
                self.assertTrue(call('inspect_session',ids)[1]['archived'])

    def test_private_snapshot_correlates_only_the_exact_acknowledged_turn_after_restart(self):
        with self.granted_core() as (start, receiver, guard, request, subscription, workspace, _):
            grant, other = 'a' * 64, 'b' * 64
            guard.permitted.update((grant, other))
            receiver.recovered.set()
            with start() as (rpc, call):
                first = rpc('events/subscribe', dict(subscription, _schedulerGrant=grant))
                _, ids = call('delegate', {'workspace': str(workspace), 'prompt': 'hello'})
                code, event_id, recipient, event, signed = receiver.attempts.get(timeout=5)
                self.assertEqual((code, recipient, signed), (200, first['id'], True))
                self.assertEqual(event['data'], dict(http_events.turn_ref(ids), reason='end_turn'))
                self.assertNotIn('receipt', request('/sessions', reader=True)[1])
                _, unrelated = call('delegate', {'workspace': str(workspace), 'prompt': 'hold_turn'})
                error, newer = call('follow_up', {'session_id': ids['session_id'], 'prompt': 'hold_turn'})
                self.assertFalse(error, newer)
                self.assertNotEqual(newer['turn_id'], ids['turn_id'])

            with start() as (rpc, _):
                def confirm(session, event, grant_id):
                    result = rpc('tools/call', {'name': 'confirm_event', '_schedulerGrant': grant_id,
                                                'arguments': {'session_id': session, 'event_id': event}})
                    return json.loads(result['content'][0]['text'])['confirmed']

                session_id = ids['session_id']
                self.assertFalse(confirm(session_id, event_id, other))
                self.assertFalse(confirm(unrelated['session_id'], event_id, grant))
                self.assertFalse(confirm(session_id, 'evt_unknown', grant))
                snapshot = request('/sessions', reader=True)[1]
                self.assertNotIn('receipt', snapshot)
                current = next(row for row in snapshot['sessions'] if row['session_id'] == session_id)
                self.assertEqual(current['turn_id'], newer['turn_id'])
                self.assertTrue(confirm(session_id, event_id, grant))
                self.assertFalse(confirm(session_id, event_id, grant))
                self.assertEqual(request('/sessions', reader=True)[1]['receipt'], dict(http_events.turn_ref(ids), event_id=event_id))

            with start():
                snapshot = request('/sessions', reader=True)[1]
                self.assertEqual(snapshot['receipt'], dict(http_events.turn_ref(ids), event_id=event_id))
                self.assertEqual(snapshot['confirmed_event'], event_id)

    def test_core_only_revocation_discards_just_one_grant_and_survives_restart(self):
        with self.granted_core() as (start, receiver, guard, request, subscription, workspace, state):
            grant, other = 'a' * 64, 'b' * 64
            guard.permitted.update((grant, other))
            payload = {'grant': grant}
            path = '/revoke-grant'
            with start() as (rpc, call):
                revoked = rpc('events/subscribe', dict(subscription, _schedulerGrant=grant))
                retained = rpc('events/subscribe', dict(subscription, _schedulerGrant=other))
                _, ids = call('delegate', {'workspace': str(workspace), 'prompt': 'hello'})
                attempts = [receiver.attempts.get(timeout=5) for _ in range(2)]
                self.assertCountEqual([attempt[2] for attempt in attempts], [revoked['id'], retained['id']])
                self.assertTrue(all(attempt[0] == 503 for attempt in attempts))
                self.assertEqual(request(path, payload)[0], 401)
                self.assertEqual(request(path, payload, token='reader')[0], 401)
                self.assertEqual(request(path, payload, reader=True, method='POST')[0], 404)
                self.assertEqual(request(path, payload, token='test-token', origin='http://localhost')[0], 403)
                self.assertEqual(request(path, payload, token='test-token', method='GET')[0], 405)
                for invalid in ({}, {'grant': 'a' * 63}, {'grant': 'g' * 64}, dict(payload, extra=True)):
                    self.assertEqual(request(path, invalid, token='test-token')[0], 400)
                self.assertEqual(request(path, payload, token='test-token'), (200, {'revoked': True}))
                self.assertEqual(request(path, payload, token='test-token'), (200, {'revoked': True}))
                self.assertEqual(self.workspace_session(call, ids, 'completed')['turn_id'], ids['turn_id'])
                subscriptions = json.loads((state / 'event-subscriptions.json').read_text())
                pending = json.loads((state / 'pending-events.json').read_text())
                self.assertEqual([sub['id'] for sub in subscriptions], [retained['id']])
                self.assertEqual([event['subscription_id'] for event in pending], [retained['id']])

            # The delivery guard still permits both grants, but the core must not resurrect
            # the revoked subscription or its queued callback.
            while not receiver.attempts.empty():
                self.assertEqual(receiver.attempts.get_nowait()[0], 503)
            receiver.recovered.set()
            with start() as (rpc, call):
                status, _, recipient, event, _ = receiver.attempts.get(timeout=5)
                self.assertEqual((status, recipient, event['data']), (200, retained['id'], dict(http_events.turn_ref(ids), reason='end_turn')))
                with self.assertRaisesRegex(KeyError, 'result'):
                    rpc('events/subscribe', dict(subscription, _schedulerGrant=grant))
                _, fresh = call('delegate', {'workspace': str(workspace), 'prompt': 'fresh'})
                _, _, recipient, event, _ = receiver.attempts.get(timeout=5)
                self.assertEqual((recipient, event['data']), (retained['id'], dict(http_events.turn_ref(fresh), reason='end_turn')))
                self.assertEqual(self.workspace_session(call, fresh, 'completed')['turn_id'], fresh['turn_id'])
                with self.assertRaises(queue.Empty):
                    receiver.attempts.get(timeout=1.2)

    def test_legacy_confirmation_stays_readable_without_inventing_a_turn(self):
        with self.granted_core() as (start, _, _, request, subscription, workspace, state):
            grant = 'a' * 64
            with start() as (_, call):
                _, ids = call('delegate', {'workspace': str(workspace), 'prompt': 'hello'})
                self.workspace_session(call, ids, 'completed')
            legacy = state / 'event-subscriptions.json'
            legacy.touch(mode=0o600)
            legacy.write_text(json.dumps([{
                'account': 'test-account', 'id': 'sub_fixture', 'grant': grant,
                'url': subscription['delivery']['url'], 'secret': http_events.SECRET,
                'expires': '2099-01-01T00:00:00Z',
                'confirmed': ['2020-01-01T00:00:00Z', 'evt_previous'],
                'accepted': [[ids['session_id'], 'evt_legacy']],
            }]))
            with start() as (rpc, _):
                snapshot = request('/sessions', reader=True)[1]
                self.assertEqual(snapshot['confirmed_event'], 'evt_previous')
                self.assertNotIn('receipt', snapshot)
                result = rpc('tools/call', {'name': 'confirm_event', '_schedulerGrant': grant,
                                            'arguments': {'session_id': ids['session_id'], 'event_id': 'evt_legacy'}})
                self.assertEqual(json.loads(result['content'][0]['text']), {'confirmed': True})
                snapshot = request('/sessions', reader=True)[1]
                self.assertEqual(snapshot['confirmed_event'], 'evt_legacy')
                self.assertNotIn('receipt', snapshot)

    @contextmanager
    def granted_core(self):
        class Guard(BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length']))
                grant = json.loads(body)['grant']
                allowed = grant in self.server.permitted
                proof = hmac.digest(b'test-token', body, 'sha256').hex().encode()
                self.send_response(200 if allowed else 403)
                self.end_headers()
                if allowed:
                    self.wfile.write(proof)

            def log_message(self, *args):
                pass

        with ExitStack() as stack:
            root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
            receiver = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), http_events.RecoveringReceiver))
            receiver.attempts = queue.Queue()
            receiver.failure_status = 503
            receiver.recovered = threading.Event()
            guard = stack.enter_context(ThreadingHTTPServer(('127.0.0.1', 0), Guard))
            guard.permitted = set()
            for server in (receiver, guard):
                threading.Thread(target=server.serve_forever, daemon=True).start()
                stack.callback(server.shutdown)
            state, workspace = root / 'state', root / 'workspace'
            state.mkdir(mode=0o700)
            workspace.mkdir()
            policy = root / 'environment.json'
            policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
            callback = f'http://127.0.0.1:{receiver.server_port}/callback'
            extra = {
                'SESSION_SCHEDULER_ENVIRONMENT_FILE': str(policy),
                'SESSION_SCHEDULER_CALLBACK_URL': callback,
                'SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK': '1',
                'SESSION_SCHEDULER_DELIVERY_PORT': str(guard.server_port),
            }
            with socket.socket() as sock:
                sock.bind(('127.0.0.1', 0))
                reader_port = sock.getsockname()[1]

            def start():
                return self.workspace_mcp(state, workspace, read_port=reader_port, extra=extra)

            def request(path, body=None, token=None, *, reader=False, method=None, origin=None):
                conn = HTTPConnection('127.0.0.1', reader_port if reader else self.mcp_port, timeout=3)
                headers = {'Content-Type': 'application/json'}
                if reader:
                    token = 'reader'
                if token:
                    headers['Authorization'] = f'Bearer {token}'
                if origin:
                    headers['Origin'] = origin
                try:
                    conn.request(method or ('GET' if reader else 'POST'), path,
                                 None if body is None else json.dumps(body), headers)
                    response = conn.getresponse()
                    data = response.read()
                    return response.status, json.loads(data) if data else None
                finally:
                    conn.close()

            subscription = {
                'name': 'turn.completed', 'arguments': {},
                'delivery': {'mode': 'webhook', 'url': callback, 'secret': http_events.SECRET},
            }
            yield start, receiver, guard, request, subscription, workspace, state

    def test_regrant_preserves_history_without_replaying_revoked_deliveries(self):
        with tempfile.TemporaryDirectory() as root, ThreadingHTTPServer(
            ('127.0.0.1', 0), http_events.RecoveringReceiver
        ) as receiver:
            receiver.attempts = queue.Queue()
            receiver.failure_status = 503
            receiver.recovered = threading.Event()
            threading.Thread(target=receiver.serve_forever, daemon=True).start()
            try:
                self.check_revocation(Path(root), receiver)
            finally:
                receiver.shutdown()

    def check_revocation(self, root, receiver):
        state, allowed, other = (root / name for name in ('state', 'allowed', 'other'))
        for path in (state, allowed, other):
            path.mkdir(mode=0o700)
        policy = root / 'environment.json'
        callback = f'http://127.0.0.1:{receiver.server_port}/callback'
        extra = {
            'SESSION_SCHEDULER_ENVIRONMENT_FILE': str(policy),
            'SESSION_SCHEDULER_CALLBACK_URL': callback,
            'SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK': '1',
        }
        subscription = {
            'name': 'turn.completed', 'arguments': {},
            'delivery': {'mode': 'webhook', 'url': callback, 'secret': http_events.SECRET},
        }

        def grant(workspace):
            http_events.register(state, workspace)
            policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))

        def expect_delivery(status, sub, ids):
            actual, event_id, recipient, event, signed = receiver.attempts.get(timeout=5)
            self.assertTrue(signed)
            self.assertEqual((actual, recipient), (status, sub['id']))
            self.assertEqual(event['eventId'], event_id)
            self.assertEqual(event['data'], dict(http_events.turn_ref(ids), reason='end_turn'))

        with self.workspace_mcp(state, '', extra=extra) as (rpc, call):
            def delegate(workspace, prompt):
                error, ids = call('delegate', dict(workspace=str(workspace), prompt=prompt))
                self.assertFalse(error, ids)
                return ids

            grant(allowed)
            sub = rpc('events/subscribe', subscription)
            held = delegate(allowed, 'hold_turn')
            queued = delegate(allowed, 'hello')
            expect_delivery(503, sub, queued)
            policy.write_text('{')
            receiver.recovered.set()
            (allowed / 'release-turn').touch()
            with self.assertRaises(queue.Empty):
                receiver.attempts.get(timeout=2.2)
            self.assertEqual({event['turn_id'] for event in json.loads((state / 'pending-events.json').read_text())},
                             {queued['turn_id'], held['turn_id']})
            grant(allowed)
            delivered = [receiver.attempts.get(timeout=6) for _ in range(2)]
            self.assertCountEqual([event['data']['turn_id'] for status, _, _, event, signed in delivered if signed and status == 200],
                                  [queued['turn_id'], held['turn_id']])
            receiver.recovered.clear()
            (allowed / 'release-turn').unlink()

            # Removing a workspace preserves its active turn and history.
            grant(other)
            outside = delegate(other, 'hold_turn')
            grant(allowed)
            sub = rpc('events/subscribe', subscription)
            self.assertFalse(call('inspect_session', outside)[0])
            held = delegate(allowed, 'hold_turn')
            pending = delegate(allowed, 'hello')
            before = self.workspace_session(call, pending, 'completed')
            self.assertTrue(before['history'])
            expect_delivery(503, sub, pending)

            policy.write_text(json.dumps(dict(revoked=True)))
            self.assertTrue(call('inspect_session', pending)[0])
            self.assertTrue(call('delegate', dict(workspace=str(allowed), prompt='blocked'))[0])
            # The RPC helper reads the success-only JSON-RPC result field.
            with self.assertRaisesRegex(KeyError, 'result'):
                rpc('events/subscribe', subscription)
            receiver.recovered.set()
            (allowed / 'release-turn').touch()
            with self.assertRaises(queue.Empty):
                receiver.attempts.get(timeout=2.2)

            grant(allowed)
            self.assertEqual(call('inspect_session', pending), (False, before))
            self.workspace_session(call, held, 'completed')
            renewed = rpc('events/subscribe', subscription)
            fresh = delegate(allowed, 'fresh')
            expect_delivery(200, renewed, fresh)
            with self.assertRaises(queue.Empty):
                receiver.attempts.get(timeout=1.5)
            grant(other)
            (other / 'release-turn').touch()
            self.workspace_session(call, outside, 'completed')


if __name__ == '__main__':
    unittest.main()
