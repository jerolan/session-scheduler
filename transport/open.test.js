import test from 'node:test'
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { createHmac, randomBytes } from 'node:crypto'
import { spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { setTimeout as delay } from 'node:timers/promises'
import { start } from './service.js'

async function reservePorts() {
  const sockets = [createServer(),createServer()]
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
  timeout: 15000
}, async t => {
  const directory = await mkdtemp(join(tmpdir(),'scheduler-open-'))
  const signingKey = randomBytes(32)
  const completion = Promise.withResolvers()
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
    else completion.resolve(receipt)
    res.end(JSON.stringify({challenge:event.challenge}))
  }).listen(0,'127.0.0.1')
  await once(receiver,'listening')
  const callback = 'http://127.0.0.1:'+receiver.address().port+'/callback'
  const key = randomBytes(32).toString('hex')
  const [port,guardPort] = await reservePorts()
  const core = spawn(binary,[],{cwd:directory,env:{
    PATH:'/usr/bin:/bin', SESSION_SCHEDULER_HTTP_PORT:String(port),
    SESSION_SCHEDULER_BEARER_TOKEN:key, SESSION_SCHEDULER_ACCOUNT:'test',
    SESSION_SCHEDULER_STATE_DIR:directory, SESSION_SCHEDULER_WORKSPACES:directory,
    SESSION_SCHEDULER_ACP_COMMAND:fileURLToPath(new URL('../tests/acp_fixture.py',import.meta.url)),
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
  let active = true
  t.mock.method(globalThis,'fetch',async (url,options) => {
    if (new URL(url).hostname === '127.0.0.1') return http(url,options)
    if (String(url) === issuer+'/.well-known/oauth-authorization-server') return Response.json({
      issuer,authorization_endpoint:issuer+'/authorize',token_endpoint:issuer+'/token',
      revocation_endpoint:issuer+'/revoke',introspection_endpoint:issuer+'/check',
      response_types_supported:['code'],grant_types_supported:['authorization_code','refresh_token'],
      code_challenge_methods_supported:['S256']
    })
    assert.equal(String(url),issuer+'/check')
    assert.equal(options.headers.authorization,'Basic '+Buffer.from('scheduler:trial').toString('base64'))
    assert.equal(options.body.get('token'),'test-access')
    return Response.json({active,iss:issuer,aud:resource,client_id:'chatgpt',sub:'test',scope:'mcp',
      exp:Math.floor(Date.now()/1000)+60,token_type:'Bearer',grant_id:'g',code_challenge_method:'S256'})
  })
  const entries = new Map([['introspection','trial']])
  const vault = name => ({getPassword:async()=>entries.get(name),setPassword:async v=>entries.set(name,v)})
  const reports = []
  let base
  const tunnel = {
    ensure:async()=>({hostname:'trial.example'}),
    connect:async ({routes,onRouteConflict,onEvent})=>{
      assert.equal(onRouteConflict,'fail')
      assert.match(routes['@'],/^127\.0\.0\.1:\d+$/)
      base = 'http://'+routes['@']
      onEvent({type:'connected'})
      const {promise,resolve} = Promise.withResolvers()
      return {closed:promise,close:async()=>resolve()}
    }
  }
  service = await start({mode:'open',directory,key,port,guardPort},config,vault,
    status=>reports.push(status),()=>({tunnel}))
  assert.deepEqual(reports,['url '+resource,'connected'])
  assert.equal((await fetch(base+'/doctor')).status,404)
  const info = await fetch(base+'/.well-known/oauth-protected-resource/mcp')
  assert.equal((await info.json()).resource,resource)
  const post = (method,params={},token='test-access')=>fetch(base+'/mcp',{
    method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method,params})
  })
  assert.equal((await post('events/list',{},'')).status,401)
  for (let i=0;i<50 && (await post('ping')).status===503;i++) await delay(50)
  const rpc = async (method,params)=>{
    const response = await post(method,params)
    assert.equal(response.status,200)
    const {result,error} = await response.json()
    assert.equal(error,undefined)
    return result
  }
  assert.ok((await rpc('events/list')).events.some(e=>e.name==='turn.completed'))
  const call = async (name,args)=>{
    const result = await rpc('tools/call',{name,arguments:args})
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
  const ids = await call('delegate',{workspace:directory,prompt:'hello'})
  const receipt = await completion.promise
  assert.equal(receipt.signed,true)
  assert.equal(receipt.id,id)
  assert.equal(receipt.event.name,'turn.completed')
  assert.deepEqual(receipt.event.data,{...ids,reason:'end_turn'})
  await rpc('events/unsubscribe',params)
  assert.equal(reports.at(-1),'unsubscribed')
  active = false
  assert.equal((await post('events/list')).status,401)
  assert.equal(reports.at(-1),'denied')
})
