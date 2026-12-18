// Run from an isolated Windows install. Uses a disposable entry in Windows Credential Manager.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createHash, randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join, resolve, toNamespacedPath } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

if (process.platform !== 'win32') throw Error('Requires Windows')
const {AsyncEntry} = createRequire(resolve('transport/main.js'))('@napi-rs/keyring')
const directory = await mkdtemp(join(tmpdir(),'rune-secure-test-'))
const profile = createHash('sha256').update(directory).digest('hex')
const entry = new AsyncEntry('Session Scheduler',profile+'-secure')
const bearer = randomBytes(32).toString('hex')
let readyStatus = 200
const ready = createServer((req,res)=>res.writeHead(req.url==='/readyz'?readyStatus:404).end()).listen(0,'127.0.0.1')
await once(ready,'listening')
const reservation = createServer().listen(0,'127.0.0.1')
await once(reservation,'listening')
const port = reservation.address().port
await new Promise(resolve=>reservation.close(resolve))
await writeFile(join(directory,'connection.json'),JSON.stringify({secure:{port,readyPort:ready.address().port}}))

const env = {...process.env,SCHEDULER_DESKTOP_PROFILE:directory}
const fixture = process.argv.indexOf('--fixture')
if (fixture !== -1) {
  env.SCHEDULER_DESKTOP_ACP_COMMAND = resolve(process.argv[fixture+1])
  assert.ok(env.SCHEDULER_DESKTOP_ACP_COMMAND.endsWith('\\acp_fixture_windows.exe'))
  env.USERPROFILE = env.HOME = env.CODEX_HOME = directory
  for (const key of Object.keys(env)) {
    if (key.toUpperCase()==='PATH') env[key]=join(process.env.SystemRoot,'System32')
  }
}
const call = (token, path='/mcp', method='tools/list', params={})=>fetch('http://127.0.0.1:'+port+path,{
  method:'POST',headers:{authorization:'Bearer '+token,'content-type':'application/json'},
  body:JSON.stringify({jsonrpc:'2.0',method,id:1,params}),signal:AbortSignal.timeout(3000)
})
async function tool(name,args={}) {
  const response = await call(bearer,'/mcp','tools/call',{name,arguments:args})
  assert.equal(response.status,200)
  const {result} = await response.json()
  assert.equal(result?.isError,false,name)
  return JSON.parse(result.content[0].text)
}

async function archiveTrial() {
  assert.deepEqual(await tool('list_sessions'),[])
  const workspace = join(directory,'Orchard')
  await mkdir(workspace)
  const prompt = 'Remember blue plum'
  const request = await tool('delegate',{workspace,prompt})
  assert.equal(request.status,'approval_required')
  assert.equal(request.workspace,toNamespacedPath(workspace))
  const ids = await tool('approve_workspace',{attempt_id:request.attempt_id})
  assert.ok(ids.session_id && ids.turn_id)
  const deadline = Date.now()+15000
  while (true) {
    const row = await tool('inspect_session',{session_id:ids.session_id})
    if (row.status==='completed') {
      assert.equal(row.turn_id,ids.turn_id)
      assert.equal(row.stop_reason,'end_turn')
      assert.deepEqual(row.history,[{role:'user',text:prompt},{role:'agent',text:'Remembered.'}])
      await tool('archive_session',{session_id:ids.session_id})
      return row
    }
    assert.ok(Date.now()<deadline,'Fixture did not complete')
    await delay(100)
  }
}

let child, before
assert.equal(await entry.getPassword(),null)
await entry.setPassword(bearer)
try {
  if (process.argv.includes('--doctor')) {
    async function doctor(name, actions) {
      const script = join(directory,name+'-actions.json')
      const tree = join(directory,name+'.json')
      await writeFile(script,JSON.stringify([...actions,{type:'click',key:'refresh',t:3.0}]))
      child=spawn(resolve('scheduler-desktop.exe'),[
        '--realtime','--scene','doctor','--script',script,'--tree',tree,'--snap',join(directory,name+'.png')
      ],{env,windowsHide:true,timeout:30000})
      assert.equal((await once(child,'exit'))[0],0)
      assert.equal(await readFile(join(directory,'route'),'utf8'),'secure')
      return readFile(tree,'utf8')
    }
    readyStatus = 503
    const offline = await doctor('disconnected',[{type:'click',key:'secure',t:0.1}])
    assert.ok(offline.includes('Túnel · Revisa la conexión del túnel'))
    assert.ok(offline.includes('MCP · Pendiente'))
    assert.ok(!offline.includes('Solicitud MCP autorizada'))
    console.log('PASS: Doctor reports disconnected Secure tunnel and pending access on 503',directory)

    readyStatus = 200
    ready.once('request', async () => {
      assert.equal((await call('wrong')).status,401)
    })
    const view = await doctor('doctor',[{type:'click',key:'open',t:0.5}])
    assert.match(view, /connection\.json.*open.*issuer HTTPS.*clientId.*subject.*introspectionClient/)
    assert.ok(view.includes('Túnel · Enlazado'))
    assert.ok(view.includes('Acceso rechazado · revisa el bearer de Secure MCP Tunnel'))
    assert.ok(view.includes('Suscripción · Pendiente'))
    assert.ok(view.includes('Entrega en Dot pendiente de comprobar'))
    console.log('PASS: Doctor keeps Secure when OpenTunnel is missing',directory)
  } else {
    await writeFile(join(directory,'route'),'secure')
  }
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
    if (fixture !== -1) {
      if (!run) before = await archiveTrial()
      else {
        const restored = await tool('inspect_session',{session_id:before.session_id})
        assert.equal(restored.archived,true)
        assert.equal(restored.turn_id,before.turn_id)
        assert.equal(restored.stop_reason,before.stop_reason)
        for (const key of ['session_id','workspace','agent','status','acp_session_id']) {
          assert.equal(restored[key],before[key],key)
        }
        // The HTTP registry persists metadata, not the in-memory transcript.
        assert.deepEqual(restored.history,[])
        assert.equal(restored.result,'')
        assert.deepEqual(await tool('list_sessions'),[])
      }
    }
    const closed=once(child,'exit')
    child.kill()
    await closed
    await delay(1200)
    await assert.rejects(call(bearer))
    console.log('PASS: isolated secure route, rejected bearer, tools/list, events/list and shutdown')
  }
  if (before) {
    const tree = join(directory,'history.json')
    child=spawn(resolve('scheduler-desktop.exe'),[
      '--scene','history','--tree',tree,'--snap',join(directory,'history.png')
    ],{env,windowsHide:true,timeout:30000})
    assert.equal((await once(child,'exit'))[0],0)
    const view=await readFile(tree,'utf8')
    assert.doesNotMatch(view,/Remember blue plum|Remembered\./)
    for (const label of ['Historial','Orchard','Archivada',before.session_id,'completed','end_turn']) {
      assert.ok(view.includes(label),'Missing archived trial metadata')
    }
    console.log('PASS: restored authenticated route and archived trial history',directory)
  }
} finally {
  child?.kill()
  ready.close()
  await entry.deleteCredential()
}
