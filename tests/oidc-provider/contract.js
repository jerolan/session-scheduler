import test from 'node:test'
import assert from 'node:assert/strict'
import { randomBytes, createHash } from 'node:crypto'
import { execFileSync, fork } from 'node:child_process'
import { setDefaultCACertificates } from 'node:tls'
import { once } from 'node:events'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { pathToFileURL } from 'node:url'
import { isAbsolute, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { provision } from './installed.js'

const app = process.env.RUNE_TEST_INSTALL
if (app && (process.platform !== 'win32' || !isAbsolute(app))) {
  throw Error('RUNE_TEST_INSTALL requires an absolute Windows installation path')
}
const transport = app ? pathToFileURL(join(app, 'transport', 'main.js')) : new URL('../../transport/', import.meta.url)
const {oauth} = await import(new URL('./service.js', transport))
const {ingress} = await import(new URL('./ingress.js', transport))

const callback = 'https://chatgpt.com/connector_platform_oauth_redirect'
const random = () => randomBytes(32).toString('base64url')
const fixtureBrowser = random()

async function listen(t, server) {
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => server.close())
  return '127.0.0.1:' + server.address().port
}

function certificate() {
  const cwd = mkdtempSync(join(tmpdir(), 'rune-contract-'))
  try {
    execFileSync('openssl', ['req','-x509','-newkey','rsa:2048','-nodes','-days','1',
      '-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1',
      '-keyout','key','-out','cert'], {cwd, stdio:'ignore'})
    const cert = readFileSync(join(cwd,'cert'))
    setDefaultCACertificates([cert])
    return {cert, key:readFileSync(join(cwd,'key'))}
  } finally {
    rmSync(cwd, {recursive:true})
  }
}

