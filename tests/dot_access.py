import json, tempfile, unittest
from pathlib import Path
import http_events

class DotAccess(unittest.TestCase):
    raw_modes = True
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.state = Path(tmp.name)
        self.registry = self.state / 'workspaces.json'
        self.policy = self.state / 'environment.json'
        self.extra = {'SESSION_SCHEDULER_ENVIRONMENT_FILE': str(self.policy)}
        self.policy.write_text(json.dumps(dict(runtimeModeCeiling='auto-accept-edits')))
        self.projects = [dict(name=n, path=str(self.state/n)) for n in ('one','two')]
        for item in self.projects:
            Path(item['path']).mkdir()

    def test_live_registry_is_shared_by_stdio_and_http(self):
        import subprocess
        with self.workspace_mcp(self.state, "", extra=self.extra) as (_, call):
            with subprocess.Popen([http_events.BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                    env={"SESSION_SCHEDULER_STATE_DIR":str(self.state)}) as proc:
                for entries in [self.projects, self.projects[1:]]:
                    self.registry.write_text(json.dumps(entries))
                    proc.stdin.write(json.dumps(dict(jsonrpc="2.0",id=1,method="tools/call",
                        params=dict(name="list_workspaces",arguments={}))) + "\n")
                    proc.stdin.flush()
                    response = json.loads(proc.stdout.readline())["result"]
                    self.assertEqual(json.loads(response["content"][0]["text"]), entries)
                    self.assertEqual(call("list_workspaces",{}), (False,entries))

    def test_registry_updates_without_reconnecting(self):
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            self.assertEqual(call('list_workspaces',{}), (False, []))
            self.registry.write_text(json.dumps(self.projects))
            self.assertEqual(call('list_workspaces',{}), (False, self.projects))

    def test_delegate_in_both_then_remove_and_keep_history(self):
        self.registry.write_text(json.dumps(self.projects))
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            for item in self.projects:
                args = dict(workspace=item['path'], prompt='hello', runtimeMode='supervised')
                error,ids = call('delegate',args)
                self.assertFalse(error,ids)
                self.assertIn('session_id',ids)
            self.registry.write_text('[]')
            self.assertEqual(call('delegate',args)[1]['status'],'workspace_not_registered')
            self.assertFalse(call('inspect_session',ids)[0])
            self.assertEqual(len(call('list_sessions',{})[1]),2)
            self.assertEqual(call('follow_up',dict(ids,prompt='more',runtimeMode='auto-accept-edits'))[1]['status'],'workspace_not_registered')

    def test_required_mode_and_ceiling(self):
        self.registry.write_text(json.dumps(self.projects))
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            args = dict(workspace=self.projects[0]['path'], prompt='hello')
            for name in ['delegate','follow_up']:
                self.assertEqual(call(name,args)[1]['status'],'runtime_mode_required')
                self.assertEqual(call(name,dict(args,runtimeMode='full-access'))[1]['status'],'runtime_mode_exceeds_ceiling')
                self.assertEqual(call(name,dict(args,runtimeMode='read-only'))[1]['status'],'invalid_runtime_mode')
            self.policy.write_text('{"runtimeModeCeiling":"read-only"}')
            for name in ['delegate','follow_up','answer_question','archive_session','cancel_turn']:
                self.assertEqual(call(name,dict(args,runtimeMode='supervised')),(True,{'status':'read_only'}))
            self.assertEqual(call('list_sessions',{}),(False,[]))
            self.policy.write_text('{"revoked":true}')
            self.assertEqual(call('list_sessions',{}),(True,{'status':'access_denied'}))

    def test_oauth_grant_bound_to_route_and_caller(self):
        self.policy.write_text(json.dumps(dict(connection=dict(mode='open',generation='g'))))
        grant = self.state/'oauth-grant.json'
        grant.write_text(json.dumps(dict(generation='g',grant='active',runtimeModeCeiling='read-only')))
        with self.workspace_mcp(self.state, '', extra=self.extra) as (rpc,call):
            self.assertTrue(call('list_sessions',{})[0])
            def read(key):
                return rpc('tools/call',dict(name='list_sessions',arguments={},_schedulerGrant=key))['isError']
            self.assertFalse(read('active'))
            self.assertTrue(read('previous'))
            self.policy.write_text('{"revoked":true}')
            self.assertTrue(read('active'))

    def test_each_ceiling_accepts_its_own_mode_and_rejects_the_next(self):
        self.registry.write_text(json.dumps(self.projects))
        levels = ['supervised','auto-accept-edits','auto','full-access']
        with self.workspace_mcp(self.state, '', extra=self.extra) as (rpc,call):
            tools = {t['name']:t['inputSchema'] for t in rpc('tools/list',{})['tools']}
            for name in ['delegate','follow_up']:
                self.assertIn('runtimeMode',tools[name]['required'])
                self.assertEqual(tools[name]['properties']['runtimeMode']['enum'],levels)
            for index,level in enumerate(levels):
                self.policy.write_text(json.dumps(dict(runtimeModeCeiling=level)))
                args = dict(workspace=self.projects[0]['path'],prompt='hello',runtimeMode=level)
                error,ids = call('delegate',args)
                self.assertFalse(error,ids)
                if index + 1 < len(levels):
                    error,reply = call('delegate',dict(args,runtimeMode=levels[index+1]))
                    self.assertTrue(error)
                    self.assertEqual(reply['status'],'runtime_mode_exceeds_ceiling')
            self.policy.write_text('{"runtimeModeCeiling":"read-only"}')
            self.assertEqual(len(call('list_sessions',{})[1]), 4)
            self.assertFalse(call('inspect_session',ids)[0])

if __name__ == '__main__':
    unittest.main()
