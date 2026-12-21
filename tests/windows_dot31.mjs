// Run with Node and an isolated Scheduler binary. Optional third argument is
// the installed OpenCode executable. Never inherits a user's provider profile.
import {writeRegistry} from './private_registry.mjs'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {createHmac,randomBytes} from 'node:crypto'
import {mkdir,mkdtemp,readFile,writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'

const [binary,provider,command]=process.argv.slice(2)
const scheduler=resolve(binary)
const cli=['codex','claude'].includes(provider)?provider:null
const opencode=provider && !cli?resolve(provider):null
const fixture=!provider
const root=await mkdtemp(join(tmpdir(),'scheduler31-'))
const workspace=join(root,'trial')
await mkdir(workspace)
const access=join(root,'environment.json')
const token=randomBytes(32).toString('hex'), password=randomBytes(32).toString('hex')
const key=randomBytes(32), events=[]
const subscriptions=new Map(), attempts=[]
let generation=0
const listen=async handler=>{
  const s=createServer(handler).listen(0,'127.0.0.1')
  await once(s,'listening')
  return s
}
async function free(){
  const s=await listen()
  const port=s.address().port
  await new Promise(done=>s.close(done))
  return port
}
const receiver=await listen(async(req,res)=>{
  let raw=''
  for await(const chunk of req)raw+=chunk
  const body=JSON.parse(raw), id=req.headers['webhook-id']
  const sig=createHmac('sha256',key).update(id+'.'+req.headers['webhook-timestamp']+'.'+raw).digest('base64')
  assert.equal(req.headers['webhook-signature'],'v1,'+sig)
  if(body.type!=='verification'){
    assert.equal(body.eventId,id)
    events.push(body)
    if(fixture){
      const subscription=req.headers['x-mcp-subscription-id']
      console.log(JSON.stringify({generation,subscription,id,name:body.name,...body.data}))
      assert.equal(subscription,subscriptions.get(body.name))
      attempts.push([generation,body.name])
      // Keep the first POST open until the Scheduler is stopped before the 2xx.
      if(generation===1 && body.name==='question.asked')return
    }
  }
  res.end(JSON.stringify({challenge:body.challenge}))
})
const callback='http://127.0.0.1:'+receiver.address().port+'/hook'
const isolated={SystemRoot:process.env.SystemRoot,PATH:process.env.PATH,COMSPEC:process.env.COMSPEC}
for(const k of ['HOME','USERPROFILE','LOCALAPPDATA','APPDATA','XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_STATE_HOME','XDG_CACHE_HOME','TEMP','TMP'])isolated[k]=root
if(cli){
  isolated['SESSION_SCHEDULER_'+cli.toUpperCase()+'_COMMAND']=resolve(command)
  isolated.CODEX_HOME=join(root,'codex')
  isolated.CLAUDE_CONFIG_DIR=join(root,'claude')
  await mkdir(isolated.CODEX_HOME)
  await mkdir(isolated.CLAUDE_CONFIG_DIR)
}
const opts={cwd:workspace,windowsHide:true,stdio:'ignore'}
let native,core,session,message,answered=false,replies=0,prompts=0
const port=await free(), apiPort=await free(), localPort=await free()
const url='http://127.0.0.1:'+apiPort
async function until(fn){
  for(let i=0;i<160;i++){
    const value=await fn()
    if(value)return value
    await delay(250)
  }
  throw Error('timeout')
}
async function rpc(method,params){
  const r=await fetch('http://127.0.0.1:'+port+'/mcp',{method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method,params})})
  const body=await r.json()
  assert.ok(body.result,JSON.stringify(body.error))
  return body.result
}
async function call(name,args,error=false){
  const result=await rpc('tools/call',{name,arguments:args})
  assert.equal(result.isError,error,name+' '+(result.isError?result.content[0].text:''))
  return JSON.parse(result.content[0].text)
}
async function state(name){
  return JSON.parse(await readFile(join(root,'state',name+'.json'),'utf8'))
}
async function receipt(event){
  const sub=(await state('event-subscriptions')).find(s=>s.id===subscriptions.get(event.name))
  // Never include the subscription secret in diagnostics.
  return {delivered:sub.delivered_questions??[],accepted:sub.accepted??[]}
}
async function waitAccepted(event){
  await until(async()=>!(await state('pending-events')).length)
  const saved=await receipt(event)
  console.log(JSON.stringify({pending:0,id:event.eventId,...saved}))
  const expected=event.name==='turn.completed'
    ? {session_id:event.data.session_id,turn_id:event.data.turn_id,event_id:event.eventId}
    : [event.data.session_id,event.eventId]
  assert.deepEqual(saved.accepted,[expected])
  if(event.name.startsWith('question.'))assert.deepEqual(saved.delivered,[event.eventId])
}
async function start(){
  generation++
  core=spawn(scheduler,[],{...opts,env:{...isolated,SESSION_SCHEDULER_HTTP_PORT:port,
    SESSION_SCHEDULER_STATE_DIR:join(root,'state'),SESSION_SCHEDULER_ACCOUNT:'trial',
    SESSION_SCHEDULER_ENVIRONMENT_FILE:access,SESSION_SCHEDULER_BEARER_TOKEN:token,
    SESSION_SCHEDULER_LOCAL_READ_PORT:localPort,SESSION_SCHEDULER_LOCAL_READ_TOKEN:password+'-reader',
    SESSION_SCHEDULER_V2_URL:url,SESSION_SCHEDULER_V2_PASSWORD:password,
    SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK:'1',SESSION_SCHEDULER_CALLBACK_URL:callback}})
  await until(()=>{assert.equal(core.exitCode,null,'scheduler startup');return rpc('ping',{}).catch(()=>false)})
}
async function stop(p){
  if(p&&p.exitCode===null&&p.signalCode===null){const done=once(p,'exit');p.kill();await done}
}
async function fake(req,res){
  let raw=''
  for await(const chunk of req)raw+=chunk
  const body=raw?JSON.parse(raw):null
  const send=data=>res.end(JSON.stringify({data}))
  const path='/api/session/'+session?.id
  const form={id:'frm_trial',sessionID:session?.id,title:'Trial',fields:[{type:'string',title:'Color?',key:'color',required:true,options:[{label:'Blue',value:'blue'}]}]}
  if(req.url==='/api/session'){session=body;send(session)}
  else if(req.url===path)send(session)
  else if(req.url===path+'/prompt'){prompts++;message=body.id;send({sessionID:session.id,id:message,type:'user'})}
  else if(req.url.includes('/log?'))res.end('data: '+JSON.stringify({type:'log.synced',aggregateID:session.id,seq:5})+'\n\n')
  else if(req.url.startsWith(path+'/message?')){
    const list=[{id:message,type:'user'}]
    if(answered)list.push({type:'assistant',content:[{type:'text',text:'OK'}]},{type:'idle',id:'msg_idle',outcome:'succeeded'})
    send(list.reverse())
  }
  else if(req.url===path+'/permission')send([])
  else if(req.url===path+'/form')send(answered?[]:[form])
  else if(req.url===path+'/form/frm_trial')send({...form,state:{status:answered?'answered':'pending'}})
  else if(req.url===path+'/form/frm_trial/reply'){assert.equal(body.answer.color,'blue');answered=true;replies++;res.writeHead(204).end()}
  else res.writeHead(404).end()
}
try{
  if(opencode){
    native=spawn(opencode,['serve','--hostname','127.0.0.1','--port',String(apiPort)],{...opts,env:{...isolated,OPENCODE_SERVER_PASSWORD:password}})
    await until(()=>fetch(url+'/api/session').then(r=>r.status===401).catch(()=>false))
  }else if(fixture){
    native=createServer(fake).listen(apiPort,'127.0.0.1')
    await once(native,'listening')
  }
  await writeFile(access,JSON.stringify({runtimeModeCeiling:'read-only'}))
  await start()
  await writeRegistry(join(root,'state','workspaces.json'),[{name:'Trial',path:workspace}])
  const args={runtimeMode:'supervised',workspace,agent:cli??'opencode',prompt:'Reply OK only. Do not use tools.',request_id:'trial'}
  await call('delegate',args,true)
  await writeFile(access,JSON.stringify({runtimeModeCeiling:'supervised'}))
  await call('delegate',{...args,workspace:root},true)
  for(const name of ['turn.completed','question.asked','question.resolved']){
    const sub=await rpc('events/subscribe',{name,arguments:{},delivery:{mode:'webhook',url:callback,secret:'whsec_'+key.toString('base64')}})
    subscriptions.set(name,sub.id)
  }
  const ids=await call('delegate',args)
  if(fixture){
    await until(()=>events.some(e=>e.name==='question.asked'))
    await stop(core)
    const [asked]=events
    const pending=await state('pending-events')
    assert.equal(pending.length,1)
    const {subscription_id,event_id,session_id,turn_id,request_id,timestamp}=pending[0]
    assert.equal(subscription_id,subscriptions.get(asked.name))
    assert.equal(event_id,asked.eventId)
    assert.equal(timestamp,asked.timestamp)
    assert.deepEqual({session_id,turn_id,request_id},asked.data)
    assert.equal(request_id,'frm_trial')
    const before=await receipt(asked)
    console.log(JSON.stringify({pending:event_id,...before}))
    assert.deepEqual(before,{delivered:[],accepted:[]})

    await start()
    await until(()=>events.length>=2)
    assert.deepEqual(events[1],asked)
    await waitAccepted(asked)
    // Restart again with the same unanswered form, now after durable acceptance.
    await stop(core)
    await start()
    assert.deepEqual(await call('delegate',args),ids)
    const reply={...ids,request_id:'frm_trial',answer:{color:'blue'}}
    await call('answer_question',{...reply,answer:{color:'red'}},true)
    await call('answer_question',reply)
    await call('answer_question',reply,true)
  }
  await until(()=>events.some(e=>e.name==='turn.completed'))
  const row=await call('inspect_session',ids)
  for(const e of events){
    assert.equal(e.data.session_id,ids.session_id)
    assert.equal(e.data.turn_id,ids.turn_id)
  }
  if(fixture){
    await waitAccepted(events.at(-1))
    assert.deepEqual(attempts,[[1,'question.asked'],[2,'question.asked'],[3,'question.resolved'],[3,'turn.completed']])
    assert.equal(events[3].data.reason,'end_turn')
    assert.deepEqual(events[2].data,events[0].data)
    await waitAccepted(events[2])
    assert.equal(new Set(events.map(e=>e.eventId)).size,3)
    assert.deepEqual(row.messages.filter(m=>m.kind).map(m=>[m.kind,m.request_id,m.turn_id,m.author]),[
      ['question','frm_trial',ids.turn_id,'Agent'],['question.resolved','frm_trial',ids.turn_id,'Dot']
    ])
    assert.equal(replies,1)
    assert.equal(prompts,1)
    assert.equal(row.question.answered_by,'Dot')
    assert.equal(row.status,'completed')
    assert.deepEqual(row.messages.filter(m=>!m.kind).map(m=>m.author),['Dot','Agent'])
  }
  const read=await fetch('http://127.0.0.1:'+localPort+'/sessions',{headers:{authorization:'Bearer '+password+'-reader'}})
  const snapshot=await read.json()
  assert.equal(snapshot.sessions[0].session_id,ids.session_id)
  assert.equal(snapshot.sessions[0].status,row.status)
  assert.equal(snapshot.confirmed_event,undefined)
  assert.equal(snapshot.receipt,undefined)
  await call('confirm_event',{session_id:ids.session_id,event_id:'evt_wrong'},true)
  const event_id=events.at(-1).eventId
  await call('confirm_event',{session_id:ids.session_id,event_id})
  const confirmed=await fetch('http://127.0.0.1:'+localPort+'/sessions',{headers:{authorization:'Bearer '+password+'-reader'}})
  const received=await confirmed.json()
  assert.equal(received.confirmed_event,event_id)
  assert.deepEqual(received.receipt,{session_id:ids.session_id,turn_id:ids.turn_id,event_id})
  await writeFile(access,JSON.stringify({revoked:true}))
  await call('inspect_session',ids,true)
  if(fixture){
    await stop(core)
    assert.equal(attempts.length,4)
  }
  console.log(JSON.stringify({root,source:cli??(opencode?'OpenCode isolated':'fixture'),reason:row.unavailable_reason,...ids,native:row.native_session_id,run:row.native_run_id,status:row.status,events:events.map(e=>[e.name,e.eventId])}))
}finally{
  await stop(core)
  if(opencode)await stop(native)
  else native?.close()
  receiver.close()
}
