import json
import queue
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path

import http_events


class Revocation(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp
    workspace_session = http_events.HttpEvents.workspace_session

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
        policy = root / 'access.json'
        callback = f'http://127.0.0.1:{receiver.server_port}/callback'
        extra = {
            'SESSION_SCHEDULER_ACCESS_FILE': str(policy),
            'SESSION_SCHEDULER_CALLBACK_URL': callback,
            'SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK': '1',
        }
        subscription = {
            'name': 'turn.completed', 'arguments': {},
            'delivery': {'mode': 'webhook', 'url': callback, 'secret': http_events.SECRET},
        }

        def grant(workspace):
            policy.write_text(json.dumps(dict(workspaces=[str(workspace)], start=True)))

        def expect_delivery(status, sub, ids):
            actual, event_id, recipient, event, signed = receiver.attempts.get(timeout=5)
            self.assertTrue(signed)
            self.assertEqual((actual, recipient), (status, sub['id']))
            self.assertEqual(event['eventId'], event_id)
            self.assertEqual(event['data'], dict(ids, reason='end_turn'))

        with self.workspace_mcp(state, '', extra=extra) as (rpc, call):
            def delegate(workspace, prompt):
                error, ids = call('delegate', dict(workspace=str(workspace), prompt=prompt))
                self.assertFalse(error, ids)
                return ids

            # Complete work outside the subscription's scope while it is active.
            grant(other)
            outside = delegate(other, 'hold_turn')
            grant(allowed)
            sub = rpc('events/subscribe', subscription)
            self.assertTrue(call('inspect_session', outside)[0])
            (other / 'release-turn').touch()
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
            self.workspace_session(call, outside, 'completed')


if __name__ == '__main__':
    unittest.main()
