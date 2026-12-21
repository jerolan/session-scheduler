import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { test } from 'node:test'
import { authorized } from './ingress.js'
import { createIssuer, clearIssuerGrant } from './issuer.js'

const origin = 'https://scheduler.example'
const resource = origin + '/mcp'
const callback = 'https://chatgpt.com/connector_platform_oauth_redirect'
// RFC 7636 Appendix B
const verifier = 'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk'
const challenge = 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM'

async function fixture(t) {
  const storage = new Map()
  let failWrite = false
  const statuses = []
  const vault = name => ({
    getPassword: async () => storage.get(name) ?? null,
    deletePassword: async () => storage.delete(name),
    setPassword: async value => {
      if (failWrite) {
        failWrite = false
        throw new Error('fixture vault unavailable')
      }
      assert.ok(Buffer.byteLength(value, 'utf16le') <= 2560, 'fits a Windows credential blob')
      storage.set(name, value)
    }
  })
  const config = {resource, generation: 'test-generation'}
  const start = async (settings = config) => createIssuer({config: settings, vault, report: s => statuses.push(s)})
  let issuer = await start()
  const server = createServer(async (req, res) => {
    if (!await issuer.handle(req, res)) res.writeHead(404).end()
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  const request = (path, options) => fetch(`http://127.0.0.1:${server.address().port}${path}`, {
    redirect: 'manual', ...options
  })
  const register = (overrides = {}) => request('/oauth/register', {
    method: 'POST', headers: {'content-type': 'application/json'},
    body: JSON.stringify({redirect_uris: [callback], token_endpoint_auth_method: 'none', ...overrides})
  })
  const form = (path, fields, headers) => request(path, {
    method: 'POST', body: new URLSearchParams(fields), headers
  })
  const begin = (client, changes = {}) => request('/oauth/authorize?' + new URLSearchParams({
    client_id: client, redirect_uri: callback, response_type: 'code',
    code_challenge: challenge, code_challenge_method: 'S256', state: 'local-fixture',
    scope: 'mcp', resource, ...changes
  }))
  const confirm = (handle, cookie, from = origin) =>
    form('/oauth/authorize', {handle}, {cookie, origin: from})
  return {config, request, register, form, begin, confirm, statuses, storage, vault,
    failNextWrite: () => { failWrite = true },
    issuer: () => issuer, restart: async settings => { issuer = await start(settings) }}
}

test('discovers the issuer and only registers the documented stable ChatGPT callback', async t => {
  const f = await fixture(t)
  const response = await f.request('/.well-known/oauth-authorization-server')
  const md = await response.json()
  assert.equal(response.status, 200)
  assert.equal(md.issuer, origin)
  assert.equal(md.authorization_response_iss_parameter_supported, true)
  assert.equal(md.registration_endpoint, origin + '/oauth/register')
  assert.deepEqual(md.code_challenge_methods_supported, ['S256'])
  assert.deepEqual(md.token_endpoint_auth_methods_supported, ['none'])
  assert.equal(f.config.issuer, origin)
  assert.equal((await f.request('/mcp')).status, 404)
  assert.equal((await f.request('/.well-known/oauth-protected-resource/mcp')).status, 404)
  for (const redirect of [callback + '?next=other', callback + '/',
    'https://chatgpt.com.example/connector_platform_oauth_redirect',
    'https://chatgpt.com@other.example/connector_platform_oauth_redirect']) {
    assert.equal((await f.register({redirect_uris: [redirect]})).status, 400)
  }
  assert.equal((await f.register({token_endpoint_auth_method: 'client_secret_basic'})).status, 400)
  const registration = await f.register()
  assert.equal(registration.status, 201)
  const client = await registration.json()
  assert.notEqual(client.client_id, f.config.clientId)
  assert.deepEqual(client.redirect_uris, [callback])
  await f.restart()
  const registeredAgain = await (await f.register()).json()
  assert.equal(registeredAgain.client_id, client.client_id)
})

async function consent(f, client, changes) {
  const response = await f.begin(client, changes)
  assert.equal(response.status, 200)
  const handle = f.statuses.at(-1).split(' ')[1]
  assert.equal(f.statuses.at(-1), `consent ${handle}`)
  assert.ok(handle)
  assert.ok((await response.text()).includes(handle))
  const setCookie = response.headers.get('set-cookie')
  assert.match(setCookie, /; Secure; HttpOnly; SameSite=Strict/)
  const cookie = setCookie.split(';')[0]
  return {handle, cookie}
}

test('requires local approval and confirmation in the matching browser before the callback', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  for (const [changes, error] of [[{code_challenge_method: 'plain'}, 'invalid_request'],
    [{resource: 'https://other.example/mcp'}, 'invalid_target'], [{scope: 'admin'}, 'invalid_scope']]) {
    const response = await f.begin(client, changes)
    const redirect = new URL(response.headers.get('location'))
    assert.equal(redirect.searchParams.get('error'), error)
    assert.equal(redirect.searchParams.get('iss'), origin)
    assert.equal(redirect.searchParams.get('state'), 'local-fixture')
  }
  for (const [id, changes] of [[f.config.clientId, {}], [client, {redirect_uri: 'https://example.net'}]]) {
    const response = await f.begin(id, changes)
    assert.equal(response.status, 400)
    assert.equal(response.headers.get('location'), null)
  }
  assert.deepEqual(f.statuses, [])
  const {handle, cookie} = await consent(f, client)
  const other = await consent(f, client)
  const pending = await f.confirm(handle, cookie)
  assert.equal(pending.status, 200)
  assert.match(await pending.text(), /pulsa <strong>Aprobar<\/strong>/)
  const status = cookie => f.form('/oauth/authorize', {handle, status:'only'}, {cookie,origin})
  assert.equal((await status(other.cookie)).status,400)
  assert.deepEqual(await (await status(cookie)).json(),{ready:false})
  assert.equal(await f.issuer().approve(handle, 'auto-accept-edits'), true)
  assert.deepEqual(await (await status(cookie)).json(),{ready:true})
  assert.equal((await f.confirm(handle, other.cookie)).status, 400)
  assert.equal((await f.confirm(handle, cookie, 'https://other.example')).status, 400)
  const response = await f.confirm(handle, cookie)
  assert.equal(response.status, 303)
  const redirect = new URL(response.headers.get('location'))
  assert.equal(redirect.origin + redirect.pathname, callback)
  assert.equal(redirect.searchParams.get('iss'), origin)
  assert.equal(redirect.searchParams.get('state'), 'local-fixture')
  assert.ok(redirect.searchParams.get('code'))
  assert.equal((await f.confirm(handle, cookie)).status, 400)
  assert.equal(await f.issuer().deny(other.handle), true)
  assert.equal(await f.issuer().approve(other.handle), false)
  const denied = new URL((await f.confirm(other.handle, other.cookie)).headers.get('location'))
  assert.equal(denied.searchParams.get('error'), 'access_denied')
  assert.equal(denied.searchParams.get('iss'), origin)
  assert.equal(denied.searchParams.get('code'), null)
  assert.equal(f.statuses.includes('authorized'), false)
})

async function authorizedCode(f, client) {
  const {handle, cookie} = await consent(f, client)
  assert.equal(await f.issuer().approve(handle, 'auto-accept-edits'), true)
  const response = await f.confirm(handle, cookie)
  return new URL(response.headers.get('location')).searchParams.get('code')
}

const codeFields = (client, code) => ({
  grant_type: 'authorization_code', client_id: client, code, redirect_uri: callback,
  code_verifier: verifier, resource
})
const refreshFields = (client, token) => ({grant_type: 'refresh_token', client_id: client, refresh_token: token})

async function issueTokens(f, client) {
  const response = await f.form('/oauth/token', codeFields(client, await authorizedCode(f, client)))
  assert.equal(response.status, 200)
  return response.json()
}

test('exchanges a PKCE code once for ingress-compatible claims bound to the client and resource', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  const code = await authorizedCode(f, client)
  const fields = codeFields(client, code)
  for (const [override, error] of [[{client_id: f.config.clientId}, 'invalid_client'],
    [{redirect_uri: callback + '/'}, 'invalid_grant'], [{code_verifier: 'a'.repeat(43)}, 'invalid_grant'],
    [{resource: 'https://other.example/mcp'}, 'invalid_target']]) {
    const response = await f.form('/oauth/token', {...fields, ...override})
    assert.equal(response.status, 400)
    assert.equal((await response.json()).error, error)
  }
  assert.equal(f.statuses.includes('authorized'), false)
  const responses = await Promise.all([f.form('/oauth/token', fields), f.form('/oauth/token', fields)])
  assert.deepEqual(responses.map(r => r.status).sort(), [200, 400])
  const tokens = await responses.find(r => r.ok).json()
  assert.equal(tokens.token_type, 'Bearer')
  const claims = await f.issuer().introspect(tokens.access_token)
  assert.equal(claims.runtimeModeCeiling, 'auto-accept-edits')
  assert.equal(authorized(claims, f.config), true)
  assert.ok(claims.grant_id)
  assert.equal((await f.issuer().introspect(tokens.refresh_token)).active, false)
  assert.deepEqual(f.statuses.slice(1), ['authorized'])
  for (const value of f.storage.values()) {
    for (const credential of [code, tokens.access_token, tokens.refresh_token]) {
      assert.equal(value.includes(credential), false)
    }
  }
})

