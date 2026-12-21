"""Run against the same staged SDK and CLI as claude_questions.mjs --fixture."""
import sys, tempfile, time, unittest
from pathlib import Path
import http_events

class ClaudeRestart(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_restart_pauses_claude_until_resume(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            env = dict(SESSION_SCHEDULER_CLAUDE_COMMAND=str(Path(http_events.BIN).with_name('cli')),
                       FIXTURE_NODE=str(Path(http_events.BIN).with_name("node")), HOME=root, CLAUDE_CONFIG_DIR=root,
                       SESSION_SCHEDULER_RUNTIME_MODE_CEILING='full-access')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                error, first = call('delegate', dict(agent='claude', workspace=root, prompt="restart hold"))
                self.assertFalse(error, first)
                deadline = time.monotonic() + 5
                while True:
                    row = call('inspect_session', first)[1]
                    if (row.get('question') or {}).get('status') == 'pending': break
                    self.assertLess(time.monotonic(), deadline, row)
                    time.sleep(.02)
                _, second = call('follow_up', dict(first, prompt='auto', runtimeMode='auto'))
                self.assertEqual(second['delivery'], 'queued')
            with self.workspace_mcp(state, root, extra=env) as (_, call):
                self.assertEqual(call('inspect_session', first)[1].get('queue_pause'), 'recovery_required')
                self.assertEqual(call('queue', dict(first, action='resume')), (False, dict(resumed=True)))
                done = http_events.HttpEvents.wait_queue_end(self, call, second)
                self.assertEqual(done['native_session_id'], row['native_session_id'])
                self.assertEqual(done['result'], 'auto')
                self.assertEqual(done['unresolved_turn_ids'], [first['turn_id']])

if __name__ == '__main__':
    http_events.BIN = str(Path(sys.argv.pop(1)).resolve())
    unittest.main()
