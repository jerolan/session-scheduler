import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFile, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:https'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { promisify } from 'node:util'

test('installed OpenTunnel preflight checks discovery without sending credentials or creating an identity', async t=>{
  const root = await mkdtemp(join(tmpdir(),'scheduler-preflight-'))
  t.after(()=>rm(root,{recursive:true,force:true}))
  const profile = join(root,'profile')
  await mkdir(profile)
  for (const file of ['main.js','service.js','ingress.js','profile.js','package.json']) {
    await copyFile(new URL(file,import.meta.url),join(root,file))
  }
  async function stub(name,source) {
    const dir = join(root,'node_modules',name)
    await mkdir(dir,{recursive:true})
    await writeFile(join(dir,'index.js'),source)
  }
  await stub('@opentunnel/client',"exports.create = () => { throw Error('unexpected tunnel') }")
  await stub('@napi-rs/keyring',`exports.AsyncEntry = class {
    constructor(service,name) {
      if (service !== 'Session Scheduler' || !name.includes('-introspection-')) throw Error()
    }
    async getPassword() { return process.env.TEST_SECRET }
  }`)
  const cert = join(root,'cert.pem')
  const key = join(root,'key.pem')
  execFileSync('openssl',['req','-x509','-newkey','rsa:2048','-nodes','-days','1','-subj','/CN=localhost',
    '-addext','subjectAltName=IP:127.0.0.1','-keyout',key,'-out',cert],{stdio:'ignore'})
  const requests = []
  const server = createServer({cert:await readFile(cert),key:await readFile(key)},(req,res)=>{
    requests.push([req.method,req.url,req.headers.authorization])
    res.end(JSON.stringify({issuer,authorization_endpoint:issuer+'/authorize',token_endpoint:issuer+'/token',
      introspection_endpoint:issuer+'/check',revocation_endpoint:issuer+'/revoke',response_types_supported:['code'],
      code_challenge_methods_supported:['S256'],grant_types_supported:['authorization_code','refresh_token']}))
  }).listen(0,'127.0.0.1')
  await once(server,'listening')
  t.after(()=>server.close())
  const issuer = 'https://127.0.0.1:'+server.address().port+'/tenant'
  const open = {issuer,subject:'user',clientId:'chatgpt',introspectionClient:'scheduler'}
  await writeFile(join(profile,'connection.json'),JSON.stringify({open}))
  const run = secret=>promisify(execFile)(process.execPath,['main.js','--check-open',profile],{
    cwd:root,timeout:7000,env:{...process.env,NODE_EXTRA_CA_CERTS:cert,TEST_SECRET:secret}
  })
  const {stdout,stderr} = await run('sensitive')
  assert.equal(stdout.trim(),'callback_specific')
  assert.equal(stderr,'')
  const fails = status=>error=>error.code === 1 && error.stdout === '' && error.stderr.trim() === status
  await assert.rejects(run(''),fails('credential_required'))
  await writeFile(join(profile,'connection.json'),JSON.stringify({open:{...open,subject:' '}}))
  await assert.rejects(run('sensitive'),fails('profile_invalid'))
  assert.deepEqual(requests,[['GET','/.well-known/oauth-authorization-server/tenant',undefined]])
  await writeFile(join(profile,'connection.json'),JSON.stringify({open:{...open,issuer:issuer+'/other'}}))
  await assert.rejects(run('sensitive'),fails('discovery_failed'))
  assert.deepEqual(await readdir(profile),['connection.json'])
})

test('missing transport dependencies report a permanent startup failure', async t=>{
  const root = await mkdtemp(join(tmpdir(),'scheduler-incomplete-'))
  t.after(()=>rm(root,{recursive:true,force:true}))
  const main = join(root,'main.mjs')
  await copyFile(new URL('main.js',import.meta.url),main)
  await assert.rejects(promisify(execFile)(process.execPath,[main]), {code:1, stdout:'package_missing\n'})
})

async function controlFixture(t) {
  const root = await mkdtemp(join(tmpdir(),'scheduler-controls-'))
  t.after(()=>rm(root,{recursive:true,force:true}))
  await copyFile(new URL('main.js',import.meta.url),join(root,'main.mjs'))
  const keyring = join(root,'node_modules','@napi-rs','keyring')
  await mkdir(keyring,{recursive:true})
  await writeFile(join(keyring,'index.js'),'exports.AsyncEntry = class {}')
  await writeFile(join(root,'connection.json'),'{"secure":{}}')
  return root
}

test('startup distinguishes invalid settings, denial and network failure', async t=>{
  const root = await controlFixture(t)
  await writeFile(join(root,'service.js'),`
    exports.start = async args=>{ throw Object.assign(Error(),{code:args.code}) }`)
  for (const [code,status] of [['ECONNRESET','startup_failed'],['denied','startup_denied'],[null,'configuration_failed']]) {
    if (!code) await writeFile(join(root,'connection.json'),'{')
    const run = promisify(execFile)(process.execPath,['main.mjs'],{cwd:root,timeout:5000})
    run.child.stdin.write(JSON.stringify({directory:root,mode:'secure',code})+'\n')
    await assert.rejects(run,{code:1,stdout:status+'\n'})
  }
})

test('checks sent with startup trigger one immediate follow-up probe', async t=>{
  const root = await controlFixture(t)
  await writeFile(join(root,'service.js'),`
    exports.start = async (args,config,vault,report)=>{
      report('disconnected')
      setImmediate(()=>process.exit(0))
      return {check:()=>report('connected')}
    }`)
  const run = promisify(execFile)(process.execPath,['main.mjs'],{cwd:root,timeout:5000})
  const args = JSON.stringify({directory:root,mode:'secure'})
  run.child.stdin.write(args+'\n{"action":"check"}\n{"action":"check"}\n')
  assert.equal((await run).stdout,'disconnected\nconnected\n')
})