test('rotates refresh tokens across restarts and revokes their grant on replay', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  const tokens = await issueTokens(f, client)
  const grant = (await f.issuer().introspect(tokens.access_token)).grant_id
  await f.restart()
  assert.equal(authorized(await f.issuer().introspect(tokens.access_token), f.config), true)
  const refresh = refreshFields(client, tokens.refresh_token)
  assert.equal((await f.form('/oauth/token', {...refresh, resource: 'https://other.example/mcp'})).status, 400)
  const response = await f.form('/oauth/token', refresh)
  assert.equal(response.status, 200)
  const rotated = await response.json()
  assert.notEqual(rotated.refresh_token, tokens.refresh_token)
  assert.equal((await f.issuer().introspect(rotated.access_token)).runtimeModeCeiling, 'auto-accept-edits')
  assert.equal((await f.issuer().introspect(rotated.access_token)).grant_id, grant)
  await f.restart()
  assert.equal((await f.form('/oauth/token', refresh)).status, 400)
  assert.equal(f.statuses.at(-1), 'revoked')
  assert.equal((await f.issuer().introspect(rotated.access_token)).active, false)
  assert.equal((await f.form('/oauth/token', refreshFields(client, rotated.refresh_token))).status, 400)
})

test('revocation invalidates the grant durably and a new route rejects prior credentials', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  const tokens = await issueTokens(f, client)
  const other = {resource, generation: 'other-generation'}
  await f.restart(other)
  assert.equal((await f.issuer().introspect(tokens.access_token)).active, false)
  assert.equal((await f.form('/oauth/token', refreshFields(client, tokens.refresh_token))).status, 400)
  await f.restart()
  const revoked = await f.form('/oauth/revoke', {client_id: client, token: tokens.access_token})
  assert.equal(revoked.status, 200)
  assert.equal(f.statuses.at(-1), 'revoked')
  await f.restart()
  assert.equal((await f.issuer().introspect(tokens.access_token)).active, false)
  assert.equal((await f.form('/oauth/token', refreshFields(client, tokens.refresh_token))).status, 400)
  const repeated = await f.form('/oauth/revoke', {client_id: client, token: tokens.access_token})
  assert.equal(repeated.status, 200)
  assert.equal(f.statuses.filter(s => s === 'revoked').length, 1)
})

