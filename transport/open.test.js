import test from 'node:test'
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { createHmac, randomBytes } from 'node:crypto'
import { spawn } from 'node:child_process'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { setTimeout as delay } from 'node:timers/promises'
import { start, credentialName } from './service.js'

async function reservePorts() {
  const sockets = [createServer(),createServer(),createServer()]
  try {
    await Promise.all(sockets.map(socket => once(socket.listen(0,'127.0.0.1'),'listening')))
    return sockets.map(socket => socket.address().port)
  } finally {
    await Promise.all(sockets.map(socket => new Promise(resolve => socket.close(resolve))))
  }
}

const binary = process.env.SCHEDULER_TEST_BINARY
test('OpenTunnel route discovers, subscribes and receives a signed completion from the isolated scheduler', {
  skip: !binary && 'set SCHEDULER_TEST_BINARY to the debug binary on Linux',
  timeout: 25000
}, async t => {
  const directory = await mkdtemp(join(tmpdir(),'scheduler-open-'))
  const signingKey = randomBytes(32)
  let completion = Promise.withResolvers()
  const notices = []
  let retry = false
  let challenge
  const receiver = createServer(async (req,res) => {
    let body = ''
    for await (const chunk of req) body += chunk
    const h = req.headers
    const signature = createHmac('sha256',signingKey)
      .update(h['webhook-id']+'.'+h['webhook-timestamp']+'.'+body).digest('base64')
    const event = JSON.parse(body)
    const receipt = {event, signed:h['webhook-signature'] === 'v1,'+signature, id:h['x-mcp-subscription-id']}
    if (event.type === 'verification') challenge = receipt
    else {
      notices.push(receipt)
      completion.resolve(receipt)
      if (retry) res.statusCode = 503
    }
    res.end(JSON.stringify({challenge:event.challenge}))
  }).listen(0,'127.0.0.1')
  await once(receiver,'listening')
  const callback = 'http://127.0.0.1:'+receiver.address().port+'/callback'
  const key = randomBytes(32).toString('hex')
  const readKey = randomBytes(32).toString('hex')
  const [port,guardPort,readPort] = await reservePorts()
  await writeFile(join(directory,'workspaces.json'),JSON.stringify([{name:'local',path:directory}]),{mode:0o600})
  const core = spawn(binary,[],{cwd:directory,env:{
    PATH:'/usr/bin:/bin', SESSION_SCHEDULER_HTTP_PORT:String(port),
    SESSION_SCHEDULER_BEARER_TOKEN:key, SESSION_SCHEDULER_ACCOUNT:'test',
    SESSION_SCHEDULER_STATE_DIR:directory, SESSION_SCHEDULER_RUNTIME_MODE_CEILING:'supervised',
    SESSION_SCHEDULER_ACP_COMMAND:fileURLToPath(new URL('../tests/acp_fixture.py',import.meta.url)),
    SESSION_SCHEDULER_LOCAL_READ_PORT:String(readPort), SESSION_SCHEDULER_LOCAL_READ_TOKEN:readKey,
    SESSION_SCHEDULER_DELIVERY_PORT:String(guardPort),
    SESSION_SCHEDULER_CALLBACK_URL:callback, SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK:'1'
  }})
  let service
  t.after(async () => {
    await service?.close()
    receiver.close()
    if (core.exitCode === null && core.signalCode === null) {
      const exited = once(core,'exit')
      core.kill()
      await exited
    }
    await rm(directory,{recursive:true,force:true})
  })

  const issuer = 'https://auth.example'
  const resource = 'https://trial.example/mcp'
  const config = {issuer,clientId:'chatgpt',subject:'test',introspectionClient:'scheduler'}
  const http = globalThis.fetch
  let grant
  const leaked = []
  let active = true
  let access = 'test-access'
  const expires = Math.ceil(Date.now()/1000)+3
  const credentials = new Map([[access,expires]])
  t.mock.method(globalThis,'fetch',async (url,options) => {
    if (new URL(url).hostname === '127.0.0.1') {
      if (new URL(url).port === String(port) && options?.body) {
        grant ??= JSON.parse(options.body).params?._schedulerGrant
      }
      return http(url,options)
    }
    const issuer = new URL(url).origin
    if (issuer === 'https://other.example' && options.method === 'POST') leaked.push(options.body.get('token'))
    if (String(url) === issuer+'/.well-known/oauth-authorization-server') return Response.json({
      issuer,authorization_endpoint:issuer+'/authorize',token_endpoint:issuer+'/token',
      revocation_endpoint:issuer+'/revoke',introspection_endpoint:issuer+'/check',
      response_types_supported:['code'],grant_types_supported:['authorization_code','refresh_token'],
      code_challenge_methods_supported:['S256']
    })
    assert.equal(String(url),issuer+'/check')
    assert.equal(options.headers.authorization,'Basic '+Buffer.from('scheduler:trial').toString('base64'))
    const exp = credentials.get(options.body.get('token'))
    if (!active || !exp) return Response.json({active:false})
    return Response.json({active:true,iss:issuer,aud:resource,client_id:'chatgpt',sub:'test',scope:'mcp',
      exp,token_type:'Bearer',grant_id:'g',code_challenge_method:'S256'})
  })
  const entries = new Map([[credentialName('open',config),'trial']])
  const vault = name => ({getPassword:async()=>entries.get(name),setPassword:async v=>entries.set(name,v)})
  const reports = []
  let base
  const tunnel = {
    connect:async ({routes,onRouteConflict,onEvent})=>{
      assert.equal(onRouteConflict,'fail')
      assert.match(routes['@'],/^127\.0\.0\.1:\d+$/)
      base = 'http://'+routes['@']
      onEvent({type:'connected'})
      const {promise,resolve} = Promise.withResolvers()
      return {closed:promise,close:async()=>resolve()}
    }
  }
  let registrations = 0
  const create = ({store})=>({tunnel:{...tunnel,ensure:async()=>{
    const identity = await store.load('default')
    if (identity) return identity
    registrations++
    const fresh = {hostname:'trial.example',certificateExpiry:new Date(Date.now()+60000)}
    await store.save('default',fresh)
    return fresh
  }}})
  const launch = ()=>start({mode:'open',directory,key,port,guardPort},{...config},vault,
    status=>reports.push(status),create)
  service = await launch()
  assert.deepEqual(reports,['callback_specific','url '+resource,'connected'])
  assert.equal((await fetch(base+'/doctor')).status,404)
  const info = await fetch(base+'/.well-known/oauth-protected-resource/mcp')
  assert.equal((await info.json()).resource,resource)
  const post = (method,params={},token=access,target=base)=>fetch(target+'/mcp',{
    method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method,params})
  })
  const anonymous = await post('events/list',{},'')
  assert.equal(anonymous.status,401)
  assert.doesNotMatch(anonymous.headers.get('www-authenticate'),/invalid_token/)
  for (let i=0;i<50 && (await post('ping')).status===503;i++) await delay(50)
  const rpc = async (method,params,...route)=>{
    const response = await post(method,params,...route)
    assert.equal(response.status,200)
    const {result,error} = await response.json()
    assert.equal(error,undefined)
    return result
  }
  assert.ok((await rpc('events/list')).events.some(e=>e.name==='turn.completed'))
  const call = async (name,args,...route)=>{
    const result = await rpc('tools/call',{name,arguments:args},...route)
    assert.equal(result.isError,false)
    return JSON.parse(result.content[0].text)
  }
  assert.deepEqual(await call('list_sessions',{}),[])
  const params = {name:'turn.completed',arguments:{},delivery:{
    mode:'webhook',url:callback,secret:'whsec_'+signingKey.toString('base64')
  }}
  const {id} = await rpc('events/subscribe',params)
  assert.ok(id && challenge.signed && challenge.event.challenge)
  assert.equal(challenge.id,id)
  assert.equal(reports.at(-1),'subscribed')
  const ids = await call('delegate',{workspace:directory,runtimeMode:'supervised',prompt:'hello'})
  const receipt = await completion.promise
  assert.equal(receipt.signed,true)
  assert.equal(receipt.id,id)
  assert.equal(receipt.event.name,'turn.completed')
  assert.equal(ids.runtimeMode,'supervised')
  assert.deepEqual(receipt.event.data,{session_id:ids.session_id,turn_id:ids.turn_id,reason:'end_turn'})
  const read = ()=>post('tools/call',{name:'list_sessions',arguments:{}})
  await t.test('restart restores the same tunnel identity and advertised MCP URL',async()=>{
    await service.close()
    service = await launch()
    assert.equal(registrations,1)
    const metadata = await fetch(base+'/.well-known/oauth-protected-resource/mcp')
    assert.equal((await metadata.json()).resource,resource)
  })

  await t.test('another issuer cannot reuse either credential from this profile', async()=>{
    await service.close()
    config.issuer = 'https://other.example'
    await assert.rejects(async()=>{ service = await launch() })
    assert.equal(reports.at(-1),'credential_required')
    entries.set(credentialName('open',config),'other')
    service = await launch()
    assert.ok(grant)
    const response = await fetch('http://127.0.0.1:'+guardPort+'/permit',{
      method:'POST',body:JSON.stringify({grant})
    })
    assert.equal(response.status,503)
    assert.deepEqual(leaked,[])
    await service.close()
    config.issuer = issuer
    service = await launch()
  })

  await t.test('elapsed expiry challenges the client and simulated renewal resumes signed delivery',async()=>{
    await delay(expires*1000-Date.now()+10)
    const expired = await read()
    assert.equal(expired.status,401)
    assert.match(expired.headers.get('www-authenticate'),/error="invalid_token"/)
    access = 'renewed-access'
    credentials.set(access,Math.ceil(Date.now()/1000)+60)
    assert.ok((await call('list_sessions',{})).some(row=>row.session_id===ids.session_id))
    completion = Promise.withResolvers()
    const next = await call('delegate',{workspace:directory,runtimeMode:'supervised',prompt:'renewed'})
    const notice = await completion.promise
    assert.equal(notice.id,id)
    assert.equal(notice.signed,true)
    assert.deepEqual(notice.event.data,{session_id:next.session_id,turn_id:next.turn_id,reason:'end_turn'})
  })

  await t.test('signed approval reaches Dot and rejection continues the same turn',async()=>{
    const approval = {...params,name:'approval.requested'}
    const subscription = await rpc('events/subscribe',approval)
    completion = Promise.withResolvers()
    const turn = await call('delegate',{workspace:directory,runtimeMode:'supervised',prompt:'permission'})
    const notice = await completion.promise
    assert.equal(notice.id,subscription.id)
    assert.equal(notice.signed,true)
    assert.equal(notice.event.name,approval.name)
    const {session_id,turn_id}=turn
    const {approvals:[request]}=await call('list_approvals',{session_id})
    assert.deepEqual(notice.event.data,{session_id,turn_id,request_id:request.request_id})
    completion = Promise.withResolvers()
    const result=await call('respond_approval',{...notice.event.data,decision:'reject',reason:'Keep original'})
    assert.deepEqual(result,{status:'resolved',reasonDelivered:false})
    assert.deepEqual((await completion.promise).event.data,{session_id,turn_id,reason:'end_turn'})
    await rpc('events/unsubscribe',approval)
  })

  await rpc('events/unsubscribe',params)
  assert.equal(reports.at(-1),'unsubscribed')
  const subscription = await rpc('events/subscribe',params)
  const snapshot = async ()=>{
    const response = await fetch('http://127.0.0.1:'+readPort+'/sessions',{
      headers:{authorization:'Bearer '+readKey}
    })
    assert.equal(response.status,200)
    return response.json()
  }

  retry = true
  completion = Promise.withResolvers()
  const pending = await call('delegate',{workspace:directory,runtimeMode:'supervised',prompt:'retry'})
  const attempt = await completion.promise
  assert.equal(attempt.id,subscription.id)
  assert.equal(attempt.event.data.turn_id,pending.turn_id)
  await assertEventually(async()=> (await snapshot()).delivery==='retrying')
  const count = notices.length
  retry = false
  active = false

  await t.test('revoked grant cannot read sessions',async()=>{
    assert.equal((await read()).status,401)
    assert.equal(reports.at(-1),'denied')
  })

  await t.test('revocation blocks the pending retry and subsequent completions',async()=>{
    await assertEventually(async()=> (await snapshot()).delivery==='authorization_required')
    assert.equal(notices.length,count)
    // Run directly through the isolated core, independent of the revoked route.
    const later = await call('delegate',{workspace:directory,runtimeMode:'supervised',prompt:'after'},key,'http://127.0.0.1:'+port)
    await assertEventually(async()=> (await snapshot()).sessions.some(
      row=>row.turn_id===later.turn_id && row.stop_reason==='end_turn'))
    // Observe multiple delivery checks after completion, not just a quiet receiver.
    const checkpoint = reports.length
    await assertEventually(()=>reports.slice(checkpoint).filter(status=>status==='denied').length>=3)
    assert.equal(notices.length,count)
  })

  await t.test('local history retains completed turns after revocation',async()=>{
    const {sessions} = await snapshot()
    for (const turn of [ids,pending]) {
      const row = sessions.find(row=>row.session_id===turn.session_id)
      assert.equal(row.turn_id,turn.turn_id)
      assert.equal(row.stop_reason,'end_turn')
    }
  })
})

async function assertEventually(condition) {
  for (let i=0;i<100;i++) {
    if (await condition()) return
    await delay(50)
  }
  assert.fail('condition not observed: '+condition)
}
