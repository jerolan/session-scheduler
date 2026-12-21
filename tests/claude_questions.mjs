// Stdio only. --fixture selects a simulated CLI. --login requires an isolated test account.
import {writeRegistry} from './private_registry.mjs'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {createInterface} from 'node:readline'
import {mkdir,mkdtemp} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {once} from 'node:events'
import {setTimeout as delay} from 'node:timers/promises'
const fixture=process.argv[3]==='--fixture'
const login=process.argv[4]==='--login'
assert.ok(process.argv[2] && process.argv[3] && (!fixture || process.argv[4]))
const root=await mkdtemp(join(tmpdir(),'scheduler31-claude-'))
const workspace=join(root,'workspace')
await mkdir(workspace)
const cli=resolve(process.argv[fixture?4:3])
const env={PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,COMSPEC:process.env.COMSPEC,
  HOME:root,USERPROFILE:root,APPDATA:root,LOCALAPPDATA:root,TEMP:root,TMP:root,TMPDIR:root,
  CLAUDE_CONFIG_DIR:root,CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC:'1',
  SESSION_SCHEDULER_CLAUDE_COMMAND:cli,SESSION_SCHEDULER_RUNTIME_MODE_CEILING:fixture?'full-access':'supervised',SESSION_SCHEDULER_STATE_DIR:join(root,'state')}
