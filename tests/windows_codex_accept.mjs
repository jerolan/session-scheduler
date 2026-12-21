import {writeRegistry} from './private_registry.mjs'
import { windowsView } from './windows_view.mjs'
// From a disposable Windows install: .\node.exe <path>\windows_codex_accept.mjs --real-codex
// One real billed turn. No approval, subscription, tunnel or delivery to Dot.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { access, mkdtemp, readFile, readdir, writeFile } from 'node:fs/promises'
import { createConnection, createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { basename, join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

function admitted({status, session_id, turn_id}) {
  const uuid = /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/
  assert.ok(uuid.test(session_id) && uuid.test(turn_id))
  return {session_id, turn_id}
}

function completed(row, ids) {
  assert.ok(typeof row.acp_session_id === 'string' && row.acp_session_id.trim().length > 0)
  assert.ok(row.agent === 'codex' && row.status === 'completed' && row.stop_reason === 'end_turn')
  assert.ok(row.session_id === ids.session_id && row.turn_id === ids.turn_id)
}

if (process.platform !== 'win32' || process.argv.length !== 3 || process.argv[2] !== '--real-codex')
  throw Error('Requires Windows and explicit --real-codex')
const env = {}
for (const name of Object.keys(process.env)) {
  if (/^CODEX_PATH$/i.test(name) || /^(SESSION_SCHEDULER|SCHEDULER_DESKTOP)_(ACP|OPENCODE)_COMMAND$/i.test(name))
    throw Error('Remove adapter overrides first')
  if (!/^(SESSION_SCHEDULER_|SCHEDULER_DESKTOP_)/i.test(name)) env[name] = process.env[name]
}
const adapter = resolve('codex-acp.cmd')
const core = resolve('session-scheduler.exe')
const desktop = resolve('scheduler-desktop.exe')
for (const file of [core, desktop, adapter, resolve('node.exe'),
  resolve('adapter/node_modules/@agentclientprotocol/codex-acp/dist/index.js')]) await access(file)
const profile = await mkdtemp(join(tmpdir(), 'rune-codex-'))
env.SCHEDULER_DESKTOP_PROFILE = profile
const state = join(profile, 'state')
const workspace = await mkdtemp(join(profile, 'Orchard-'))
assert.ok(!workspace.includes(';'))
console.log('Trial profile', profile)
let stage = 'startup'

async function withCore(action) {
  const reservation = createServer().listen(0, '127.0.0.1')
  await once(reservation, 'listening')
  const port = reservation.address().port
  await new Promise(done => reservation.close(done))
  const token = randomBytes(32).toString('hex')
  const child = spawn(core, [], {
    env: {...env,
      SESSION_SCHEDULER_ACCOUNT: 'desktop',
      SESSION_SCHEDULER_PARENT_PIPE: '1',
      SESSION_SCHEDULER_HTTP_PORT: String(port),
      SESSION_SCHEDULER_BEARER_TOKEN: token,
      SESSION_SCHEDULER_STATE_DIR: state,
      SESSION_SCHEDULER_RUNTIME_MODE_CEILING: 'supervised',
      SESSION_SCHEDULER_ACP_COMMAND: adapter
    },
    windowsHide: true, stdio: ['pipe', 'ignore', 'ignore'], timeout: 150000
  })
  const exited = once(child, 'exit')
  child.stdin.on('error', () => {})
  const call = (key, method, params = {}) => fetch('http://127.0.0.1:' + port + '/mcp', {
    method: 'POST', redirect: 'error', signal: AbortSignal.timeout(3000),
    headers: {authorization: 'Bearer ' + key, 'content-type': 'application/json'},
    body: JSON.stringify({jsonrpc: '2.0', id: 1, method, params})
  })
  async function tool(name, args = {}) {
    const response = await call(token, 'tools/call', {name, arguments: args})
    const {result} = await response.json()
    assert.ok(response.ok && result?.isError === false)
    return JSON.parse(result.content[0].text)
  }
  try {
    await once(child, 'spawn')
    const deadline = Date.now() + 10000
    while (true) {
      const probe = await call('wrong', 'events/list').catch(() => null)
      if (probe) {
        assert.equal(probe.status, 401)
        break
      }
      assert.ok(Date.now() < deadline && child.exitCode === null)
      await delay(150)
    }
    const {result} = await (await call(token, 'events/list')).json()
    assert.ok(result.events.some(event => event.name === 'turn.completed'))
    await writeRegistry(join(state,'workspaces.json'), [{name:'Orchard',path:workspace}])
    return await action(tool)
  } finally {
    child.stdin.end()
    const timer = setTimeout(() => child.kill(), 5000)
    try {
      assert.equal((await exited)[0], 0)
    } finally {
      clearTimeout(timer)
    }
    // A pooled HTTP socket can reset on shutdown. Verify the listener with a new connection.
    const probe = createConnection({host:'127.0.0.1', port})
    try {
      await assert.rejects(once(probe, 'connect', {signal:AbortSignal.timeout(3000)}), {code:'ECONNREFUSED'})
    } finally {
      probe.destroy()
    }
  }
}

async function run() {
  const {ids, nativeId, exactResponse} = await withCore(async tool => {
    stage = 'isolation'
    assert.equal((await tool('list_sessions')).length, 0)
    assert.equal((await readdir(workspace)).length, 0)
    stage = 'delegate'
    const prompt = 'Respond exactly RUNE_OK. Do not use tools, files, or commands.'
    const ids = admitted(await tool('delegate', {runtimeMode:'supervised',agent: 'codex', workspace, prompt}))
    await writeFile(join(profile, 'evidence.json'), JSON.stringify({...ids, status: 'accepted'}))
    const deadline = Date.now() + 120000
    stage = 'waiting for completion'
    while (Date.now() < deadline) {
      const row = await tool('inspect_session', {session_id: ids.session_id})
      if (!['running', 'completion_pending', 'recovering'].includes(row.status)) {
        stage = row.status === 'failed' ? 'Codex turn failed' : 'completion contract'
        completed(row, ids)
        const exactResponse = typeof row.result === 'string' && row.result.trim() === 'RUNE_OK'
        stage = 'checkpoint'
        await writeFile(join(profile, 'evidence.json'), JSON.stringify({
          ...ids, status: 'completed', stop_reason: 'end_turn', exactResponse, restored: false
        }))
        stage = 'shutdown'
        return {ids, nativeId: row.acp_session_id, exactResponse}
      }
      await delay(500)
    }
    throw Error('timeout')
  })
  stage = 'Rune history'
  const tree = join(profile, 'history.json')
  const view = await windowsView(desktop, env, tree, 'archived')
  for (const label of ['Mostrar archivadas', basename(workspace), ids.session_id, 'completed', 'end_turn'])
    assert.ok(view.includes(label))
  stage = 'restored turn'
  await withCore(async tool => {
    const row = await tool('inspect_session', {session_id: ids.session_id})
    completed(row, ids)
    assert.ok(row.acp_session_id === nativeId)
    assert.ok(row.history.length === 0 && row.result === '')
  })
  stage = 'no subscription or pending event'
  const files = await readdir(state)
  for (const file of ['pending-events.json', 'event-subscriptions.json']) {
    if (files.includes(file)) assert.equal(JSON.parse(await readFile(join(state, file), 'utf8')).length, 0)
  }
  const evidence = {...ids, status: 'completed', stop_reason: 'end_turn', restored: true, exactResponse,
    catalog: 'turn.completed', pending: 0, subscriptions: 0, dotDelivery: 'not tested'}
  await writeFile(join(profile, 'evidence.json'), JSON.stringify(evidence, null, 2))
  console.log('PASS: restored local Codex turn. No subscription or Dot delivery.')
}

try {
  await run()
} catch (error) {
  console.error('FAIL', stage)
  process.exitCode = 1
}
