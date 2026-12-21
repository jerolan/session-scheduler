// Opt-in check with an installed, authorized ACP agent. No Dot or tunnel.
import {writeRegistry} from './private_registry.mjs'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {createHash, randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdtemp, mkdir, writeFile, rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import {tmpdir} from 'node:os'
import {join, isAbsolute} from 'node:path'
import {setTimeout as pause} from 'node:timers/promises'

const [binary, flag, executable, ...args] = process.argv.slice(2)
assert.ok(flag === '--authorized' && isAbsolute(binary) && isAbsolute(executable))
const digest = id => createHash('sha256').update(id).digest('hex').slice(0,16)
const root = await mkdtemp(join(tmpdir(), 'scheduler-acp-'))
const workspace = join(root, 'empty')
const token = randomUUID()
let core
try {
  await mkdir(workspace)
  const access = join(root, 'environment.json')
  await writeFile(access, JSON.stringify({runtimeModeCeiling:'supervised'}))
  const socket = createServer().listen(0, '127.0.0.1')
  await once(socket,'listening')
  const {port} = socket.address()
  await new Promise(resolve => socket.close(resolve))
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    !/^(SESSION_SCHEDULER_|SCHEDULER_DESKTOP_|CONTROL_PLANE_|OPENAI_ADMIN_KEY)/i.test(key)))
  core = spawn(binary, [], {cwd:root, windowsHide:true, stdio:['pipe','ignore','inherit'], env:{...env,
    SESSION_SCHEDULER_ACCOUNT:'acp-trial', SESSION_SCHEDULER_STATE_DIR:join(root,'state'),
    SESSION_SCHEDULER_ENVIRONMENT_FILE:access, SESSION_SCHEDULER_BEARER_TOKEN:token,
    SESSION_SCHEDULER_HTTP_PORT:String(port), SESSION_SCHEDULER_PARENT_PIPE:'1',
    SESSION_SCHEDULER_LOCAL_ACP:JSON.stringify({executable,args})}})
  async function rpc(method, params) {
    const r = await fetch(`http://127.0.0.1:${port}/mcp`, {method:'POST',redirect:'error',
      headers:{authorization:`Bearer ${token}`,'content-type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method,params}),signal:AbortSignal.timeout(20000)})
    assert.equal(r.status, 200)
    return (await r.json()).result
  }
  async function call(name, values) {
    const response = await rpc('tools/call',{name, arguments:values})
    const value = JSON.parse(response.content[0].text)
    if (response.isError) throw Error(`${name}: ${value.status ?? 'rejected'}`)
    return value
  }
  for (let n=0; ; n++) {
    assert.equal(core.exitCode, null)
    if (await rpc('ping',{}).catch(()=>null)) break
    if (n>=50) throw Error('Scheduler unavailable')
    await pause(100)
  }
  await writeRegistry(join(root,'state','workspaces.json'),[{name:'Trial',path:workspace}])
  const provider = (await call('list_providers',{})).find(p=>p.agent==='acp')
  assert.ok(provider?.configured)
  assert.deepEqual(await call('list_sessions',{}),[])
  const code = randomUUID().slice(0,8)
  const model = process.env.TRIAL_MODEL
  const prompts = [`Remember ${code}. Reply only READY. Do not use tools.`,
                   'Reply only with the code I asked you to remember. Do not use tools.']
  if (model) prompts.push('Repeat the same code alone. Do not use tools.')
  let previous
  for (const [index, prompt] of prompts.entries()) {
    const options = index===1 && model ? {model} : undefined
    if (options) {
      assert.ok(previous.capabilities.change_model && previous.models.includes(model))
      assert.ok(previous.effective_options.model && previous.effective_options.model !== model)
    }
    const ids = previous ? await call('follow_up',{runtimeMode:'supervised',session_id:previous.session_id,prompt,options,request_id:randomUUID()})
      : await call('delegate',{runtimeMode:'supervised',agent:'acp',workspace,prompt,request_id:randomUUID()})
    const deadline = Date.now()+310000
    let row
    do {
      row = await call('inspect_session',{session_id:ids.session_id})
      if (!['running','completion_pending'].includes(row.status)) break
      await pause(500)
    } while (Date.now()<deadline)
    assert.equal(row.turn_id,ids.turn_id)
    console.log(JSON.stringify({session:digest(row.session_id),native:digest(row.native_session_id),
      turn:digest(row.turn_id),version:row.version,protocol:row.protocol_version,status:row.status,
      reason:row.stop_reason ?? row.unavailable_reason,capabilities:row.capabilities,
      modelKnown:Boolean(row.effective_options.model),requested:Boolean(options),matchesTarget:model ? row.effective_options.model===model : undefined,messages:row.messages.length}))
    assert.equal(row.status,'completed')
    assert.equal(row.stop_reason,'end_turn')
    if (previous) {
      assert.ok(row.native_session_id===previous.native_session_id && row.session_id===previous.session_id)
      assert.notEqual(row.turn_id,previous.turn_id)
      assert.ok(row.result.trim()===code,'agent did not recall the code')
      assert.equal(row.messages.length,2*(index+1))
      if (model) assert.ok(row.effective_options.model===model,'model not retained')
    } else assert.ok(row.result.trim()==='READY','unexpected first response')
    previous=row
  }
} finally {
  if (core?.pid && core.exitCode===null) {
    const done=once(core,'exit')
    core.stdin.end()
    const timer=setTimeout(()=>core.kill(),5000)
    try { await done } finally { clearTimeout(timer) }
  }
  await rm(root,{recursive:true,force:true,maxRetries:5})
}
