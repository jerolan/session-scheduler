"""Controlled local ACP peer for the Scheduler HTTP MCP regression suite."""
import json
import sys
import time
from pathlib import Path


version, log_path, literal = sys.argv[1:]
assert literal == 'literal argument $HOME * ; still one argument'
version = int(version)
log_path = Path(log_path)
workspace = log_path.parent
session = 'fixture-native-session'
model = 'small'
previous = None


def record(message):
    with log_path.open('a') as log:
        print(json.dumps(message), file=log)


def send(**message):
    print(json.dumps(dict(jsonrpc='2.0', **message)), flush=True)


def wait_for_release():
    deadline = time.monotonic() + 8
    while not (workspace / 'release').exists():
        assert time.monotonic() < deadline, 'test did not release the turn'
        time.sleep(.01)


def choices(id, category, current, *values):
    return {('configId' if version == 2 else 'id'): id, 'name': id,
            'type': 'select', 'category': category, 'currentValue': current,
            'options': [dict(value=v, name=v) for v in values]}


def config():
    return [
        choices('model', 'mode', 'restricted', 'restricted', 'large'),
        choices('reasoning-choice', 'thought_level', 'medium', 'medium', 'high'),
        choices('model-choice', 'model', model, 'small', 'large'),
    ]


def update(**fields):
    send(method='session/update', params=dict(sessionId=session, update=fields))


for line in sys.stdin:
    request = json.loads(line)
    record(request)
    method, params, id = request['method'], request['params'], request.get('id')
    if method == 'initialize':
        # T3 offers v2; a v1 peer can select v1 in the response.
        result = dict(protocolVersion=version, authMethods=[])
        if version == 2:
            result.update(info=dict(name='fixture', version='1.2.3'), capabilities={'session': {}})
        else:
            result['agentCapabilities'] = {'loadSession': True}
    elif method == 'session/new':
        assert params['cwd'] == str(workspace)
        assert params['mcpServers'] == []
        result = dict(sessionId=session, configOptions=config())
    elif method == 'session/set_config_option':
        assert params['sessionId'] == session
        assert params['configId'] == 'model-choice'
        assert params['value'] in ('small', 'large')
        model = params['value']
        result = dict(configOptions=config())
    elif method == 'session/prompt':
        assert params['sessionId'] == session
        prompt = params['prompt'][0]['text']
        if version == 2:
            send(id=id, result={})
            update(sessionUpdate='state_update', state='running')
        if prompt == 'disconnect after dispatch':
            break
        if prompt == 'wait cancel':
            cancel = json.loads(sys.stdin.readline())
            record(cancel)
            assert cancel == dict(jsonrpc='2.0', method='session/cancel', params=dict(sessionId=session))
            if version == 2: update(sessionUpdate='state_update', state='idle',stopReason='cancelled')
            else: send(id=id,result=dict(stopReason='cancelled'))
            continue
        if prompt == 'hold turn':
            wait_for_release()
        if prompt.startswith('edit '):
            send(id=80, method='session/request_permission', params=dict(
                sessionId=session, toolCall=dict(toolCallId='edit', title='Edit', kind='edit',
                                                locations=[dict(path=str(workspace / prompt[5:]))]),
                options=[dict(optionId='persistent', name='Allow always', kind='allow_always')] if prompt == 'edit always' else [
                         dict(optionId='reject', name='Reject', kind='reject_once'),
                         dict(optionId='persistent', name='Allow always', kind='allow_always'),
                         dict(optionId='allow', name='Allow', kind='allow_once')]))
            if prompt.endswith('wait'):
                wait_for_release()
            else:
                record(json.loads(sys.stdin.readline()))
        if prompt == 'request permission':
            send(id=79, method='session/request_permission', params=dict(
                sessionId=session, toolCall=dict(toolCallId='fixture-permission'),
                options=[dict(optionId='allow', name='Allow', kind='allow_once')]))
            answer = json.loads(sys.stdin.readline())
            record(answer)
            assert answer['id'] == 79
            assert answer['result']['outcome'] == {'outcome': 'cancelled'}
            wait_for_release()
        result_text = f'{model}: {previous or "no previous prompt"}'
        previous = prompt
        fields = {'messageId': f'message-{id}'} if version == 2 else {}
        update(sessionUpdate='agent_message_chunk', content=dict(type='text', text=result_text), **fields)
        if version == 2:
            update(sessionUpdate='state_update', state='idle', stopReason='end_turn')
            continue
        result = dict(stopReason='end_turn')
    else:
        raise AssertionError(f'unexpected method: {method}')
    send(id=id, result=result)
