import test from 'node:test'
import assert from 'node:assert/strict'
import {mkdtemp,rm,writeFile,readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {tmpdir} from 'node:os'
import {start,cleanupRevocation} from './service.js'

const generation='a'.repeat(32)
test('missing OpenTunnel identity on restart never calls registration',async t=>{
  const directory=await mkdtemp(join(tmpdir(),'connection-'))
  t.after(()=>rm(directory,{recursive:true,force:true}))
  const reports=[]
  const vault=()=>({getPassword:async()=>null,setPassword:async()=>{}})
  let created=false
  await writeFile(join(directory,'published-host'),'example.opentunnel.xyz')
  await assert.rejects(start({mode:'open',directory},{generation},vault,s=>reports.push(s),()=>{created=true}))
  assert.equal(created,false)
  assert.deepEqual(reports,['identity_missing'])
})

test('revoked Secure cleanup resumes after transport startup and core cleanup fail, without ingress', async t=>{
  const {createServer}=await import('node:http')
  const server=createServer(async(req,res)=>{
    let body=''
    for await (const chunk of req) body+=chunk
    assert.equal(req.headers.authorization,'Bearer local-admin')
    if (req.url==='/revoke-grant') {
      if (!coreReady) return res.end('{"revoked":false}')
      revoked=JSON.parse(body).grant
      return res.end('{"revoked":true}')
    }
    const message=JSON.parse(body)
      if (message.method === "tools/call") assert.equal(message.params._schedulerGrant,JSON.parse(await readFile(join(directory,"oauth-grant.json"),"utf8")).grant)
    grant=message.params._schedulerGrant
    res.end(JSON.stringify({result:{id:'subscription'}}))
  })
  let grant,revoked,coreReady=false
  const listen=s=>new Promise(resolve=>s.listen(0,'127.0.0.1',()=>resolve(s.address().port)))
  const port=await listen(server)
  t.after(()=>server.close())
  const reserve=createServer()
  const ingress=await listen(reserve)
  await new Promise(resolve=>reserve.close(resolve))
  const secrets=new Map()
  let credentialsAvailable=true
  const vault=name=>({getPassword:async()=>secrets.get(name),setPassword:async v=>secrets.set(name,v),deletePassword:async()=>{
    if (!credentialsAvailable) throw new Error('Credential store unavailable')
    return secrets.delete(name)
  }})
  const args={mode:'secure',port,guardPort:0,key:'local-admin'}
  const config={mode:'secure',generation,platformWorkspace:'Trial',port:ingress,readyPort:1}
  const service=await start(args,config,vault,()=>{})
  t.after(()=>service.close())
  const bearer=secrets.get('secure-'+generation)
  assert.match(bearer,/^[a-f0-9]{64}$/)
  const send=()=>fetch('http://127.0.0.1:'+ingress+'/mcp',{method:'POST',headers:{authorization:'Bearer '+bearer,'content-type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'events/subscribe',params:{_schedulerGrant:'forged'}})})
  assert.equal((await send()).status,200)
  assert.match(grant,/^[a-f0-9]{64}$/)
  await service.close()
  await assert.rejects(send())
  const blocker=createServer((req,res)=>res.writeHead(418).end())
  await new Promise(resolve=>blocker.listen(ingress,'127.0.0.1',resolve))
  t.after(()=>blocker.close())
  const failures=[]
  await assert.rejects(start(args,config,vault,status=>failures.push(status)),{code:'EADDRINUSE'})
  assert.deepEqual(failures,['port_in_use'])
  await assert.rejects(()=>cleanupRevocation(args,config,vault),/Core did not confirm/)
  assert.equal(revoked,undefined)
  assert.equal(secrets.get('grant-'+generation),grant)
  coreReady=true
  credentialsAvailable=false
  await assert.rejects(cleanupRevocation(args,config,vault),/Credential store unavailable/)
  assert.equal(revoked,grant)
  assert.equal(secrets.get('grant-'+generation),grant)
  credentialsAvailable=true
  await cleanupRevocation(args,config,vault)
  assert.equal(secrets.size,0)
  await cleanupRevocation(args,config,vault)
  assert.equal((await send()).status,418)
})

for (const idle of [false,true]) test(idle ? 'MCP renews idle OAuth access but refresh and delivery do not' :
  'default OAuth access survives inactivity until explicit revocation',async t=>{
  const {createServer}=await import('node:http')
  const directory=await mkdtemp(join(tmpdir(),'managed-'))
  const entries=new Map()
  const vault=name=>({getPassword:async()=>entries.get(name),setPassword:async v=>entries.set(name,v),deletePassword:async()=>entries.delete(name)})
  const origin='https://scheduler.example'
  const reports=[]
  let base,service,grant,registered=0,reads=0,cleanupAvailable=false,retired
  const core=createServer(async(req,res)=>{
    assert.equal(req.headers.authorization,'Bearer local-core')
    if (req.url==='/revoke-grant') {
      if (!cleanupAvailable) return res.writeHead(503).end()
      let body=''
      for await (const chunk of req) body+=chunk
      retired=JSON.parse(body).grant
      return res.end('{"revoked":true}')
    }
    if(req.url==='/mcp') {
      let body=''
      for await (const chunk of req) body+=chunk
      const message=JSON.parse(body)
      if (message.method === "tools/call") assert.equal(message.params._schedulerGrant,JSON.parse(await readFile(join(directory,"oauth-grant.json"),"utf8")).grant)
      if (message.method==='events/subscribe') grant=message.params._schedulerGrant
      else reads++
    }
    res.end(JSON.stringify({result:{isError:false,content:[{text:'[]'}]}}))
  })
  await new Promise(resolve=>core.listen(0,'127.0.0.1',resolve))
  t.after(async()=>{await service?.close(); core.close(); await rm(directory,{recursive:true,force:true})})
  const create=({store})=>({tunnel:{
    ensure:async()=>{
      const saved=await store.load()
      if(saved) return saved
      registered++
      const identity={hostname:'scheduler.example',certificateExpiry:new Date(Date.now()+60000)}
      await store.save('default',identity)
      return identity
    },
    connect:async({routes})=>{
      base='http://'+routes['@']
      const {promise,resolve}=Promise.withResolvers()
      return {closed:promise,close:async()=>resolve()}
    }
  }})
  const reserve=createServer()
  await new Promise(resolve=>reserve.listen(0,'127.0.0.1',resolve))
  const guardPort=reserve.address().port
  await new Promise(resolve=>reserve.close(resolve))
  const launch=(generationOverride=generation)=>start({directory,mode:'open',key:'local-core',guardPort,port:core.address().port},{generation:generationOverride},vault,s=>reports.push(s),create)
  service=await launch()
  const json=(path,data,headers={})=>fetch(base+path,{method:'POST',headers:{'content-type':'application/json',...headers},body:JSON.stringify(data)})
  const read=token=>json('/mcp',{jsonrpc:'2.0',method:'tools/call',id:1,params:{name:'list_sessions'}},{authorization:'Bearer '+token})
  assert.equal((await read('invalid')).status,401)
  assert.equal(reads,0)
  const redirect_uri='https://chatgpt.com/connector_platform_oauth_redirect'
  const {client_id}=await (await json('/oauth/register',{redirect_uris:[redirect_uri]})).json()
  const params={client_id,redirect_uri,resource:origin+'/mcp'}
  const page=await fetch(base+'/oauth/authorize?'+new URLSearchParams({...params,response_type:'code',code_challenge_method:'S256',code_challenge:'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM'}))
  const handle=reports.at(-1).split(' ')[1]
  assert.equal(await service.approve(handle,'auto',idle),true)
  const redirect=await fetch(base+'/oauth/authorize',{method:'POST',redirect:'manual',headers:{origin,cookie:page.headers.get('set-cookie').split(';')[0]},body:new URLSearchParams({handle})})
  const code=new URL(redirect.headers.get('location')).searchParams.get('code')
  const {access_token,refresh_token}=await (await fetch(base+'/oauth/token',{method:'POST',body:new URLSearchParams({...params,grant_type:'authorization_code',code,code_verifier:'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk'})})).json()
  assert.equal(reports.at(-1),'authorized')
  assert.equal(JSON.parse(await readFile(join(directory,'oauth-grant.json'),'utf8')).runtimeModeCeiling,'auto')
  assert.equal((await read(access_token)).status,200)
  assert.equal(reports.at(-1),'read_verified')
  await service.close()
  service=await launch()
  assert.equal(registered,1)
  assert.equal((await read(access_token)).status,200)
  assert.equal((await json('/mcp',{jsonrpc:'2.0',method:'events/subscribe',id:2},{authorization:'Bearer '+access_token})).status,200)
  const permit=()=>fetch('http://127.0.0.1:'+guardPort+'/permit',{method:'POST',body:JSON.stringify({grant})})
  assert.equal((await permit()).status,200)
  const refresh=async token=>{
    const response=await fetch(base+'/oauth/token',{method:'POST',body:new URLSearchParams({client_id,grant_type:'refresh_token',refresh_token:token})})
    assert.equal(response.status,200)
    return response.json()
  }
  const current=Date.now()
  t.mock.timers.enable({apis:['Date'],now:current})
  const deadline=async()=>JSON.parse(await readFile(join(directory,'oauth-grant.json'),'utf8')).expiresAt
  const initial=await deadline()
  t.mock.timers.setTime(current+29*86400000)
  const first=await refresh(refresh_token)
  assert.equal(await deadline(),initial)
  assert.equal((await read(first.access_token)).status,200)
  assert.equal(reports.includes('deadline_changed'),idle)
  assert.equal(await deadline(),idle ? Math.floor(current/1000)+59*86400 : null)
  t.mock.timers.setTime(current+59*86400000-10000)
  const second=await refresh(first.refresh_token)
  assert.equal((await permit()).status,200,'delivery continues without another MCP call')
  assert.equal(second.expires_in,3600)
  t.mock.timers.setTime(current+59*86400000+1000)
  assert.equal((await read(second.access_token)).status,idle ? 401 : 200)
  assert.equal(reports.includes('revoked'),idle)
  assert.equal((await permit()).status,idle ? 403 : 200)
  assert.equal((await fetch(base+'/oauth/revoke',{method:'POST',body:new URLSearchParams({client_id,token:second.refresh_token})})).status,200)
  assert.equal((await permit()).status,403,'revoked grant cannot deliver')
  await service.close()
  cleanupAvailable=true
  service=await launch()
  assert.equal(retired,grant,'restart finishes interrupted expiry cleanup')
  assert.equal((await read(access_token)).status,401)
  assert.equal(reads,idle ? 3 : 4)
  await service.close()
  assert.ok([...entries.keys()].some(name=>name.startsWith('issuer-')))
  await cleanupRevocation({directory,port:core.address().port,key:'local-core'},{mode:'open',generation},vault)
  assert.ok(![...entries.keys()].some(name=>name.startsWith('issuer-')))
  assert.ok(entries.has('identity'),'preserve the OpenTunnel hostname identity')
  await assert.rejects(read(access_token))
  service=await launch('b'.repeat(32))
  assert.equal((await read(second.access_token)).status,401)
  assert.equal((await permit()).status,403)
  const after=await fetch(base+'/oauth/token',{method:'POST',body:new URLSearchParams({client_id,grant_type:'refresh_token',refresh_token:second.refresh_token})})
  assert.equal(after.status,400)
  const begin=client=>fetch(base+'/oauth/authorize?'+new URLSearchParams({...params,client_id:client,response_type:'code',code_challenge_method:'S256',code_challenge:'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM'}))
  assert.equal((await begin('x'.repeat(43))).status,400)
  assert.equal((await begin(client_id)).status,200,'ChatGPT reuses its public registration after desktop revocation')
  assert.match(reports.at(-1),/^consent /)
  assert.equal((await (await json('/oauth/register',{redirect_uris:[redirect_uri]})).json()).client_id,client_id)
  assert.equal((await read(second.access_token)).status,401)
})

test('Secure renews only on authenticated MCP and retires the grant after idle restart', async t=>{
  const {createServer}=await import('node:http')
  const directory=await mkdtemp(join(tmpdir(),'idle-'))
  const secrets=new Map()
  const vault=name=>({getPassword:async()=>secrets.get(name),setPassword:async v=>secrets.set(name,v),deletePassword:async()=>secrets.delete(name)})
  const reports=[]
  let retired, service
  const core=createServer(async(req,res)=>{
    let body=''
    for await (const chunk of req) body+=chunk
    if (req.url==='/revoke-grant') retired=JSON.parse(body).grant
    res.end('{"revoked":true,"result":{}}')
  })
  const listen=s=>new Promise(resolve=>s.listen(0,'127.0.0.1',()=>resolve(s.address().port)))
  const port=await listen(core)
  t.after(async()=>{service?.close();core.close();await rm(directory,{recursive:true,force:true})})
  const reserve=createServer()
  const ingress=await listen(reserve)
  await new Promise(resolve=>reserve.close(resolve))
  const launch=()=>start({directory,mode:'secure',port,guardPort:0,key:'local-admin'},
    {generation,platformWorkspace:'Trial',port:ingress,readyPort:1,idleExpiry:true,runtimeModeCeiling:'auto'},vault,s=>reports.push(s))
  const current=Date.now()
  t.mock.timers.enable({apis:['Date'],now:current})
  service=await launch()
  const bearer=secrets.get('secure-'+generation)
  const send=token=>fetch('http://127.0.0.1:'+ingress+'/mcp',{method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list'})})
  t.mock.timers.setTime(current+20*86400000)
  assert.equal((await send(bearer)).status,200)
  const grant=secrets.get('grant-'+generation)
  assert.ok(grant)
  service.close()
  t.mock.timers.setTime(current+40*86400000)
  service=await launch()
  assert.equal((await send('invalid')).status,401)
  t.mock.timers.setTime(current+51*86400000)
  assert.equal((await send(bearer)).status,401)
  assert.equal(retired,grant)
  assert.ok(reports.includes('revoked'))
  service.close()
  service=await launch()
  assert.equal((await send(bearer)).status,401)
})

test('expiry retries publication before reporting revocation', async t => {
  const {createIssuer} = await import('./issuer.js')
  const now = Date.now()
  const grant = {id:'test', expires:Math.floor(now/1000)+60}
  const reports = []
  let attempts = 0
  const issuer = await createIssuer({
    config:{resource:'https://example.org/mcp', generation},
    vault:()=>({
      getPassword:async()=>JSON.stringify({version:1,grant}),
      setPassword:async()=>{}
    }),
    publishGrant:async value=>{
      if (!value && ++attempts === 1) throw Error('offline')
    },
    report:event=>reports.push(event)
  })
  const clock = t.mock.timers
  clock.enable({apis:['Date'],now:now+61000})
  try {
    await assert.rejects(issuer.expire(), /offline/)
    assert.deepEqual(reports,[])
    await issuer.expire()
    assert.deepEqual(reports,['revoked'])
    assert.equal(attempts,2)
  } finally {
    clock.reset()
  }
})

test('managed startup reports a locked credential store before opening ingress', async()=>{
  const reports=[]
  const vault=()=>({getPassword:async()=>{ throw Error('locked') }})
  const config={generation,platformWorkspace:'Trial',port:49211,readyPort:49212}
  await assert.rejects(start({mode:'secure'},config,vault,status=>reports.push(status)))
  assert.deepEqual(reports,['credential_required'])
})

test('OpenTunnel with a saved profile but no key reports missing credentials',async t=>{
  const directory=await mkdtemp(join(tmpdir(),'connection-'))
  t.after(()=>rm(directory,{recursive:true,force:true}))
  await writeFile(join(directory,'tunnel.enc'),'saved')
  const reports=[]
  const vault=()=>({getPassword:async()=>null})
  await assert.rejects(start({mode:'open',directory},{generation},vault,status=>reports.push(status)))
  assert.deepEqual(reports,['credential_required'])
})
