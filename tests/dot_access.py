import json, tempfile, unittest
from pathlib import Path
import http_events

class DotAccess(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def test_local_grant_controls_calls_and_visibility(self):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            allowed = Path(root,'allowed')
            allowed.mkdir()
            policy = Path(root,'access.json')
            extra = {'SESSION_SCHEDULER_ACCESS_FILE': str(policy)}
            args = dict(workspace=str(allowed), prompt='hello')
            with self.workspace_mcp(state, '', extra=extra) as (_,call):
                self.assertTrue(call('delegate',args)[0])
                policy.write_text(json.dumps(dict(workspaces=[str(allowed)])))
                self.assertTrue(call('delegate',args)[0])
                policy.write_text(json.dumps(dict(workspaces=[str(allowed)],start=True)))
                self.assertTrue(call('delegate',dict(args,workspace=root))[0])
                self.assertTrue(call('approve_workspace',dict(attempt_id='x'))[0])
                error,ids = call('delegate',args)
                self.assertFalse(error,ids)
                self.assertEqual(len(call('list_sessions',{})[1]),1)
                self.assertTrue(call('follow_up',dict(ids,prompt='more'))[0])
                policy.write_text(json.dumps(dict(workspaces=[root])))
                self.assertEqual(call('list_sessions',{}),(False,[]))
                self.assertTrue(call('inspect_session',ids)[0])
                policy.write_text(json.dumps(dict(revoked=True)))
                self.assertTrue(call('list_sessions',{})[0])
                policy.write_text(json.dumps(dict(workspaces=[str(allowed)])))
                self.assertFalse(call('inspect_session',ids)[0])

if __name__ == '__main__':
    unittest.main()
