import test from 'node:test'
import assert from 'node:assert/strict'
import { generateKeyPairSync, randomBytes, createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { createServer } from 'node:https'
import { setDefaultCACertificates } from 'node:tls'
import { once } from 'node:events'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { Provider, errors } from 'oidc-provider'
import { oauth } from '../../transport/service.js'
import { ingress } from '../../transport/ingress.js'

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

test('Rune accepts renewed access for the same grant and rejects it immediately after refresh revocation', async t => {
  const server = createServer(certificate())
  const issuer = 'https://' + await listen(t, server)
  const config = {issuer, resource: issuer + '/mcp', subject:'fixture', clientId:'consumer', introspectionClient:'scheduler'}
  const secret = random()
  configure(server, config, secret)
  const reports = []
  const inspect = await oauth(config, {getPassword:async () => secret}, status => reports.push(status))
  assert.deepEqual(reports, ['callback_stable'])
  const metadata = await (await fetch(issuer + '/.well-known/oauth-authorization-server')).json()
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
  assert.ok(Date.now() < active.exp * 1000, 'access denied before natural expiry')
  const denied = await refresh(next.refresh_token)
  assert.equal(denied.status, 400)
  assert.equal((await denied.json()).error, 'invalid_grant')
})

function configure(server, config, secret) {
  const {issuer, resource, clientId, introspectionClient} = config
  const {privateKey} = generateKeyPairSync('rsa', {modulusLength:2048})
  const methods = new Map()
  const provider = new Provider(issuer, {
    jwks:{keys:[privateKey.export({format:'jwk'})]},
    clients:[
      {client_id:clientId, redirect_uris:[callback], grant_types:['authorization_code','refresh_token'],
        token_endpoint_auth_method:'none'},
      {client_id:introspectionClient, client_secret:secret, token_endpoint_auth_method:'client_secret_basic',
        redirect_uris:[], grant_types:[], response_types:[]},
    ],
    cookies:{keys:[random()]},
    pkce:{required:() => true},
    issueRefreshToken:() => true,
    // Preserve verified PKCE provenance across refreshes of this grant only.
    extraTokenClaims(ctx, token) {
      const code = ctx.oidc.entities.AuthorizationCode
      if (code) {
        if (code.grantId !== token.grantId || code.codeChallengeMethod !== 'S256') throw Error('invalid PKCE')
        methods.set(token.grantId, code.codeChallengeMethod)
      }
      const method = methods.get(token.grantId)
      if (!method) throw Error('missing grant provenance')
      return {grant_id:token.grantId, code_challenge_method:method}
    },
    interactions:{url:(_, interaction) => '/fixture/' + interaction.uid},
    findAccount:async (_, accountId) => ({accountId, claims:async () => ({sub:accountId})}),
    features:{
      devInteractions:{enabled:false},
      resourceIndicators:{
        enabled:true,
        getResourceServerInfo(_, indicator) {
          if (indicator !== resource) throw new errors.InvalidTarget()
          return {scope:'mcp', audience:resource, accessTokenTTL:3}
        },
      },
      introspection:{enabled:true, allowedPolicy:(_, client, token) =>
        client.clientId === introspectionClient && token.clientId === clientId && token.kind === 'AccessToken'},
      revocation:{enabled:true, allowedPolicy:(_, client, token) => token.clientId === client.clientId},
    },
  })
  const handle = provider.callback()
  server.on('request', async (req, res) => {
    if (!req.url.startsWith('/fixture/')) return handle(req, res)
    // A synthetic login is available only to this test process.
    if (req.headers['x-fixture'] !== fixtureBrowser) return res.writeHead(403).end()
    await provider.interactionDetails(req, res)
    const grant = new provider.Grant({accountId:config.subject, clientId})
    grant.addResourceScope(resource, 'mcp')
    await provider.interactionFinished(req, res, {
      login:{accountId:config.subject}, consent:{grantId:await grant.save()},
    })
  })
}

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
