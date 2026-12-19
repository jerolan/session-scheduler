import test from 'node:test'
import assert from 'node:assert/strict'
import {mkdtemp,rm,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {tmpdir} from 'node:os'
import {start} from './service.js'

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

test('managed Secure route binds its grant to the private core and withdraws it on operator revocation', async t=>{
  const {createServer}=await import('node:http')
  const server=createServer(async(req,res)=>{
    let body=''
    for await (const chunk of req) body+=chunk
    assert.equal(req.headers.authorization,'Bearer local-admin')
    if (req.url==='/revoke-grant') {
      revoked=JSON.parse(body).grant
      return res.end('{}')
    }
    const message=JSON.parse(body)
    grant=message.params._schedulerGrant
    res.end(JSON.stringify({result:{id:'subscription'}}))
  })
  let grant,revoked
  const listen=s=>new Promise(resolve=>s.listen(0,'127.0.0.1',()=>resolve(s.address().port)))
  const port=await listen(server)
  t.after(()=>server.close())
  const reserve=createServer()
  const ingress=await listen(reserve)
  await new Promise(resolve=>reserve.close(resolve))
  const secrets=new Map()
  const vault=name=>({getPassword:async()=>secrets.get(name),setPassword:async v=>secrets.set(name,v),deletePassword:async()=>secrets.delete(name)})
  const service=await start({mode:'secure',port,guardPort:0,key:'local-admin'},
    {generation,platformWorkspace:'Trial',port:ingress,readyPort:1},vault,()=>{})
  t.after(()=>service.close())
  const bearer=secrets.get('secure-'+generation)
  assert.match(bearer,/^[a-f0-9]{64}$/)
  const send=()=>fetch('http://127.0.0.1:'+ingress+'/mcp',{method:'POST',headers:{authorization:'Bearer '+bearer,'content-type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'events/subscribe',params:{_schedulerGrant:'forged'}})})
  assert.equal((await send()).status,200)
  assert.match(grant,/^[a-f0-9]{64}$/)
  await service.revoke()
  assert.equal(revoked,grant)
  assert.equal(secrets.size,0)
  await assert.rejects(send())
})

test('managed OpenTunnel forwards only after PKCE and private approval; the same login survives reopening',async t=>{
  const {createServer}=await import('node:http')
  const directory=await mkdtemp(join(tmpdir(),'managed-'))
  const entries=new Map()
  const vault=name=>({getPassword:async()=>entries.get(name),setPassword:async v=>entries.set(name,v),deletePassword:async()=>entries.delete(name)})
  const origin='https://scheduler.example'
  const reports=[]
  let base,service,registered=0,reads=0
  const core=createServer((req,res)=>{
    assert.equal(req.headers.authorization,'Bearer local-core')
    if(req.url==='/mcp') reads++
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
  const launch=()=>start({directory,mode:'open',key:'local-core',guardPort:0,port:core.address().port},{generation},vault,s=>reports.push(s),create)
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
  assert.equal(await service.approve(handle),true)
  const redirect=await fetch(base+'/oauth/authorize',{method:'POST',redirect:'manual',headers:{origin,cookie:page.headers.get('set-cookie').split(';')[0]},body:new URLSearchParams({handle})})
  const code=new URL(redirect.headers.get('location')).searchParams.get('code')
  const {access_token}=await (await fetch(base+'/oauth/token',{method:'POST',body:new URLSearchParams({...params,grant_type:'authorization_code',code,code_verifier:'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk'})})).json()
  assert.equal(reports.at(-1),'authorized')
  assert.equal((await read(access_token)).status,200)
  assert.equal(reports.at(-1),'read_verified')
  await service.close()
  service=await launch()
  assert.equal(registered,1)
  assert.equal((await read(access_token)).status,200)
  await service.revoke()
  await service.close()
  service=await launch()
  assert.equal((await read(access_token)).status,401)
  assert.equal(reads,2)
})