test('Rune accepts renewal after issuer restart and rejects revoked access across restart', {timeout:30000}, async t => {
  const dir = mkdtempSync(join(tmpdir(), 'rune-issuer-'))
  let child
  async function stop() {
    if (!child || child.exitCode !== null || child.signalCode) return
    const done = once(child, 'exit')
    child.kill()
    await done
  }
  t.after(async () => {
    await stop()
    rmSync(dir, {recursive:true, maxRetries:3})
  })

  const tls = certificate()
  async function start(port = 0) {
    child = fork(new URL('./issuer.js', import.meta.url), [join(dir, 'issuer.sqlite')], {serialization:'advanced'})
    const ready = once(child, 'message')
    const exited = once(child, 'exit').then(() => { throw Error('issuer exited before ready') })
    child.send({tls, port, callback, fixtureBrowser})
    const [profile] = await Promise.race([ready, exited])
    t.diagnostic('loopback issuer PID ' + child.pid + ' at ' + profile.config.issuer)
    return profile
  }
  const {config, secret} = await start()
  const {issuer} = config
  const installed = app && await provision(t, app, dir, tls.cert, config, secret)
  async function restart() {
    await stop()
    const restored = await start(Number(new URL(issuer).port))
    assert.deepEqual(restored.config, config)
    assert.ok(restored.secret === secret, 'introspection credentials changed')
    if (installed) installed.check()
  }
  const reports = []
  const vault = installed ? installed.vault : {getPassword:async () => secret}
  const inspect = await oauth(config, vault, status => reports.push(status))
  assert.deepEqual(reports, ['callback_stable'])
  const metadata = await (await fetch(issuer + '/.well-known/oauth-authorization-server')).json()
  const signingKeys = async () => (await fetch(metadata.jwks_uri)).json()
  const originalKeys = await signingKeys()
  assert.ok(originalKeys.keys.length)
  const params = {client_id:config.clientId, redirect_uri:callback, scope:'mcp',
    resource:config.resource, response_type:'code'}
  const verifier = random()
  const pkce = {code_challenge_method:'S256', code_challenge:createHash('sha256').update(verifier).digest('base64url')}
  assert.equal((await authorize(metadata, params)).get('error'), 'invalid_request')
  assert.equal((await authorize(metadata, {...params, ...pkce, code_challenge_method:'plain'})).get('error'), 'invalid_request')
  assert.equal((await authorize(metadata, {...params, ...pkce, resource:issuer + '/other'})).get('error'), 'invalid_target')
  const response = await authorize(metadata, {...params, ...pkce})
  assert.ok(response.has('code'), response.get('error'))
  const redeem = {client_id:config.clientId, resource:config.resource, grant_type:'authorization_code',
    code:response.get('code'), redirect_uri:callback, code_verifier:verifier}
  const wrongCallback = new URL(metadata.authorization_endpoint)
  wrongCallback.search = new URLSearchParams({...params, ...pkce, redirect_uri:callback + '/extra'})
  assert.equal((await fetch(wrongCallback, {redirect:'manual'})).status, 400)
  const other = await authorize(metadata, {...params, ...pkce})
  assert.ok(other.has('code'))
  const wrongVerifier = await post(metadata.token_endpoint, {...redeem, code:other.get('code'), code_verifier:random()})
  assert.equal(wrongVerifier.status, 400)
  assert.equal((await wrongVerifier.json()).error, 'invalid_grant')
  const exchanged = await post(metadata.token_endpoint, redeem)
  assert.equal(exchanged.status, 200)
  const tokens = await exchanged.json()
  assert.ok(tokens.refresh_token)
  const forward = async () => Response.json({result:{}})
  const address = await listen(t, ingress(config, inspect, forward))
  async function read(token) {
    const result = await fetch('http://' + address + '/mcp', {method:'POST',
      headers:{authorization:'Bearer ' + token, 'content-type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list'})})
    return result.status
  }
  assert.equal(await read(tokens.access_token), 200)
  const initial = await inspect(tokens.access_token)
  await restart()
  assert.deepEqual(await signingKeys(), originalKeys)
  assert.equal(await read(tokens.access_token), 200)
  await delay(initial.exp * 1000 - Date.now() + 100)
  assert.equal(await read(tokens.access_token), 401)
  const refresh = refresh_token => post(metadata.token_endpoint, {
    client_id:config.clientId, resource:config.resource, grant_type:'refresh_token', refresh_token,
  })
  const renewed = await refresh(tokens.refresh_token)
  assert.equal(renewed.status, 200)
  const next = await renewed.json()
  assert.ok(next.refresh_token && next.access_token !== tokens.access_token)
  assert.equal(await read(next.access_token), 200)
  const active = await inspect(next.access_token)
  assert.ok(active.grant_id === initial.grant_id)
  const revoke = await post(metadata.revocation_endpoint, {
    client_id:config.clientId, token:next.refresh_token, token_type_hint:'refresh_token',
  })
  assert.equal(revoke.status, 200)
  assert.equal(await read(next.access_token), 401)
  await restart()
  assert.equal(await read(next.access_token), 401)
  assert.ok(Date.now() < active.exp * 1000, 'access denied before natural expiry')
  const denied = await refresh(next.refresh_token)
  assert.equal(denied.status, 400)
  assert.equal((await denied.json()).error, 'invalid_grant')
})

// Follow only the fixture's own redirects. Never contact ChatGPT.
async function authorize(metadata, params) {
  let url = new URL(metadata.authorization_endpoint)
  url.search = new URLSearchParams(params)
  const cookies = new Map()
  for (let i = 0; i < 8; i++) {
    assert.ok(url.origin === metadata.issuer)
    const result = await fetch(url, {redirect:'manual', headers:{'x-fixture':fixtureBrowser, cookie:[...cookies.values()].join('; ')}})
    for (const header of result.headers.getSetCookie()) {
      cookies.set(header.split('=')[0], header.split(';')[0])
    }
    assert.ok([302,303].includes(result.status), 'authorization redirect expected, got ' + result.status)
    url = new URL(result.headers.get('location'), url)
    if (url.origin + url.pathname === callback) {
      assert.ok(url.searchParams.get('iss') === metadata.issuer)
      return url.searchParams
    }
  }
  assert.fail('interaction loop')
}

async function post(endpoint, fields) {
  return fetch(endpoint, {method:'POST', body:new URLSearchParams(fields), redirect:'error'})
}
