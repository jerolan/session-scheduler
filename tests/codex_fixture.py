#!/usr/bin/env python3
import json, os, sys

assert sys.argv[1:] == ["app-server"]
def send(**msg):
    print(json.dumps(msg), flush=True)

thread = dict(id="native-thread", cwd=os.getcwd(), status=dict(type="idle"), turns=[], model="fixture", modelProvider="openai")
settings = dict(thread=thread, model="fixture", modelProvider="openai", cwd=os.getcwd(),
                approvalPolicy="on-request", sandbox=dict(type="readOnly",networkAccess=False))
for line in sys.stdin:
    req = json.loads(line)
    method, params = req["method"], req["params"]
    if method == "initialized":
        continue
    if method == "initialize":
        result = {}
    elif method == "thread/start":
        assert params == {"cwd": os.getcwd()}
        result = settings
    elif method == "thread/read":
        tid = params["threadId"]
        assert params == dict(threadId=tid,includeTurns=True)
        if tid == "wrong-workspace":
            thread.update(id=tid,cwd="/other")
        if tid == "active":
            thread.update(id=tid,status=dict(type="active"))
        thread.update(turns=[dict(id="finished",status="completed",items=[
            dict(type="userMessage",content=[dict(type="text",text="before")]),
            dict(type="agentMessage",text="after")])])
        result = dict(thread=thread)
    elif method == "thread/resume":
        assert params == dict(threadId=thread["id"])
        result = settings
    elif method == "turn/start":
        prompt = params["input"][0]["text"]
        assert params == dict(threadId=thread["id"],input=[dict(type="text",text=prompt)])
        result = dict(turn=dict(id="native-turn",status="inProgress"))
    else:
        raise AssertionError(method)
    send(id=req["id"],result=result)
    if method == "turn/start":
        if prompt == "disconnect":
            break
        if prompt in ("question","approval"):
            name = "item/tool/requestUserInput" if prompt == "question" else "item/commandExecution/requestApproval"
            send(id=99,method=name,params=dict(threadId=thread["id"],turnId="native-turn"))
            continue
        assert prompt == "hello"
        for tid, text in [("other","wrong"),("native-turn","world")]:
            send(method="item/completed",params=dict(threadId=thread["id"],turnId=tid,item=dict(type="agentMessage",text=text)))
            send(method="turn/completed",params=dict(threadId=thread["id"],turn=dict(id=tid,status="completed")))
