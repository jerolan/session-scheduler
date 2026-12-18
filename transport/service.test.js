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
