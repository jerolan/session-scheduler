// Run with the packaged Node. Never inherit Desktop, provider, login or adapter settings.
import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { mkdtemp, mkdir, readFile, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { createInterface } from 'node:readline'

const app = resolve(process.argv[2] ?? dirname(process.execPath))
const adapter = join(app, 'adapter')
const entry = join(adapter, 'node_modules/@agentclientprotocol/codex-acp/dist/index.js')
const manifest = JSON.parse(await readFile(join(adapter, 'package.json'), 'utf8'))
const expected = manifest.overrides?.['@agentclientprotocol/codex-acp']?.['@openai/codex']
assert.match(expected ?? '', /^\d+\.\d+\.\d+$/, 'Expected an exact bundled CLI pin')
const cli = createRequire(entry).resolve('@openai/codex/bin/codex.js')
assert.equal(cli, join(adapter, 'node_modules/@openai/codex/bin/codex.js'))
const home = await mkdtemp(join(tmpdir(), 'scheduler-cli-'))
const cwd = join(home, 'workspace')
const temp = join(home,'temp')
const windows = process.platform === 'win32'
const env = {
  HOME:home, USERPROFILE:home, CODEX_HOME:join(home,'codex'), INITIAL_AGENT_MODE:'read-only',
  APPDATA:home, LOCALAPPDATA:home, XDG_CONFIG_HOME:home, XDG_CACHE_HOME:home,
  TMP:temp, TEMP:temp, TMPDIR:temp, PATH:'/usr/bin:/bin',
}
if (windows) {
  env.SystemRoot = process.env.SystemRoot
  env.ComSpec = join(env.SystemRoot,'System32/cmd.exe')
  env.PATH = join(env.SystemRoot,'System32')
}

async function check(exe, args, acp) {
  const child = spawn(exe, args, {cwd, env, windowsHide:true, stdio:['pipe','pipe','ignore'], timeout:30000})
  const exited = once(child, 'exit')
  const lines = createInterface({input:child.stdout})
  const send = (id, method, params) => child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
  const clientInfo = {name:'session-scheduler',version:'0.1.0'}
  try {
    send(1, 'initialize', acp ? {clientInfo,protocolVersion:1,clientCapabilities:{}} : {clientInfo})
    for await (const line of lines) {
      const {id,result,error} = JSON.parse(line)
      if (id === 1) {
        assert.equal(error, undefined)
        if (acp) {
          assert.equal(result.protocolVersion, 1)
          assert.equal(result.agentInfo.version, manifest.dependencies['@agentclientprotocol/codex-acp'])
          assert.equal(result.agentCapabilities.loadSession, true)
          assert.ok(result.agentCapabilities.sessionCapabilities.list)
          send(2, 'session/new', {cwd,mcpServers:[]})
        } else {
          assert.ok(result.userAgent.includes('/'+expected+' '))
          send(undefined, 'initialized', {})
          send(2, 'thread/start', {cwd,ephemeral:true})
        }
      } else if (id === 2) {
        if (acp) assert.equal(error?.code, -32000, 'Expected authentication required')
        else assert.equal(result?.modelProvider, 'openai')
        return
      }
    }
    assert.fail('No setup response from '+(acp ? 'ACP' : 'Codex'))
  } finally {
    child.stdin.end()
    const [code] = await exited
    assert.equal(code, 0, 'Expected a clean shutdown')
  }
}

try {
  await mkdir(cwd)
  await mkdir(temp)
  await mkdir(env.CODEX_HOME)
  const version = execFileSync(process.execPath,[cli,'--version'],{cwd,env,windowsHide:true,encoding:'utf8'})
  assert.equal(version.trim(), 'codex-cli '+expected)
  await check(process.execPath, [cli,'app-server'], false)
  if (windows) await check(env.ComSpec, ['/d','/c',join(app,'codex-acp.cmd')], true)
  else await check(process.execPath, [entry], true)
  console.log('PASS:',version.trim(),'provider=openai, ACP v1, authentication required, no prompt')
} finally {
  await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