test('bounds incoming OAuth requests and the pending consent queue', async t => {
  const f = await fixture(t)
  const oversized = await f.register({client_name: 'a'.repeat(8192)})
  assert.equal(oversized.status, 413)
  const {client_id: client} = await (await f.register()).json()
  const duplicate = await f.request('/oauth/authorize?client_id=x&client_id=y')
  assert.equal(duplicate.status, 400)
  assert.equal((await f.request('/oauth/authorize?' + 'a'.repeat(8192))).status, 414)
  const first = await consent(f, client)
  for (let i = 1; i < 16; i++) await consent(f, client)
  const full = await f.begin(client)
  assert.equal(new URL(full.headers.get('location')).searchParams.get('error'), 'temporarily_unavailable')
  assert.equal(f.statuses.length, 16)
  assert.equal(await f.issuer().deny(first.handle), true)
  assert.equal((await f.confirm(first.handle, first.cookie)).status, 303)
  await consent(f, client)
  assert.equal(f.statuses.length, 17)
})

test('publishes grant status only after the vault commits the change', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  const fields = codeFields(client, await authorizedCode(f, client))
  f.failNextWrite()
  assert.equal((await f.form('/oauth/token', fields)).status, 503)
  assert.equal(f.statuses.includes('authorized'), false)
  const response = await f.form('/oauth/token', fields)
  assert.equal(response.status, 200)
  const {access_token: token} = await response.json()
  assert.equal(f.statuses.at(-1), 'authorized')
  f.failNextWrite()
  assert.equal((await f.form('/oauth/revoke', {client_id: client, token})).status, 503)
  assert.equal(f.statuses.includes('revoked'), false)
  assert.equal(authorized(await f.issuer().introspect(token), f.config), true)
  assert.equal((await f.form('/oauth/revoke', {client_id: client, token})).status, 200)
  assert.equal(f.statuses.at(-1), 'revoked')
  assert.equal((await f.issuer().introspect(token)).active, false)
})


test('desktop cleanup keeps only public registration for the same resource and requires fresh consent', async t => {
  const f = await fixture(t)
  const {client_id: client} = await (await f.register()).json()
  const old = await issueTokens(f, client)
  const original = await f.issuer().grantId()
  await clearIssuerGrant(resource, f.config.generation, f.vault)
  await clearIssuerGrant(resource, f.config.generation, f.vault)
  assert.deepEqual([...f.storage.values()], [client])
  const other = 'https://different.example/mcp'
  await f.restart({resource: other, generation: 'another'})
  assert.equal((await f.begin(client, {resource: other})).status, 400)
  await f.restart({resource, generation: 'new'})
  assert.equal(f.issuer().active(), false)
  assert.equal((await f.form('/oauth/token', refreshFields(client, old.refresh_token))).status, 400)
  const fresh = await issueTokens(f, client)
  assert.notEqual(await f.issuer().grantId(), original)
  assert.equal((await f.issuer().introspect(fresh.access_token)).active, true)
  assert.equal((await f.issuer().introspect(old.access_token)).active, false)
})

test('default grant survives a year without use', async t => {
  const current = Date.now()
  t.mock.timers.enable({apis:['Date'], now:current})
  const f = await fixture(t)
  const {client_id} = await (await f.register()).json()
  const tokens = await issueTokens(f, client_id)
  t.mock.timers.setTime(current + 365 * 86400000)
  await f.restart()
  assert.equal((await f.issuer().introspect(tokens.access_token)).active, false)
  assert.equal((await f.form('/oauth/token', refreshFields(client_id, tokens.refresh_token))).status, 200)
})
