// Run from an isolated Windows installation. No OpenTunnel SDK or public network.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash, randomBytes } from 'node:crypto'
import { copyFile, cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

if (process.platform !== 'win32') throw Error('Requires Windows')
const {AsyncEntry} = createRequire(resolve('transport/main.js'))('@napi-rs/keyring')
const root = await mkdtemp(join(tmpdir(),'rune-open-restart-'))
const app = join(root,'app')
const profile = join(root,'profile')
const sdk = join(app,'transport/node_modules/@opentunnel/client')
await mkdir(sdk,{recursive:true})
await mkdir(profile)
for (const file of ['node.exe','session-scheduler.exe','scheduler-desktop.exe',
  'transport/main.js','transport/service.js','transport/profile.js','transport/ingress.js','transport/package.json']) {
  await copyFile(file,join(app,file))
}
const native = 'transport/node_modules/@napi-rs'
await cp(native,join(app,native),{recursive:true})
await writeFile(join(sdk,'package.json'),JSON.stringify({type:'module',main:'index.js'}))
await copyFile(new URL('./windows_open_stub.mjs',import.meta.url),join(sdk,'index.js'))
const open = {issuer:'https://issuer.invalid',subject:'trial',clientId:'trial',introspectionClient:'mock'}
await writeFile(join(profile,'connection.json'),JSON.stringify({open}))
const options = {cwd:app,windowsHide:true,timeout:30000,
  env:{...process.env,SCHEDULER_DESKTOP_PROFILE:profile}}
const account = execFileSync(join(app,'node.exe'),['transport/main.js','--entry','open',profile],options).toString().trim()
const prefix = createHash('sha256').update(profile).digest('hex')
assert.ok(account.startsWith(prefix+'-introspection-'))
const secret = new AsyncEntry('Session Scheduler',account)
const key = new AsyncEntry('Session Scheduler',prefix+'-identity')
for (const entry of [key,secret]) assert.ok(await entry.getPassword()===null)
try {
  await secret.setPassword(randomBytes(32).toString('hex'))
  let url, encrypted
  for (const run of [1,2]) {
    const script = join(root,'actions.json')
    const tree = join(root,run+'.json')
    const actions = [{type:'click',key:'refresh',t:3}]
    if (run===1) actions.unshift({type:'click',key:'open',t:0.1})
    await writeFile(script,JSON.stringify(actions))
    execFileSync(join(app,'scheduler-desktop.exe'),[
      '--realtime','--scene','doctor','--script',script,'--tree',tree,'--snap',join(root,run+'.png')
    ],{...options,stdio:'ignore'})
    assert.equal(await readFile(join(profile,'route'),'utf8'),'open')
    const view = await readFile(tree,'utf8')
    assert.ok(view.includes('Túnel · Enlazado'))
    const address = view.match(/https:\/\/[a-f0-9-]+\.invalid\/mcp/)?.[0]
    assert.ok(address)
    const bytes = await readFile(join(profile,'tunnel.enc'))
    assert.ok(bytes.length>28 && !bytes.includes(new URL(address).hostname))
    if (run===1) {
      url = address
      encrypted = bytes
    } else {
      assert.equal(address,url)
      assert.ok(encrypted.equals(bytes))
    }
  }
  console.log('PASS: Rune restored simulated OpenTunnel address after restart',root)
} finally {
  await Promise.all([secret,key].map(async entry=>{
    if (await entry.getPassword()!==null) await entry.deleteCredential()
  }))
  await rm(app,{recursive:true,maxRetries:5,retryDelay:300})
}
