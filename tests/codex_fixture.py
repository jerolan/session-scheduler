#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

scenario = Path("codex-scenario")
case = scenario.read_text() if scenario.exists() else None

assert sys.argv[1:] == ["app-server"]
def send(**msg):
    print(json.dumps(msg), flush=True)

thread = dict(ephemeral=False, id="native-thread", cwd=os.getcwd(), status=dict(type="idle"), turns=[], model="fixture", modelProvider="openai")
settings = dict(thread=thread, model="fixture", modelProvider="openai", cwd=os.getcwd(),
                approvalPolicy="on-request", reasoningEffort="medium", disabledPluginIds=[], sandbox=dict(type="readOnly",networkAccess=False))
for line in sys.stdin:
    req = json.loads(line)
    method, params = req["method"], req["params"]
    if case:
        with Path("methods").open("a") as trace:
            print(method, file=trace)
    if method == "initialized":
        continue
    if method == "initialize":
        result = {}
    elif method == "thread/start":
        if case == "remove-at-start": Path("state/workspaces.json").write_text("[]")
        assert params == {"cwd": os.getcwd()}
        result = settings
    elif method == "thread/read":
        tid = params["threadId"]
        assert params == dict(threadId=tid,includeTurns=True)
        if tid == "second-thread":
            thread["id"] = tid
        if tid == "wrong-workspace":
            thread.update(id=tid,cwd="/other")
        if tid == "active":
            thread.update(id=tid,status=dict(type="active"))
        thread.update(turns=[dict(id="finished",status="completed",startedAt=100,completedAt=110,itemsView="full",items=[
            dict(type="userMessage",content=[dict(type="text",text="before")]),
            dict(type="agentMessage",text="after")])])
        if case:
            thread["status"]["type"] = "notLoaded"
            tail = thread["turns"][-1]
            thread["turns"].insert(0, dict(id="prior",status="completed",startedAt=80,
                                           completedAt=90,itemsView="full",items=[]))
            if case == "secondary-reader":
                # The owner is running. A second app-server projects the open turn
                # as interrupted without a closing timestamp, even with full items.
                tail.update(status="interrupted",completedAt=None)
                tail["items"].pop()
            elif case == "older-incomplete":
                thread["turns"][0].update(completedAt=None)
            elif case == "duplicate":
                thread["turns"][0].update(id="finished")
            elif case == "no-items":
                del tail["items"]
            elif case == "no-view":
                del tail["itemsView"]
            elif case == "active":
                thread["status"]["type"] = "active"
            elif case == "in-progress":
                tail.update(status="inProgress")
            elif case == "partial":
                tail.update(itemsView="summary")
            elif case == "missing-close":
                del tail["completedAt"]
            elif case == "invalid-close":
                tail.update(completedAt=99)
            elif case == "empty":
                thread["turns"] = []
            elif case == "own-thread":
                tail.update(id="native-turn")
            elif case == "other-head":
                tail.update(id="elsewhere")
            elif case == "revoke-read":
                Path("grant.json").write_text('{"revoked":true}')
        result = dict(thread=thread)
    elif method == "thread/list":
        assert params["includedThreadIds"] == [thread["id"]]
        assert params["useStateDbOnly"] and params["currentAccountOnly"]
        assert params["cwd"] == thread["cwd"]
        assert params["modelProviders"] == [] and "appServer" in params["sourceKinds"]
        if case == "revoke-list":
            Path("grant.json").write_text('{"revoked":true}')
        archived = case == "archived"
        data = [] if params["archived"] != archived else [dict(thread, turns=[])]
        if case == "missing-index":
            data = []
        elif case == "unrelated-index":
            data = [dict(thread, id="different", turns=[])]
        result = dict(data=data, nextCursor=None)
    elif method == "thread/resume":
        if case == "archived":
            send(id=req["id"], error={"code":-32600, "message":"session native-thread is archived"})
            continue
        assert params == dict(threadId=thread["id"])
        thread["status"]["type"] = "idle"
        if case in ("writer-on-resume", "other-writer", "wrong-code", "writer-suffix"):
            owner = "other-thread" if case == "other-writer" else thread["id"]
            detail = f"thread {owner} already has an active writer"
            if case == "writer-suffix":
                detail += ": private error detail"
            send(id=req["id"], error={"code": -32603 if case == "wrong-code" else -32600,
                                      "message": detail})
            continue
        if case == "resume-error":
            send(id=req["id"],error={"code":-32600,"message":"private error detail"})
            continue
        if case == "cold-on-resume":
            thread["status"]["type"] = "notLoaded"
        elif case == "busy-on-resume":
            thread["status"]["type"] = "active"
        elif case == "changed-on-resume":
            thread["turns"][-1]["id"] = "competing-turn"
        elif case == "partial-on-resume":
            thread["turns"][-1].update(status="interrupted",completedAt=None)
        elif case == "revoke-resume":
            Path("grant.json").write_text('{"revoked":true}')
        if case == "own-thread" and Path("turn.json").exists():
            previous = json.loads(Path("turn.json").read_text())
            settings.update(sandbox=previous["sandboxPolicy"], approvalPolicy=previous["approvalPolicy"],
                            approvalsReviewer=previous["approvalsReviewer"], activePermissionProfile=None)
        if case == "model-change": settings["model"] = "other"
        if case == "provider-change": settings["modelProvider"] = "other"
        if case == "effort-change": settings["reasoningEffort"] = "high"
        if case == "sandbox-change": settings["sandbox"]["networkAccess"] = True
        if case == "approval-change": settings["approvalPolicy"] = "never"
        result = settings
    elif method == "turn/start":
        prompt = params["input"][0]["text"]
        if prompt == 'slow start':
            import time
            time.sleep(2.4)
        if case == "own-thread":
            with Path("prompts").open("a") as log: print(prompt, file=log)
            Path("turn.json").write_text(json.dumps(params))
        else:
            assert params == dict(threadId=thread["id"],input=[dict(type="text",text=prompt)],
                                  sandboxPolicy=dict(type="readOnly",networkAccess=False), approvalPolicy="untrusted", approvalsReviewer="user")
        result = dict(turn=dict(id="native-turn",status="inProgress"))
    else:
        raise AssertionError(method)
    send(id=req["id"],result=result)
    if method == "turn/start":
        if prompt == "fail":
            send(method="turn/completed",params=dict(threadId=thread["id"],turn=dict(id="native-turn",status="failed")))
            continue
        if prompt == "active":
            texts = []
            while True:
                control = json.loads(sys.stdin.readline())
                if control['method'] == 'turn/interrupt':
                    assert control['params'] == dict(threadId=thread['id'],turnId='native-turn')
                    send(id=control['id'],result={})
                    send(method='turn/completed',params=dict(threadId=thread['id'],turn=dict(id='native-turn',status='interrupted')))
                    sys.exit(0)
                assert control['method'] == 'turn/steer'
                text = control['params']['input'][0]['text']
                assert control['params'] == dict(threadId=thread['id'], expectedTurnId='native-turn', input=[dict(type='text',text=text)])
                texts.append(text)
                if text == "lost ack": sys.exit(0)
                send(id=control['id'],result=dict(turnId='native-turn'))
                if text in ('auto','promoted'): break
            send(method='item/completed', params=dict(threadId=thread['id'],turnId='native-turn',item=dict(type='agentMessage',text=' '.join(texts))))
            send(method='turn/completed',params=dict(threadId=thread['id'],turn=dict(id='native-turn',status='completed')))
            continue
        if prompt == "hold":
            sys.stdin.read()
            break
        if prompt == "disconnect":
            break
        if prompt == "batch":
            scope = dict(threadId=thread["id"], turnId="native-turn")
            send(method="item/started",params=dict(scope,item=dict(type="fileChange",id="edit",changes=[dict(path="example.txt")])))
            send(id="file",method="item/fileChange/requestApproval",params=dict(scope,itemId="edit"))
            send(id=33,method="item/commandExecution/requestApproval",params=dict(scope,command="echo test",availableDecisions=["accept","decline"]))
            for key, choice in [(33,"accept"),("file","acceptForSession")]:
                reply = json.loads(sys.stdin.readline())
                assert reply["id"] == key and reply["result"] == {"decision":choice}
        elif prompt in ("question","approval"):
            name = "item/tool/requestUserInput" if prompt == "question" else "item/commandExecution/requestApproval"
            send(id=99,method=name,params=dict(threadId=thread["id"],turnId="native-turn",command="echo test",availableDecisions=["decline","cancel"]))
            if prompt == "question": continue
            reply = json.loads(sys.stdin.readline())
            assert reply["id"] == 99 and reply["result"] == {"decision":"decline"}
        else: assert prompt == "hello" or (case == "own-thread" and prompt in ("B", "C", "D"))
        for tid, text in [("other","wrong"),("native-turn","world")]:
            send(method="item/completed",params=dict(threadId=thread["id"],turnId=tid,item=dict(type="agentMessage",text=text)))
            send(method="turn/completed",params=dict(threadId=thread["id"],turn=dict(id=tid,status="completed")))
