#!/usr/bin/env python3
import json, sys, time, os, uuid
from pathlib import Path
session_id = str(uuid.uuid4())
interrupted = Path('interrupted.json')

def update(text, role='agent', target=None):
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':target or session_id,'update':{'sessionUpdate':f'{role}_message_chunk','content':{'type':'text','text':text}}}}), flush=True)

def tool_update(tool_id, status):
    print(json.dumps({'jsonrpc': '2.0', 'method': 'session/update', 'params': {
        'sessionId': session_id, 'update': {'sessionUpdate': 'tool_call',
            'toolCallId': tool_id, 'status': status, 'rawOutput': 'secret'}}}), flush=True)

memory = None
remembered_prompt = None
remembered_reply = None
for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get('method')
    if method == 'initialize': result = {'protocolVersion':1,'agentCapabilities':{'loadSession':True,'sessionCapabilities':{'list':{}}},'authMethods':[]}
    elif method == 'session/list':
        saved_path = Path('reconciliation-session')
        entries = []
        if saved_path.exists():
            saved = json.loads(saved_path.read_text())
            entries.append({'sessionId': saved['session'], 'cwd': str(Path.cwd())})
        result = {'sessions': entries}
    elif method == 'session/new':
        memory = None
        result = {'sessionId':session_id}
    elif method == 'session/load':
        if Path('reconciliation-state').exists():
            saved = json.loads((Path('reconciliation-session') if Path(
                'reconciliation-session').exists() else interrupted).read_text())
            assert msg['params']['sessionId'] == saved['session']
            session_id = saved['session']
            scenario = Path('reconciliation-state').read_text()
            result = {}
            if scenario != 'missing':
                result['_meta'] = {
                    'session-scheduler/sessionState': {
                        'sessionId': 'foreign' if scenario == 'wrong-native' else session_id,
                        'cwd': '/other' if scenario == 'wrong-workspace' else msg['params']['cwd'],
                        'status': 'busy' if scenario == 'busy' else 'idle',
                    },
                    'session-scheduler/turnOutcome': {
                        'sessionId': session_id,
                        'promptRequestId': 'obsolete' if scenario == 'wrong-turn' else saved['request'],
                        'stopReason': 'cancelled' if scenario == 'conflicting-outcome' else 'end_turn',
                    },
                }
            latest_turn = Path('contradictory-latest-turn')
            if latest_turn.exists():
                contradictory = latest_turn.read_text()
                if msg['params'].get('_meta', {}).get(
                        'session-scheduler/promptRequestId') == contradictory:
                    result['_meta']['session-scheduler/turnOutcome'].update(
                        promptRequestId=contradictory, stopReason='end_turn')
            update('private history sent during load')
            print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
            continue
        if not interrupted.exists():
            sys.exit(1)
        previous = json.loads(interrupted.read_text())
        if msg['params']['sessionId'] != previous['session'] or msg['params']['mcpServers']:
            sys.exit(1)
        session_id = previous['session']
        memory = 'pong'
        previous['loads'] += 1
        interrupted.write_text(json.dumps(previous))
        if previous['mode'] == 'recover_no_evidence' and previous['loads'] > 1:
            sys.exit(1)
        if previous.get('remembered_prompt') and previous['mode'] != 'recover_unmarked':
            update(previous['remembered_prompt'], role='user')
            update(previous.get('remembered_reply', 'remembered'))
        if previous['mode'] == 'recover_auto':
            update('recover_', role='user')
            update('auto', role='user')
            tool_update('observed-tool', 'completed')
            update('po')
            update('ng completo')
            update('foreign history', target='foreign')
            tool_update('replayed-tool', 'completed')
        elif previous['mode'] == 'recover_unmarked':
            update('pong completo')
        elif previous['mode'] == 'recover_repeated_tool':
            update(previous['mode'], role='user')
            update('pong listo')
            tool_update('A', 'completed')
        elif previous['mode'] == 'recover_history_multiplicity':
            update(previous['mode'], role='user')
            update('pong otra otra')
            if Path('outcome-ready').exists():
                update(' final')
                tool_update('B', 'in_progress')
                tool_update('A', 'completed')
                tool_update('A', 'completed')
                tool_update('B', 'failed')
        elif previous['mode'] == 'recover_conflicting_tools':
            update(previous['mode'], role='user')
            update('pong')
            tool_update('A', 'completed')
            tool_update('A', 'failed')
            tool_update('B', 'completed')
            tool_update('B', 'in_progress')
            tool_update('C', 'completed')
        elif previous['mode'] == 'recover_interleaved_tools':
            update(previous['mode'], role='user')
            update('pong completo')
            tool_update('A', 'completed')
            tool_update('B', 'completed')
        elif previous['mode'] in ('recover_interleaved_text', 'recover_partial'):
            update(previous['mode'], role='user')
            if previous['mode'] == 'recover_partial':
                update('pong')
            else:
                update('pong com')
                tool_update('A', 'completed')
                update('pleto')
            tool_update('B', 'completed')
        elif previous['mode'] in ('recover_tool_tail', 'recover_late'):
            update(previous['mode'], role='user')
            ready = previous['mode'] == 'recover_tool_tail' or Path('outcome-ready').exists()
            update('pong completo' if ready else 'pong')
            tool_update('tail-tool', 'completed' if ready else 'in_progress')
            for prompt, answer in previous.get('follow_ups', []):
                update(prompt, role='user')
                update(answer)
        else:
            update('pong')
        result = {}
        if previous['mode'] == 'recover_auto':
            session = 'wrong-session' if previous['loads'] == 1 else session_id
            request = 'wrong-turn' if previous['loads'] == 2 else previous['request']
            result['_meta'] = {'session-scheduler/turnOutcome': {
                'sessionId': session, 'promptRequestId': request, 'stopReason': 'end_turn'}}
        if previous['mode'] in ('recover_manual', 'recover_repeated_tool',
                                'recover_history_multiplicity') and Path('outcome-ready').exists():
            result['_meta'] = {'session-scheduler/turnOutcome': {
                'sessionId': session_id, 'promptRequestId': previous['request'], 'stopReason': 'end_turn'}}
        if previous['mode'] in ('recover_tool_tail', 'recover_interleaved_tools',
                                'recover_interleaved_text', 'recover_unmarked', 'recover_conflicting_tools') or (
                previous['mode'] == 'recover_late' and Path('outcome-ready').exists()):
            mismatch = Path('outcome-ready').read_text() if previous['mode'] == 'recover_late' else ''
            result['_meta'] = {'session-scheduler/turnOutcome': {
                'sessionId': 'wrong-session' if mismatch == 'session' else session_id,
                'promptRequestId': 'wrong-turn' if mismatch == 'turn' else previous['request'],
                'stopReason': 'end_turn'}}
        if previous['mode'] == 'recover_stalled' and previous['loads'] == 1:
            time.sleep(30)
    elif method == 'session/prompt':
        if msg['params']['sessionId'] != session_id: sys.exit(1)
        prompt = msg['params']['prompt'][0]['text']
        if prompt == 'check_scheduler_environment' and any(key.startswith('SESSION_SCHEDULER_') or key in ('CONTROL_PLANE_API_KEY','OPENAI_ADMIN_KEY') for key in os.environ):
            print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'error':{'code':-32603,'message':'unexpected scheduler environment'}}), flush=True)
            continue
        if prompt == 'complete_and_exit':
            Path('fixture.pid').write_text(str(os.getpid()))
        if prompt == 'hold_turn' or Path('reconciliation-session').exists():
            with Path('reconciliation-prompts').open('a') as log:
                print(prompt, file=log)
        if prompt == 'hold_turn':
            Path('reconciliation-session').write_text(json.dumps({
                'session': session_id, 'request': msg['id'],
            }))
            Path('prompt-ready').touch()
            deadline = time.monotonic() + 10
            while not Path('release-turn').exists():
                if time.monotonic() >= deadline: sys.exit(1)
                time.sleep(.01)
        if prompt in ('wait_cancel', 'race_cancel'):
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session_id,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'before'}}}}), flush=True)
            Path('prompt-ready').write_text('ready')
            cancel = json.loads(sys.stdin.readline())
            if cancel != {'jsonrpc':'2.0','method':'session/cancel','params':{'sessionId':session_id}}: sys.exit(1)
            Path('cancel-ready').write_text('ready')
            deadline = time.monotonic() + 10
            while not Path('release-cancel').exists():
                if time.monotonic() >= deadline: sys.exit(1)
                time.sleep(.01)
            Path('release-cancel').unlink()
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session_id,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'after'}}}}), flush=True)
            result = {'stopReason': 'cancelled' if prompt == 'wait_cancel' else 'end_turn'}
            print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
            continue
        if prompt == 'error' or (prompt == 'hold_turn' and Path('fail-turn').exists()):
            print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'error':{'code':-32603,'message':'fixture failure'}}), flush=True)
            continue
        if prompt.startswith('recover_'):
            if interrupted.exists():
                with Path('invocations').open('a') as counter:
                    counter.write('x')
                sys.exit(1)
            Path('invocations').write_text('x')
            interrupted.write_text(json.dumps({
                'session': session_id, 'request': msg['id'], 'mode': prompt, 'loads': 0,
                'remembered_prompt': remembered_prompt, 'remembered_reply': remembered_reply}))
            if prompt == 'recover_auto':
                tool_update('observed-tool', 'in_progress')
            update('pong')
            if prompt == 'recover_repeated_tool':
                tool_update('A', 'in_progress')
                update(' listo')
                tool_update('A', 'in_progress')
            if prompt == 'recover_history_multiplicity':
                tool_update('A', 'completed')
                update(' otra')
                tool_update('B', 'in_progress')
                tool_update('B', 'in_progress')
                update(' otra')
                tool_update('A', 'in_progress')
            if prompt == 'recover_conflicting_tools':
                tool_update('A', 'in_progress')
                tool_update('B', 'in_progress')
            if prompt == 'recover_interleaved_tools':
                tool_update('A', 'in_progress')
                tool_update('B', 'in_progress')
                tool_update('A', 'completed')
            if prompt in ('recover_interleaved_text', 'recover_partial'):
                tool_update('A', 'in_progress')
                update(' com')
                tool_update('B', 'in_progress')
                tool_update('A', 'completed')
                update('pleto')
            if prompt in ('recover_tool_tail', 'recover_late'):
                tool_update('tail-tool', 'in_progress')
            sys.exit(0)
        if prompt == 'disconnect':
            counter = Path('invocations')
            counter.write_text(counter.read_text() + 'x' if counter.exists() else 'x')
            sys.exit(0)
        if prompt in ('permission', 'permit'):
            print(json.dumps({'jsonrpc':'2.0','id':99,'method':'session/request_permission','params':{'sessionId':session_id,'toolCall':{'toolCallId':'x','title':'test'},'options':[{'optionId':'allow','name':'Allow','kind':'allow_once'}]}}), flush=True)
            answer = json.loads(sys.stdin.readline())
            expected = dict(outcome='selected',optionId='allow') if prompt == 'permit' else dict(outcome='cancelled')
            if answer['result']['outcome'] != expected: sys.exit(1)
        if prompt == 'foreign':
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'foreign','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'foreign secret'}}}}), flush=True)
            print(json.dumps({'jsonrpc':'2.0','id':99,'method':'session/request_permission','params':{'sessionId':'foreign','toolCall':{'toolCallId':'foreign-secret'},'options':[]}}), flush=True)
            answer = json.loads(sys.stdin.readline())
            if answer.get('result',{}).get('outcome',{}).get('outcome') != 'cancelled': sys.exit(1)
        if prompt == 'history':
            for update in [
                {'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'first'}},
                {'sessionUpdate':'tool_call','toolCallId':'tool-1','status':'in_progress','rawInput':{'secret':'hidden'}},
                {'sessionUpdate':'tool_call_update','toolCallId':'tool-1','status':'completed','rawOutput':'hidden'},
                {'sessionUpdate':'agent_thought_chunk','content':{'type':'text','text':'hidden reasoning'}},
            ]:
                print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session_id,'update':update}}), flush=True)
        text = 'fixture result'
        if prompt.startswith('remember:'):
            remembered_prompt = prompt
            memory = prompt.removeprefix('remember:')
            text = 'pong completo' if memory == 'repeat' else 'remembered'
            remembered_reply = text
        elif prompt == 'recall':
            text = memory or 'no memory'
        if prompt == 'identify_agent':
            if sys.argv[1:] == ['acp']:
                text = 'opencode fixture result'
            elif not sys.argv[1:]:
                text = 'codex fixture result'
            else:
                sys.exit(1)
        if interrupted.exists():
            previous = json.loads(interrupted.read_text())
            if previous['mode'] == 'recover_late':
                previous.setdefault('follow_ups', []).append([prompt, text])
                interrupted.write_text(json.dumps(previous))
        time.sleep(1)
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session_id,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':text}}}}), flush=True)
        result = {'stopReason': prompt if prompt in ('cancelled','refusal','max_tokens','max_turn_requests','future_reason') else 'end_turn'}
    else: continue
    print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
    if method == 'session/prompt' and prompt == 'complete_and_exit':
        break