if(fixture)env.FIXTURE_NODE=process.execPath
if(login){
  assert.ok(!fixture)
  console.log('Isolated trial',root)
  const auth=spawn(cli,['auth','login'],{env,cwd:root,stdio:'inherit'})
  const [code]=await once(auth,'exit')
  assert.equal(code,0)
}
const child=spawn(resolve(process.argv[2]),[],{env,cwd:root,windowsHide:true,stdio:['pipe','pipe','inherit']})
const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
let seq=0
async function call(name,args,fail=false){
  const id=++seq
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method:'tools/call',params:{name,arguments:args}})+'\n')
  const {value}=await lines.next()
  const msg=JSON.parse(value)
  assert.equal(msg.id,id)
  assert.equal(msg.result.isError,fail,name+' '+(msg.result.isError?msg.result.content[0].text:''))
  return JSON.parse(msg.result.content[0].text)
}
async function wait(ids,check){
  for(let i=0;i<(fixture?200:1200);i++){
    const row=await call('inspect_session',ids)
    if(check(row))return row
    assert.ok(['running','recovering','cancelling','cancelled'].includes(row.status),row.unavailable_reason??row.status)
    await delay(100)
  }
  throw Error('Timed out')
}
try{
  await writeRegistry(join(root,'state','workspaces.json'),[{name:'Trial',path:workspace}])
  const ids=await call('delegate',{runtimeMode:'supervised',workspace,agent:'claude',prompt:'Use AskUserQuestion exactly once. Set question to Color? and offer Blue and Red, single selection. After the answer reply with the chosen label only.',request_id:'trial'})
  if(!fixture){
    const row=await wait(ids,r=>['completed','failed','unknown'].includes(r.status)||r.question)
    console.log({root,...ids,native:row.native_session_id,status:row.status,reason:row.unavailable_reason,question:row.question?.id})
    assert.equal(row.question?.status,'pending','No live Claude question')
    assert.equal(row.question.questions.length,1)
    const [field]=row.question.questions
    assert.equal(field.key,'Color?')
    assert.equal(field.multiSelect,false)
    assert.deepEqual(field.options.map(o=>o.label).sort(),['Blue','Red'])
    await call('answer_question',{...ids,request_id:row.question.id,answer:{'Color?':'Blue'}})
    const done=await wait(ids,r=>r.status==='completed')
    assert.equal(done.native_session_id,row.native_session_id)
    assert.equal(done.turn_id,ids.turn_id)
    assert.equal(done.question.answered_by,'Dot')
    assert.equal(done.result.trim(),'Blue')
    console.log({status:done.status,native:done.native_session_id,request:done.question.id})
  }else{
    async function rejectBash(turn){
      for(let i=0;i<100;i++){
        const {approvals}=await call('list_approvals',{session_id:turn.session_id})
        if(!approvals.length){await new Promise(resolve=>setTimeout(resolve,20));continue}
        const [{action,request_id,decisions}]=approvals
        assert.equal(action.input.command,'echo forbidden')
        assert.deepEqual(decisions,['once','reject'])
        const reply={...turn,request_id,decision:'reject',reason:'Keep original'}
        assert.deepEqual(await call('respond_approval',reply),{status:'resolved',reasonDelivered:true})
        return
      }
      assert.fail('No Bash approval')
    }
    async function approveEdit(turn,decision){
      for(let i=0;i<100;i++){
        const {approvals:[request]}=await call('list_approvals',{session_id:turn.session_id})
        if(!request){await delay(20);continue}
        assert.equal(request.action.input.file_path,'a.txt')
        assert.ok(request.decisions.includes(decision))
        await call('respond_approval',{...turn,request_id:request.request_id,decision})
        return
      }
      assert.fail('No Edit approval')
    }
    await rejectBash(ids)
    await approveEdit(ids,'once')
    const row=await wait(ids,r=>r.question?.status==='pending')
    assert.equal(row.question.id,'toolu_trial')
    assert.equal(row.question.questions[0].key,'Color?')
    assert.equal(row.capabilities.answer,true)
    const reply={...ids,request_id:row.question.id,answer:{'Color?':'Blue'}}
    for(const bad of [{turn_id:undefined},{request_id:'toolu_bash'},{turn_id:'other'},{session_id:'elsewhere'},{answer:{'Color?':'Green'}},{answer:{'Color?':'Blue',allow:true}}])
      await call('answer_question',{...reply,...bad},true)
    await call('answer_question',reply)
    await call('answer_question',reply,true)
    const done=await wait(ids,r=>r.status==='completed')
    assert.equal(done.native_session_id,row.native_session_id)
    assert.equal(done.turn_id,ids.turn_id)
    assert.equal(done.question.answered_by,'Dot')
    assert.equal(done.result,'Blue')
    assert.deepEqual(done.messages.map(m=>m.author),['Dot','Agent','Dot','Agent'])
    const next=await call('follow_up',{runtimeMode:'supervised',session_id:ids.session_id,prompt:'continue',request_id:'follow'})
    await rejectBash(next)
    await approveEdit(next,'always')
    const continued=await wait(next,r=>r.question?.status==='pending')
    assert.equal(continued.native_session_id,row.native_session_id)
    assert.notEqual(next.turn_id,ids.turn_id)
    assert.equal(continued.question.questions[0].multiSelect,true)
    await call('answer_question',reply,true)
    await call('answer_question',{...reply,...next,answer:{'Color?':['Blue','Blue']}},true)
    await call('answer_question',{...reply,...next,answer:{'Color?':['Blue','Red']}})
    const final=await wait(next,r=>r.status==='completed')
    assert.equal(final.native_session_id,row.native_session_id)
    assert.equal(final.messages.length,8)
    for(const [runtimeMode,permission] of [['auto-accept-edits','acceptEdits'],['auto','auto'],['full-access','bypassPermissions']]){
      const turn=await call('follow_up',{runtimeMode,session_id:ids.session_id,prompt:permission})
      assert.equal(turn.runtimeMode,runtimeMode)
      assert.equal((await wait(turn,r=>r.status==='completed')).result,permission)
    }
    const busy=await call('delegate',{runtimeMode:'supervised',workspace,agent:'claude',prompt:'hold'})
    await rejectBash(busy)
    await approveEdit(busy,'once')
    const active=await wait(busy,r=>r.question?.status==='pending')
    assert.equal(active.capabilities.steer,false)
    const replacement=await call('follow_up',{session_id:busy.session_id,runtimeMode:'auto',mode:'restart',prompt:'auto'})
    assert.equal(replacement.delivery,'restarted')
    const restarted=await wait(replacement,r=>r.turn_id===replacement.turn_id && r.status==='completed')
    assert.equal(restarted.native_session_id,active.native_session_id)
    assert.equal(restarted.result,'auto')
    console.log({root,...ids,native:done.native_session_id,request:done.question.id,status:done.status,continued:next.turn_id})
  }
}finally{child.stdin.end()}
