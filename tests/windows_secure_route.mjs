// Run from an isolated Windows install. Uses a disposable entry in Windows Credential Manager.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createHash, randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { mkdtemp, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

if (process.platform !== 'win32') throw Error('Requires Windows')
const {AsyncEntry} = createRequire(resolve('transport/main.js'))('@napi-rs/keyring')
const directory = await mkdtemp(join(tmpdir(),'rune-secure-test-'))
const profile = createHash('sha256').update(directory).digest('hex')
const entry = new AsyncEntry('Session Scheduler',profile+'-secure')
const bearer = randomBytes(32).toString('hex')
const ready = createServer((req,res)=>res.writeHead(req.url==='/readyz'?200:404).end()).listen(0,'127.0.0.1')
await once(ready,'listening')
const reservation = createServer().listen(0,'127.0.0.1')
await once(reservation,'listening')
const port = reservation.address().port
await new Promise(resolve=>reservation.close(resolve))
await writeFile(join(directory,'connection.json'),JSON.stringify({secure:{port,readyPort:ready.address().port}}))
await writeFile(join(directory,'route'),'secure')
const env = {...process.env,SCHEDULER_DESKTOP_PROFILE:directory}
const call = (token, path='/mcp', method='tools/list')=>fetch('http://127.0.0.1:'+port+path,{
  method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},
  body:JSON.stringify({jsonrpc:'2.0',method,id:1,params:{}}),signal:AbortSignal.timeout(3000)
})
let child
assert.equal(await entry.getPassword(),null)
await entry.setPassword(bearer)
try {
  for (let run=0;run<2;run++) {
    child=spawn(resolve('scheduler-desktop.exe'),[],{env,windowsHide:true,stdio:'ignore'})
    const deadline=Date.now()+20000
    while (true) {
      try {
        assert.equal((await call('wrong')).status,401)
        break
      } catch (error) {
        if (error.code==='ERR_ASSERTION' || Date.now()>deadline || child.exitCode!==null) throw error
        await delay(200)
      }
    }
    assert.equal((await call(bearer,'/sessions')).status,404)
    const tools=await (await call(bearer)).json()
    assert.ok(tools.result.tools.some(tool=>tool.name==='delegate'))
    const events=await (await call(bearer,'/mcp','events/list')).json()
    assert.ok(events.result.events.some(event=>event.name==='turn.completed'))
    const closed=once(child,'exit')
    child.kill()
    await closed
    await delay(1200)
    await assert.rejects(call(bearer))
    console.log('PASS: isolated secure route, rejected bearer, tools/list, events/list and shutdown')
  }
} finally {
  child?.kill()
  ready.close()
  await entry.deleteCredential()
}
