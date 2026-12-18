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
            policy.write_text(json.dumps({'workspaces':[root],'start':True,'continue':True}))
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
            with self.workspace_mcp(state,'',extra=extra) as (_,call):
                self.assertEqual(call('follow_up',follow),(False,ids))
                self.assertEqual(call('inspect_session',ids)[1]['messages'],row['messages'])

if __name__=='__main__':unittest.main()
