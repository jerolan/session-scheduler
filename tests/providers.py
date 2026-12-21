"""Controlled MCP provider regressions; not live provider or Dot acceptance."""
import json
import sys
import tempfile
import time
import unittest
from contextlib import contextmanager
from pathlib import Path

import http_events


FIXTURE = str(Path(__file__).with_name('local_acp_fixture.py').resolve())
NATIVE_ID = 'fixture-native-session'
PROVIDERS = {'codex', 'opencode', 'claude', 'acp'}
CAPABILITIES = {'start', 'continue', 'answer', 'attach', 'cancel', 'archive',
                'reconnect', 'change_model'}
PROHIBITED_POLICY = {'sandbox': 'full-access', 'tools': ['unrestricted'],
                     'approval_policy': 'never'}


class Providers(unittest.TestCase):
    workspace_mcp = http_events.HttpEvents.workspace_mcp

    @contextmanager
    def harness(self, version=2, scoped=False):
        with tempfile.TemporaryDirectory() as root:
            state = Path(root, 'state')
            state.mkdir(mode=0o700)
            workspace = Path(root, 'workspace with spaces')
            workspace.mkdir()
            log = workspace / 'wire.jsonl'
            env = {
                'SESSION_SCHEDULER_LOCAL_ACP': json.dumps(dict(executable=sys.executable,
                    args=[FIXTURE, str(version), str(log), 'literal argument $HOME * ; still one argument'])),
                'SESSION_SCHEDULER_CODEX_COMMAND': str(Path(__file__).with_name('codex_fixture.py').resolve()),
                'SESSION_SCHEDULER_CLAUDE_COMMAND': sys.executable,
                'SESSION_SCHEDULER_V2_URL': 'http://127.0.0.1:1/',
                'SESSION_SCHEDULER_V2_PASSWORD': 'catalog-password-sentinel',
            }
            policy = Path(root, 'environment.json')
            if scoped:
                env['SESSION_SCHEDULER_ENVIRONMENT_FILE'] = str(policy)
                policy.write_text(json.dumps(dict(runtimeModeCeiling='supervised')))
            yield state, workspace, log, env, policy

    def success(self, call, tool, args):
        error, value = call(tool, args)
        self.assertFalse(error, (tool, value))
        return value

    def denied(self, call, tool, args):
        error, value = call(tool, args)
        self.assertTrue(error, (tool, value))
        return value

    def catalog(self, call):
        rows = self.success(call, 'list_providers', {})
        self.assertIsInstance(rows, list)
        self.assertEqual(len(rows), len({row['agent'] for row in rows}))
        for row in rows:
            self.assertIs(type(row['configured']), bool, row)
            self.assertIsInstance(row['options'], dict)
            self.assert_capabilities(row['capabilities'])
        return {row['agent']: row for row in rows}

    def test_steer_support(self):
        with self.harness() as (state, workspace, _, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                catalog = self.catalog(call)
                for agent in sorted(PROVIDERS):
                    with self.subTest(agent=agent):
                        self.assertIs(catalog[agent]['capabilities']['steer'], agent in ('codex','opencode'))

    def assert_capabilities(self, capabilities):
        self.assertTrue(CAPABILITIES <= capabilities.keys(), capabilities)
        for key in CAPABILITIES:
            self.assertIs(type(capabilities[key]), bool, (key, capabilities))

    def delegate_args(self, workspace, prompt='first', **extra):
        return dict(agent='acp', workspace=str(workspace), prompt=prompt, **extra)

    def session_ref(self, ids):
        return {'session_id': ids['session_id']}

    def await_value(self, read, ready):
        deadline = time.monotonic() + 5
        while True:
            value = read()
            if ready(value):
                return value
            self.assertLess(time.monotonic(), deadline, f'last observed value: {value!r}')
            time.sleep(.02)

    def completed(self, call, ids):
        row = self.await_value(
            lambda: self.success(call, 'inspect_session', self.session_ref(ids)),
            lambda row: row['turn_id'] == ids['turn_id'] and row['status'] == 'completed')
        return row

    def wire(self, log, method=None):
        entries = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        return [entry for entry in entries if entry.get('method') == method] if method else entries

    def test_catalog_reports_native_capabilities_without_registering_legacy_acp(self):
        with self.harness(scoped=True) as (state, workspace, log, env, _):
            del env['SESSION_SCHEDULER_LOCAL_ACP']
            with self.workspace_mcp(state, workspace, extra=env) as (rpc, call):
                rpc('tools/call', {'name': 'list_providers', 'arguments': {}}, authenticated=False)
                rows = self.catalog(call)
                self.assertEqual(set(rows), PROVIDERS - {'acp'})
                self.assertTrue(all(rows[a]['configured'] for a in PROVIDERS - {'acp','claude'}))
                self.assertEqual(rows['claude']['verification'], 'unverified')
                self.assertNotIn('catalog-password-sentinel', json.dumps(rows))
                self.denied(call, 'delegate', self.delegate_args(workspace))
                self.assertEqual(self.success(call, 'list_sessions', {}), [])
                self.assertEqual(self.wire(log), [])

    def test_restart_local_acp(self):
        for version in [1,2]:
            with self.subTest(version=version), self.harness(version) as (state, workspace, log, env, _):
                with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                    first = self.success(call,'delegate',self.delegate_args(workspace, 'wait cancel'))
                    self.await_value(lambda: self.wire(log, 'session/prompt'), bool)
                    second = self.success(call,'follow_up',dict(self.session_ref(first),mode='restart',prompt='B'))
                    self.assertEqual(second['delivery'], 'restarted')
                    self.completed(call, second)
                    self.assertEqual(len(self.wire(log, 'session/cancel')), 1)

    def test_claude_requires_packaged_sdk(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                row = self.catalog(call)['claude']
                self.assertFalse(row['configured'])
                self.assertEqual(row['adapter'], 'agent-sdk')
                error = self.denied(call, 'delegate', dict(agent='claude', workspace=str(workspace), prompt='edit'))
                self.assertEqual(error['status'], 'claude_unavailable')
                self.assertIn('Agent SDK', error['message'])
                self.assertEqual(self.success(call,'list_sessions',{}), [])

    def test_acp_approval_uses_offered_option(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = None
                for choice, option in [('once','allow'), ('always','persistent'), ('reject','reject')]:
                    args = self.session_ref(ids) if ids else dict(agent='acp', workspace=str(workspace))
                    ids = self.success(call, 'follow_up' if ids else 'delegate', dict(args, prompt='edit file'))
                    request, = self.await_value(lambda: self.success(call,'list_approvals',self.session_ref(ids))['approvals'], bool)
                    self.assertEqual(request['action']['title'], 'Edit')
                    reply = dict(ids, request_id=request['request_id'], decision=choice)
                    self.denied(call, 'respond_approval', dict(reply, turn_id='wrong'))
                    self.assertFalse(self.success(call,'respond_approval',reply)['reasonDelivered'])
                    self.completed(call, ids)
                    self.assertEqual([m['result']['outcome'] for m in self.wire(log) if m.get('id') == 80][-1],
                                     dict(outcome='selected',optionId=option))

    def test_persistent_only_edit_requires_approval(self):
        with self.harness() as (state, workspace, log, env, _):
            env['SESSION_SCHEDULER_RUNTIME_MODE_CEILING'] = 'auto-accept-edits'
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = self.success(call, 'delegate', self.delegate_args(workspace, 'edit always', runtimeMode='auto-accept-edits'))
                request, = self.await_value(lambda: self.success(call,'list_approvals',self.session_ref(ids))['approvals'], bool)
                self.assertCountEqual(request['decisions'], ['always','reject'])
                self.success(call,'respond_approval',dict(ids,request_id=request['request_id'],decision='always'))
                self.completed(call, ids)
                self.assertEqual([m['result']['outcome'] for m in self.wire(log) if m.get('id') == 80],
                                 [dict(outcome='selected',optionId='persistent')])

    def test_acp_runtime_modes(self):
        with self.harness() as (state, workspace, log, env, _):
            env['SESSION_SCHEDULER_RUNTIME_MODE_CEILING'] = 'full-access'
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = None
                for requested, applied, path in [
                    ('full-access','full-access','always'), ('full-access','full-access','../file'), ('supervised','supervised','wait'),
                    ('auto-accept-edits','auto-accept-edits','file'),
                    ('auto-accept-edits','auto-accept-edits','../wait'), ('auto','supervised','wait')]:
                    args = self.session_ref(ids) if ids else dict(agent='acp', workspace=str(workspace))
                    before = len(self.wire(log))
                    ids = self.success(call, 'follow_up' if ids else 'delegate', dict(args, prompt='edit '+path, runtimeMode=requested))
                    self.assertEqual(ids['runtimeMode'], applied)
                    if path.endswith('wait'):
                        self.await_value(lambda: self.success(call,'inspect_session',ids), lambda row: row.get('permission_pending'))
                        (workspace / 'release').touch()
                    row = self.completed(call, ids)
                    (workspace / 'release').unlink(missing_ok=True)
                    self.assertEqual(row['runtimeMode'], applied)
                    self.assertFalse(row.get('permission_pending'))
                    answers = [m['result']['outcome'] for m in self.wire(log)[before:] if m.get('id') == 80]
                    self.assertEqual(answers, [] if path.endswith('wait') else [dict(outcome='selected',optionId='persistent' if path == 'always' else 'allow')])
                self.assertFalse(self.wire(log, 'session/set_mode'))
                self.assertFalse(self.wire(log, 'session/set_config_option'))

    def test_relative_acp_executable_does_not_register(self):
        with self.harness() as (state, workspace, log, env, _):
            config = json.loads(env['SESSION_SCHEDULER_LOCAL_ACP'])
            config['executable'] = Path(config['executable']).name
            env['SESSION_SCHEDULER_LOCAL_ACP'] = json.dumps(config)
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                self.assertFalse(self.catalog(call).get('acp', {}).get('configured', False))
                self.denied(call, 'delegate', self.delegate_args(workspace))
                self.assertEqual(self.wire(log), [])

    def test_v2_and_v1_negotiate_and_continue_on_the_same_native_session(self):
        for version in (2, 1):
            with self.subTest(protocol=version), self.harness(version) as (state, workspace, log, env, _):
                with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                    rows = self.catalog(call)
                    self.assertEqual(set(rows), PROVIDERS)
                    self.assertTrue(rows['acp']['configured'])
                    self.assertEqual(self.wire(log), [])
                    args = self.delegate_args(workspace, request_id='start-once')
                    first = self.success(call, 'delegate', args)
                    start = self.completed(call, first)
                    self.assertEqual(start['agent'], 'acp')
                    self.assertEqual(start['native_session_id'], NATIVE_ID)
                    self.assertEqual(start['protocol_version'], version)
                    self.assert_capabilities(start['capabilities'])
                    for enabled in ('start', 'continue', 'change_model'):
                        self.assertTrue(start['capabilities'][enabled])
                    for disabled in ('answer', 'attach', 'reconnect'):
                        self.assertFalse(start['capabilities'][disabled])
                    self.assertEqual(self.success(call, 'delegate', args), first)

                    follow = dict(self.session_ref(first), prompt='second', request_id='continue-once')
                    second = self.success(call, 'follow_up', follow)
                    self.assertEqual(second['session_id'], first['session_id'])
                    self.assertNotEqual(second['turn_id'], first['turn_id'])
                    continued = self.completed(call, second)
                    self.assertEqual(continued['native_session_id'], NATIVE_ID)
                    self.assertEqual(continued['result'], 'small: first')
                    self.assertEqual(continued['messages'], start['messages'] + [
                        dict(author='Dot', text='second', turn_id=second['turn_id']),
                        dict(author='Agent', text='small: first', turn_id=second['turn_id'])])
                    self.assertEqual([m['text'] for m in start['messages']],
                                     ['first', 'small: no previous prompt'])
                    self.assertEqual(self.success(call, 'follow_up', follow), second)
                    self.denied(call, 'follow_up', dict(follow, prompt='conflicting reuse'))

                    self.assertEqual([item['params']['protocolVersion']
                                      for item in self.wire(log, 'initialize')], [2])
                    self.assertEqual(len(self.wire(log, 'session/new')), 1)
                    self.assertEqual([item['params']['sessionId']
                                      for item in self.wire(log, 'session/prompt')], [NATIVE_ID] * 2)

    def test_unsupported_acp_version_never_opens_a_native_session(self):
        with self.harness(version=99) as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                error, ids = call('delegate', self.delegate_args(workspace))
                if not error:
                    row = self.await_value(
                        lambda: self.success(call, 'inspect_session', self.session_ref(ids)),
                        lambda row: row['status'] not in ('running', 'starting', 'queued'))
                    self.assertNotEqual(row['status'], 'completed')
                self.assertTrue(self.wire(log, 'initialize'))
                self.assertEqual(self.wire(log, 'session/new'), [])
                self.assertEqual(self.wire(log, 'session/prompt'), [])

    def test_live_acp_reads_defaults_updates_only_model_and_inherits_when_omitted(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                first = self.success(call, 'delegate', self.delegate_args(workspace))
                # The generic ACP adapter verifies model only; mode/effort remain unknown
                # even when the fixture advertises select options in those categories.
                defaults = {'model': 'small', 'effort': None, 'mode': None}
                self.assertEqual(self.completed(call, first)['effective_options'], defaults)
                self.assertEqual(self.wire(log, 'session/set_config_option'), [])
                ref = self.session_ref(first)
                follow = dict(ref, prompt='change model', request_id='model-change', options={'model': 'large'})
                second = self.success(call, 'follow_up', follow)
                selected = dict(defaults, model='large')
                changed = self.completed(call, second)
                self.assertEqual(changed['effective_options'], selected)
                self.assertEqual(changed['result'], 'large: first')
                self.assertEqual(self.success(call, 'follow_up', follow), second)
                self.denied(call, 'follow_up', dict(follow, options={'model': 'small'}))
                third = self.success(call, 'follow_up', dict(ref, prompt='inherit'))
                self.assertEqual(self.completed(call, third)['effective_options'], selected)
                self.assertEqual([m['params'] for m in self.wire(log, 'session/set_config_option')], [
                    dict(sessionId=NATIVE_ID, configId='model-choice', type='id', value='large')])

    def test_reject_oversized_prompt_before_changing_the_live_model(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                first = self.success(call, 'delegate', self.delegate_args(workspace))
                before = self.completed(call, first)
                self.assertEqual(self.catalog(call)['acp']['version'], '1.2.3')
                ref = self.session_ref(first)
                self.denied(call, 'follow_up', dict(ref, prompt='x'*65537, options={'model':'large'}))
                self.assertEqual(self.wire(log, 'session/set_config_option'), [])
                self.assertEqual(self.success(call, 'inspect_session', ref), before)

    def test_acp_delegate_explicit_model_applies_before_first_prompt(self):
        with self.harness(1) as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = self.success(call, 'delegate', self.delegate_args(workspace, options={'model': 'large'}))
                self.assertEqual(self.completed(call, ids)['result'], 'large: no previous prompt')
                methods = [m['method'] for m in self.wire(log) if 'method' in m]
                self.assertLess(methods.index('session/set_config_option'), methods.index('session/prompt'))

    def test_acp_rejects_invalid_options_without_sending_the_prompt(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                for options in ({'model': 123}, {'effort': 'high'}, {'mode': 'large'}):
                    with self.subTest(options=options):
                        self.denied(call, 'delegate', self.delegate_args(workspace, options=options))
                self.assertEqual(self.wire(log, 'session/prompt'), [])
                first = self.success(call, 'delegate', self.delegate_args(workspace))
                initial = self.completed(call, first)
                ref = self.session_ref(first)
                for options in ({'model': 'unlisted'}, {'model': ''}, {'model': None},
                                {'effort': 'high'}, {'mode': 'large'}):
                    with self.subTest(options=options):
                        self.denied(call, 'follow_up', dict(ref, prompt='must not run', options=options))
                self.assertEqual(self.success(call, 'inspect_session', ref)['effective_options'],
                                 initial['effective_options'])
                self.assertEqual(len(self.wire(log, 'session/prompt')), 1)
                self.assertEqual(self.wire(log, 'session/set_config_option'), [])

    def test_policy_injection_and_native_option_writes_are_rejected_before_dispatch(self):
        with self.harness(scoped=True) as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                catalog = self.catalog(call)
                self.assertEqual({a for a in PROVIDERS if catalog[a]['configured']}, PROVIDERS - {'claude'})
                for agent in sorted(PROVIDERS):
                    args = dict(agent=agent, workspace=str(workspace), prompt='must not run')
                    for key, value in PROHIBITED_POLICY.items():
                        with self.subTest(agent=agent, policy=key):
                            self.assertEqual(self.denied(call, 'delegate', dict(args, options={key: value}))['status'], 'unsupported_option')
                            self.assertEqual(self.denied(call, 'delegate', dict(args, **{key: value}))['status'], 'unsupported_option')
                    if agent != 'acp':
                        for key, value in {'model': 'large', 'effort': 'high', 'mode': 'other',
                                           'context': 'extra'}.items():
                            with self.subTest(agent=agent, option=key):
                                self.assertEqual(self.denied(call, 'delegate', dict(args, options={key: value}))['status'], 'unsupported_option')
                self.assertEqual(self.success(call, 'list_sessions', {}), [])
                self.assertEqual(self.wire(log), [])

    def test_codex_preserves_native_defaults_and_rejects_follow_up_option_writes(self):
        with self.harness(scoped=True) as (state, workspace, log, env, _):
            (workspace / 'codex-scenario').write_text('own-thread')
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                first = self.success(call, 'delegate', dict(agent='codex', workspace=str(workspace),
                                                            prompt='hello'))
                ref = self.session_ref(first)
                initial = self.completed(call, first)
                self.assertEqual(initial['effective_options'], dict(model='fixture', effort='medium', mode=None))
                trace = workspace / 'methods'
                before = trace.read_text()
                self.assertIn('turn/start', before.splitlines())
                for key, value in dict(model='large', effort='high', mode='other',
                                       additional_context='extra', **PROHIBITED_POLICY).items():
                    with self.subTest(option=key):
                        failure = self.denied(call, 'follow_up',
                                              dict(ref, prompt='must not run', options={key: value}))
                        self.assertEqual(failure, {'status': 'unsupported_option'})
                self.assertEqual(trace.read_text(), before)
                self.assertEqual(self.success(call, 'inspect_session', ref), initial)
                self.assertEqual(self.wire(log), [])

    def test_restart_pauses_live_only_acp_queue(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = self.success(call, 'delegate', self.delegate_args(workspace, 'hold turn'))
                self.await_value(lambda: self.wire(log, 'session/prompt'), bool)
                ref = self.session_ref(ids)
                receipt = self.success(call, 'follow_up', dict(ref, prompt='second'))
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                row = self.success(call, 'inspect_session', ref)
                self.assertEqual(row.get('queue_pause'), 'recovery_required')
                self.assertEqual(self.denied(call, 'queue', dict(ref, action='resume'))['status'], 'session_unavailable')
                self.assertEqual(self.success(call, 'inspect_session', ref)['queue_pause'], 'recovery_required')
                self.assertEqual(self.success(call, 'queue', dict(ref, action='list'))['messages'][0]['message_id'], receipt['message_id'])
                self.assertEqual(len(self.wire(log, 'session/prompt')), 1)

    def test_busy_acp_session_queues_second_turn_without_resending_first(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = self.success(call, 'delegate', self.delegate_args(workspace, 'hold turn'))
                self.await_value(lambda: self.wire(log, 'session/prompt'), bool)
                try:
                    next_turn = self.success(call, 'follow_up', dict(self.session_ref(ids), prompt='second'))
                    self.assertEqual(next_turn['delivery'], 'queued')
                    self.assertEqual(len(self.wire(log, 'session/prompt')), 1)
                finally:
                    (workspace / 'release').touch()
                row = self.await_value(lambda: self.success(call, 'inspect_session', self.session_ref(ids)),
                                       lambda r: r['turn_id'] == next_turn['message_id'] and r['status'] == 'completed')
                self.assertEqual([m['text'] for m in row['messages'] if m['author'] == 'Dot'], ['hold turn', 'second'])
                self.assertEqual(len(self.wire(log, 'session/prompt')), 2)

    def test_duplicate_native_identity_does_not_dispatch_a_second_prompt(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                first = self.success(call, 'delegate', self.delegate_args(workspace))
                self.completed(call, first)
                self.denied(call, 'delegate', self.delegate_args(workspace, 'duplicate native identity'))
                self.assertEqual(len(self.success(call, 'list_sessions', {})), 1)
                self.assertEqual(len(self.wire(log, 'session/new')), 2)
                self.assertEqual(len(self.wire(log, 'session/prompt')), 1)

    def test_lost_acp_peer_never_reattaches_or_replays_an_ambiguous_turn(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                args = self.delegate_args(workspace, 'disconnect after dispatch', request_id='ambiguous')
                ids = self.success(call, 'delegate', args)
                ref = self.session_ref(ids)
                row = self.await_value(lambda: self.success(call, 'inspect_session', ref),
                                       lambda row: row['status'] == 'unknown')
                self.assertEqual(row['queue_pause'], 'recovery_required')
                self.assertFalse(row['capabilities']['continue'])
                receipt = self.success(call, 'follow_up', dict(ref, prompt='must not run'))
                self.assertEqual(receipt['delivery'], 'queued')
                queued = self.success(call, 'queue', dict(ref, action='list'))
                self.assertEqual([m['message_id'] for m in queued['messages']], [receipt['message_id']])
                self.assertEqual(call("queue", dict(ref, action="resume")), (True, dict(status="session_unavailable")))
                self.assertEqual(self.success(call, "inspect_session", ref)["queue_pause"], "recovery_required")
                self.denied(call, 'reconnect_session', ref)
                retry_error, retry = call('delegate', args)
                if not retry_error:
                    self.assertEqual(retry, ids)
                self.assertEqual(len(self.wire(log, 'initialize')), 1)
                self.assertEqual(len(self.wire(log, 'session/prompt')), 1)

    def test_acp_cannot_import_or_continue_after_process_restart(self):
        with self.harness() as (state, workspace, log, env, _):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ids = self.success(call, 'delegate', self.delegate_args(workspace))
                self.completed(call, ids)
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                ref = self.session_ref(ids)
                self.denied(call, 'reconnect_session', ref)
                self.denied(call, 'import_session', dict(agent='acp', workspace=str(workspace),
                                                         native_session_id=NATIVE_ID))
                self.denied(call, 'follow_up', dict(ref, prompt='must not run'))
                self.assertEqual(len(self.wire(log, 'initialize')), 1)
                self.assertEqual(len(self.wire(log, 'session/prompt')), 1)

    def test_permission_rejection_without_reject_option_and_revocation_blocks_access(self):
        with self.harness(scoped=True) as (state, workspace, log, env, policy):
            with self.workspace_mcp(state, workspace, extra=env) as (_, call):
                first = self.success(call, 'delegate', self.delegate_args(workspace))
                self.completed(call, first)
                ref = self.session_ref(first)
                ids = self.success(call, 'follow_up', dict(ref, prompt='request permission'))
                request, = self.await_value(lambda: self.success(call,'list_approvals',ref)['approvals'], bool)
                reply = dict(ids, request_id=request['request_id'], decision='reject')
                self.assertEqual(self.denied(call,'respond_approval',dict(reply, decision='always')), {'status':'unsupported_decision'})
                self.success(call, 'respond_approval', reply)
                self.await_value(lambda: [m for m in self.wire(log) if m.get('id') == 79
                                         and 'result' in m], bool)
                try:
                    for turn_id in (ids['turn_id'], first['turn_id']):
                        with self.subTest(turn_id=turn_id):
                            failure = self.denied(call, 'answer_question', dict(
                                ref, turn_id=turn_id, request_id='79', answer={'optionId': 'allow'}))
                            self.assertEqual(failure, {'status': 'operation_unavailable'})
                finally:
                    (workspace / 'release').touch()
                self.completed(call, ids)
                replies = [m['result']['outcome'] for m in self.wire(log)
                           if m.get('id') == 79 and 'result' in m]
                self.assertEqual(replies, [{'outcome': 'cancelled'}])

                policy.write_text(json.dumps({'revoked': True}))
                for tool, args in (
                    ('inspect_session', ref),
                    ('respond_approval', reply),
                    ('list_approvals', ref),
                    ('follow_up', dict(ref, prompt='must not run', options={'model': 'large'})),
                    ('answer_question', dict(ref, turn_id=ids['turn_id'], request_id='79', answer={})),
                ):
                    with self.subTest(tool=tool):
                        self.assertEqual(self.denied(call, tool, args), {'status': 'access_denied'})
                self.assertEqual(len(self.wire(log, 'session/prompt')), 2)
                self.assertEqual(self.wire(log, 'session/set_config_option'), [])


if __name__ == '__main__':
    unittest.main()
