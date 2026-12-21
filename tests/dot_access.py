import json, os, tempfile, time, unittest
from pathlib import Path
import http_events

class DotAccess(unittest.TestCase):
    def test_legacy_acp_applies_mode_per_turn(self):
        self.policy.write_text('{"runtimeModeCeiling":"full-access"}')
        self.registry.write_text(json.dumps(self.projects))
        self.registry.chmod(0o600)
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            error,ids = call('delegate',dict(workspace=self.projects[0]['path'],prompt='permit',runtimeMode='full-access'))
            self.assertFalse(error, ids)
            self.assertEqual(ids['runtimeMode'], 'full-access')
            row = http_events.HttpEvents.workspace_session(self,call,ids,'completed')
            self.assertEqual(row['runtimeMode'], 'full-access')
            error,ids = call('follow_up',dict(ids,prompt='permission',runtimeMode='auto'))
            self.assertFalse(error, ids)
            self.assertEqual(ids['runtimeMode'], 'supervised')
            ref = dict(session_id=ids['session_id'])
            for _ in range(100):
                pending = call('list_approvals', ref)[1]['approvals']
                if pending: break
                time.sleep(.02)
            request, = pending
            response = dict(ref, turn_id=ids['turn_id'], request_id=request['request_id'], decision='reject')
            self.policy.write_text('{"runtimeModeCeiling":"read-only"}')
            self.assertEqual(call('list_approvals',ref), (False,dict(approvals=pending)))
            self.assertEqual(call('respond_approval',response), (True,dict(status='read_only')))
            self.policy.write_text('{"runtimeModeCeiling":"supervised"}')
            self.assertEqual(call('respond_approval',response), (False,dict(status='resolved',reasonDelivered=False)))
            self.assertEqual(http_events.HttpEvents.workspace_session(self,call,ids,'completed')['runtimeMode'],'supervised')

        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            self.assertEqual(call('inspect_session',ids)[1]['runtimeMode'], 'supervised')

    def test_expired_grant_blocks_core_even_before_transport_cleanup(self):
        with self.workspace_mcp(self.state, '', extra=self.extra) as (rpc,_):
            for mode in ['open','https','secure']:
                config = dict(mode=mode,generation='a'*32,idleExpiry=True)
                self.policy.write_text(json.dumps(dict(connection=config,runtimeModeCeiling='auto')))
                grant = self.state / 'oauth-grant.json'
                for deadline,denied in [(4102444800,False),(1,True)]:
                    grant.write_text(json.dumps(dict(generation=config['generation'],grant='b'*64,
                        runtimeModeCeiling='auto',expiresAt=deadline)))
                    result = rpc('tools/call',dict(name='list_workspaces',arguments={},_schedulerGrant='b'*64))
                    self.assertEqual(result['isError'],denied,mode)

    def test_remove_workspace_preserves_history_and_blocks_new_turns(self):
        self.policy.write_text('{"runtimeModeCeiling":"full-access"}')
        self.registry.write_text(json.dumps(self.projects))
        self.registry.chmod(0o600)
        with self.workspace_mcp(self.state, '', extra=self.extra) as (rpc,call):
            item = self.projects[0]
            args = dict(workspace=item['path'], prompt='hello', runtimeMode='supervised')
            error,ids = call('delegate',args)
            self.assertFalse(error,ids)
            self.assertIn('remove_workspace',[t['name'] for t in rpc('tools/list',{})['tools']])
            self.assertEqual(call('remove_workspace',dict(path=item['path'])),(False,item))
            self.assertEqual(call('list_workspaces',{}),(False,self.projects[1:]))
            self.assertTrue(Path(item['path']).is_dir())
            self.assertFalse(call('inspect_session',ids)[0])
            self.assertEqual(call('delegate',args)[1]['status'],'workspace_not_registered')
            self.assertEqual(call('follow_up',dict(ids,prompt='more',runtimeMode='auto'))[1]['status'],'workspace_not_registered')

    @unittest.skipUnless(os.name == 'posix', 'Unix file modes')
    def test_registry_is_private_and_refuses_symlinks(self):
        self.policy.write_text('{"runtimeModeCeiling":"full-access"}')
        target = self.state / 'other'
        target.write_text('[]')
        (self.state / 'workspaces.new').symlink_to(target)
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_, call):
            item = self.projects[0]
            self.assertEqual(call('register_workspace',item), (False,item))
            self.assertEqual(target.read_text(), '[]')
            self.assertEqual(self.registry.stat().st_mode & 0o777, 0o600)
            self.registry.chmod(0o644)
            self.assertEqual(call('list_workspaces',{}), (False,[]))
            self.registry.chmod(0o600)
            self.registry.replace(target)
            self.registry.symlink_to(target)
            self.assertEqual(call('list_workspaces',{}), (False,[]))
            self.assertEqual(call('remove_workspace',dict(path=item['path']))[1]['status'], 'workspace_registry_unavailable')

    def test_registration_requires_existing_absolute_folder_and_preserves_first_name(self):
        self.policy.write_text('{"runtimeModeCeiling":"full-access"}')
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            for path in ['.',str(self.state/'missing'),str(self.policy)]:
                self.assertEqual(call('register_workspace',dict(path=path)),(True,dict(status='invalid_workspace')))
            item = self.projects[0]
            self.assertEqual(call('register_workspace',dict(path=item['path'])),(False,item))
            alias = self.state/'alias'
            alias.symlink_to(item['path'],target_is_directory=True)
            self.assertEqual(call('register_workspace',dict(path=str(alias),name='Other')),(False,item))
            self.assertEqual(call('list_workspaces',{}),(False,[item]))

    def test_lower_ceilings_require_full_access_to_change_registry(self):
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            for level in ['read-only','supervised','auto-accept-edits','auto']:
                self.policy.write_text(json.dumps(dict(runtimeModeCeiling=level)))
                for tool in ['register_workspace','remove_workspace']:
                    self.assertEqual(call(tool,dict(path=self.projects[0]['path'])),
                                     (True,dict(status='full_access_required')))

    def test_full_access_registers_then_delegates(self):
        self.policy.write_text('{"runtimeModeCeiling":"full-access"}')
        with self.workspace_mcp(self.state, '', extra=self.extra) as (rpc,call):
            tools = {t['name']:t['inputSchema'] for t in rpc('tools/list',{})['tools']}
            self.assertEqual(tools['register_workspace']['required'],['path'])
            item = dict(self.projects[0],name='Custom')
            self.assertEqual(call('register_workspace',item),(False,item))
            self.assertEqual(call('list_workspaces',{}),(False,[item]))
            error,ids = call('delegate',dict(workspace=item['path'],prompt='hello',runtimeMode='supervised'))
            self.assertFalse(error,ids)
            self.assertIn('session_id',ids)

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
                    self.registry.chmod(0o600)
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
            self.registry.chmod(0o600)
            self.assertEqual(call('list_workspaces',{}), (False, self.projects))

    def test_delegate_in_both_then_remove_and_keep_history(self):
        self.registry.write_text(json.dumps(self.projects))
        self.registry.chmod(0o600)
        with self.workspace_mcp(self.state, '', extra=self.extra) as (_,call):
            for item in self.projects:
                args = dict(workspace=item['path'], prompt='hello', runtimeMode='supervised')
                error,ids = call('delegate',args)
                self.assertFalse(error,ids)
                self.assertIn('session_id',ids)
            self.registry.write_text('[]')
            self.registry.chmod(0o600)
            self.assertEqual(call('delegate',args)[1]['status'],'workspace_not_registered')
            self.assertFalse(call('inspect_session',ids)[0])
            self.assertEqual(len(call('list_sessions',{})[1]),2)
            self.assertEqual(call('follow_up',dict(ids,prompt='more',runtimeMode='auto-accept-edits'))[1]['status'],'workspace_not_registered')

    def test_required_mode_and_ceiling(self):
        self.registry.write_text(json.dumps(self.projects))
        self.registry.chmod(0o600)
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
        self.registry.chmod(0o600)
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
