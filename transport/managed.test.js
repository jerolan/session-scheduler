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
