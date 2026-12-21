import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { randomBytes } from 'node:crypto'
import { start } from './service.js'

test('existing secure route separates readiness, bearer rejection and a successful MCP request', async t=>{
  const core = createServer((req,res)=>{
    assert.equal(req.url,'/mcp')
    assert.equal(req.headers.authorization,'Bearer local-test')
    res.end(JSON.stringify({jsonrpc:'2.0',id:1,result:{tools:[]}}))
  }).listen(0,'127.0.0.1')
  await once(core,'listening')
  t.after(()=>core.close())
  const ready = createServer((req,res)=>{
    assert.equal(req.url,'/readyz')
    res.end('ok')
  }).listen(0,'127.0.0.1')
  await once(ready,'listening')
  t.after(()=>ready.close())
  const reservation = createServer().listen(0,'127.0.0.1')
  await once(reservation,'listening')
  const port = reservation.address().port
  await new Promise(resolve=>reservation.close(resolve))
  const bearer = randomBytes(32).toString('hex')
  const events=[]
  const service = await start({mode:'secure',key:'local-test',port:core.address().port,guardPort:0},
    {port,readyPort:ready.address().port},()=>({getPassword:async()=>bearer}),event=>events.push(event))
  t.after(service.close)
  assert.deepEqual(events,['connected'])
  const call = token=>fetch('http://127.0.0.1:'+port+'/mcp',{
    method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},
    body:JSON.stringify({jsonrpc:'2.0',method:'tools/list',id:1})
  })
  assert.equal((await call('wrong')).status,401)
  assert.equal(events.at(-1),'denied')
  assert.equal((await call(bearer)).status,200)
  assert.equal(events.at(-1),'accepted')
})

test('issuer discovery requires S256 and refresh, and every access token requires PKCE evidence', async t=>{
  const {oauth} = await import('./service.js')
  const config = {issuer:'https://issuer.example',subject:'user',clientId:'chatgpt',introspectionClient:'scheduler'}
  const metadata = {issuer:config.issuer,authorization_endpoint:config.issuer+'/authorize',
    token_endpoint:config.issuer+'/token',revocation_endpoint:config.issuer+'/revoke',
    response_types_supported:['code'],introspection_endpoint:config.issuer+'/introspect',
    code_challenge_methods_supported:['S256'], grant_types_supported:['authorization_code','refresh_token']}
  const vault={getPassword:async()=> 'fixture'}
  let grant={active:true,grant_id:'grant'}
  const responses = new Map()
  t.mock.method(globalThis,'fetch',async(url,options)=>{
    assert.equal(options.redirect,'error')
    if (String(url)===config.issuer+'/.well-known/oauth-authorization-server') return Response.json(metadata)
    assert.equal(String(url),metadata.introspection_endpoint)
    return Response.json(responses.get(options.body.get('token')) ?? {active:false})
  })
  for (const [flag,expected] of [[true,'callback_stable'],[false,'callback_specific'],['true','callback_specific']]) {
    metadata.authorization_response_iss_parameter_supported=flag
    const reports=[]
    await oauth(config,vault,event=>reports.push(event))
    assert.deepEqual(reports,[expected])
  }
  delete metadata.authorization_response_iss_parameter_supported
  const introspect=await oauth(config,vault)
  responses.set('first',grant)
  assert.equal((await introspect('first')).active,false)
  grant={...grant,code_challenge_method:'S256'}
  responses.set('first',grant)
  assert.equal((await introspect('first')).active,true)
  responses.set('ambiguous',{...grant,grant_id:['grant']})
  assert.equal((await introspect('ambiguous')).active,false)
  responses.delete('first')
  responses.set('renewed',grant)
  assert.equal((await introspect('first')).active,false)
  assert.equal((await introspect('renewed')).grant_id,'grant')
  responses.delete('renewed')
  assert.equal((await introspect('renewed')).active,false)
  for (const invalid of [
    {grant_types_supported:['refresh_token']}, {response_types_supported:['token']},
    {revocation_endpoint:undefined}, {token_endpoint:'http://issuer.example/token'},
    {authorization_endpoint:undefined}, {introspection_endpoint:'https://other.example/introspect'},
    {code_challenge_methods_supported:'S256'}, {introspection_endpoint:'https://user@issuer.example/introspect'}
  ]) {
    const original={...metadata}
    Object.assign(metadata,invalid)
    await assert.rejects(oauth(config,vault))
    Object.assign(metadata,original)
  }
  metadata.code_challenge_methods_supported=['plain']
  await assert.rejects(oauth(config,vault))
})

test('secure mode rejects shared MCP and readiness port before keyring access',async()=>{
  let queried = false
  await assert.rejects(start({mode:'secure'},{port:49211,readyPort:49211},()=>{
    queried = true
    throw Error()
  }))
  assert.equal(queried,false)
})

test('operator can obtain keyring names offline without secrets', async t=>{
  const {execFileSync} = await import('node:child_process')
  const {mkdtemp,rm,writeFile} = await import('node:fs/promises')
  const {tmpdir} = await import('node:os')
  const {join} = await import('node:path')
  const {fileURLToPath} = await import('node:url')
  const directory = await mkdtemp(join(tmpdir(),'entry-test-'))
  t.after(()=>rm(directory,{recursive:true,force:true}))
  const entry = mode=>execFileSync(process.execPath,[
    fileURLToPath(new URL('./main.js',import.meta.url)),'--entry',mode,directory
  ],{input:'',encoding:'utf8'}).trim()
  const configure = issuer=>writeFile(join(directory,'connection.json'),JSON.stringify({
    open:{issuer,introspectionClient:'test'},secure:{port:1234,readyPort:1235}
  }))
  await configure('https://first.example')
  const first = entry('open')
  assert.match(first,/^[a-f0-9]{64}-introspection-[a-f0-9]{64}$/)
  assert.match(entry('secure'),/^[a-f0-9]{64}-secure$/)
  await configure('https://second.example')
  assert.notEqual(entry('open'),first)
})

test('secure readiness backs off until recovery and resets on manual check', async t=>{
  const reservation = createServer().listen(0,'127.0.0.1')
  await once(reservation,'listening')
  const port = reservation.address().port
  await new Promise(resolve=>reservation.close(resolve))
  t.mock.timers.enable({apis:['setTimeout','setInterval']})
  let ok = false
  t.mock.method(globalThis,'fetch',async()=>({ok}))
  const events = []
  const service = await start({mode:'secure',guardPort:0}, {port,readyPort:1},
    ()=>({getPassword:async()=>'a'.repeat(64)}),event=>events.push(event))
  t.after(service.close)
  assert.deepEqual(events,['disconnected'])
  async function after(seconds) {
    const before = events.length
    t.mock.timers.tick(seconds*1000-1)
    await Promise.resolve()
    assert.equal(events.length,before)
    t.mock.timers.tick(1)
    await Promise.resolve()
    assert.equal(events.length,before+1)
    assert.equal(events.at(-1),ok?'connected':'disconnected')
  }
  for (const seconds of [1,2,4,8,16,32,60,60]) await after(seconds)
  await service.check()
  assert.equal(events.length,10)
  await after(1)
  ok = true
  await after(2)
  await after(10)
  ok = false
  await after(10)
  await after(1)
})
