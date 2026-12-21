import { test } from 'node:test'
import assert from 'node:assert/strict'
import { ingress } from './ingress.js'

test('public MCP requires a live grant for this user, client, resource and scope on every request', async t => {
  const resource = 'https://trial.example/mcp'
  const issuer = 'https://issuer.example'
  const config = {resource, issuer, clientId: 'chatgpt', subject: 'trial'}
  const valid = {active:true, iss:issuer, aud:resource, client_id:'chatgpt', sub:'trial',
    scope:'mcp', exp: Math.floor(Date.now()/1000)+60, token_type:'Bearer', grant_id:'trial-grant'}
  let claims = valid
  const events = []
  let calls = 0
  const server = ingress(config, async () => claims, async request => {
    calls++
    assert.equal(request.method, 'tools/list')
    return new Response('{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}')
  }, event=>events.push(event))
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  const base = 'http://127.0.0.1:' + server.address().port
  const request = (path='/mcp', token='trial') => fetch(base+path, {
    method:'POST', headers:{'content-type':'application/json', authorization:token ? 'Bearer '+token : ''},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list'})
  })
  for (const path of ['/sessions','/doctor','/mcp/../sessions']) assert.equal((await request(path)).status,404)
  const denied = await request('/mcp','')
  assert.equal(denied.status,401)
  assert.match(denied.headers.get('www-authenticate'),/oauth-protected-resource/)
  assert.equal(events.at(-1),'oauth_challenge')
  const discovery = await fetch(base+'/.well-known/oauth-protected-resource/mcp')
  assert.deepEqual((await discovery.json()).authorization_servers,[issuer])
  for (const change of [{aud:'other'}, {iss:'other'}, {sub:'other'}, {client_id:'other'},
    {scope:'mcp.read'}, {exp:1}, {active:false}, {nbf:valid.exp}, {token_type:'refresh_token'}]) {
    claims = {...valid,...change}
    assert.equal((await request()).status,401)
    assert.equal(events.at(-1),'denied')
  }
  claims=valid
  assert.equal((await request()).status,200)
  claims={...valid,active:false}
  assert.equal((await request()).status,401)
  assert.equal(calls,1)
})

test('only a successful session listing proves Dot can read; the admin endpoint stays private', async t=>{
  const config={resource:'secure',clientId:'dot',subject:'owner'}
  const reports=[]
  let reply={jsonrpc:'2.0',id:1,result:{isError:true,content:[{type:'text',text:'[]'}]}}
  const server=ingress(config,async()=>({active:true,client_id:'dot',sub:'owner',aud:'secure',token_type:'bearer',scope:'mcp',exp:Math.floor(Date.now()/1000)+30}),async()=>Response.json(reply),s=>reports.push(s))
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve))
  t.after(()=>server.close())
  const send=(name,path='/mcp')=>fetch(`http://127.0.0.1:${server.address().port}${path}`,{method:'POST',headers:{authorization:'Bearer test','content-type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',params:{name}})})
  assert.equal((await send('list_sessions','/revoke-grant')).status,404)
  await send('list_sessions')
  reply.result.isError=false
  await send('list_providers')
  assert.ok(!reports.includes('read_verified'))
  await send('list_sessions')
  assert.equal(reports.at(-1),'read_verified')
  reply.result.content[0].text='{"confirmed":false}'
  await send('confirm_event')
  assert.ok(!reports.includes('acknowledged'))
  reply.result.content[0].text='{"confirmed":true}'
  await send('confirm_event')
  assert.equal(reports.at(-1),'acknowledged')
})

test('only completion subscriptions change the completion diagnostic', async t => {
  const config = {resource:'secure',clientId:'dot',subject:'owner'}
  const reports = []
  const claims = {active:true,client_id:'dot',sub:'owner',aud:'secure',token_type:'bearer',scope:'mcp',exp:Math.floor(Date.now()/1000)+30}
  let result = {id:'sub'}
  const server = ingress(config, async()=>claims, async()=>Response.json({result}), event=>reports.push(event))
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve))
  t.after(()=>server.close())
  async function send(method, name) {
    await fetch(`http://127.0.0.1:${server.address().port}/mcp`, {
      method:'POST', headers:{authorization:'Bearer test','content-type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method,params:{name}})
    })
    return reports.splice(0)
  }
  for (const name of ['approval.requested','question.asked','question.resolved','turn.recovery_required']) {
    result = {id:'sub'}
    assert.deepEqual(await send('events/subscribe', name), ['accepted'])
    assert.deepEqual(await send('events/unsubscribe', name), ['accepted'])
    result = null
    assert.deepEqual(await send('events/subscribe', name), ['accepted'])
  }
  assert.deepEqual(await send('events/subscribe','turn.completed'), ['accepted','subscription_failed'])
})
