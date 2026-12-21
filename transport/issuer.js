import { grantLifetime } from "./ingress.js"
import { createHash, createHmac, randomBytes, timingSafeEqual } from 'node:crypto'

const callback = 'https://chatgpt.com/connector_platform_oauth_redirect'
const discovery = '/.well-known/oauth-authorization-server'
const registration = '/oauth/register'
const authorization = '/oauth/authorize'
const tokenEndpoint = '/oauth/token'
const revocation = '/oauth/revoke'
const grantTypes = ['authorization_code', 'refresh_token']
const secret = () => randomBytes(32).toString('base64url')
const digest = value => createHash('sha256').update(value).digest('base64url')
const now = () => Math.floor(Date.now() / 1000)
const maxBody = 8192
const maxRequests = 32
const maxPending = 16
const consentLifetime = 300
const codeLifetime = 60
const accessLifetime = 3600
const opaque = /^[A-Za-z0-9_-]{43}$/
const formType = 'application/x-www-form-urlencoded'

class OAuthError extends Error {
  constructor(error, status = 400) {
    super(error)
    this.status = status
  }
}

function respond(res, status, body, headers = {}) {
  res.writeHead(status, {
    'cache-control': 'no-store',
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
    ...headers
  })
  res.end(body)
}

function json(res, status, body, headers) {
  respond(res, status, JSON.stringify(body), {'content-type': 'application/json', ...headers})
}

function parameters(input) {
  const params = new URLSearchParams(input)
  if (new Set(params.keys()).size !== params.size) throw new OAuthError('invalid_request')
  return params
}

async function readBody(req, contentType) {
  if (req.headers['content-type']?.split(';')[0].trim().toLowerCase() !== contentType) {
    throw new OAuthError('invalid_request', 415)
  }
  if (Number(req.headers['content-length']) > maxBody) throw new OAuthError('invalid_request', 413)
  let length = 0
  const chunks = []
  for await (const chunk of req.iterator({destroyOnReturn: false})) {
    length += chunk.length
    if (length > maxBody) throw new OAuthError('invalid_request', 413)
    chunks.push(chunk)
  }
  return Buffer.concat(chunks).toString('utf8')
}

function parseRegistration(body) {
  let metadata
  try { metadata = JSON.parse(body) } catch { throw new OAuthError('invalid_client_metadata') }
  if (!metadata || typeof metadata !== 'object' || Array.isArray(metadata)) {
    throw new OAuthError('invalid_client_metadata')
  }
  const {redirect_uris: redirects, token_endpoint_auth_method: authMethod = 'none',
    grant_types: grants = grantTypes, response_types: responses = ['code'], scope = 'mcp'} = metadata
  if (!Array.isArray(redirects) || redirects.length !== 1 || redirects[0] !== callback) {
    throw new OAuthError('invalid_redirect_uri')
  }
  if (authMethod !== 'none' || !Array.isArray(grants) || !grants.includes('authorization_code') ||
      grants.some(grant => !grantTypes.includes(grant)) || !Array.isArray(responses) ||
      responses.length !== 1 || responses[0] !== 'code' || scope !== 'mcp') {
    throw new OAuthError('invalid_client_metadata')
  }
}

export function issuerEntryName(resource, generation) {
  const origin = new URL(resource).origin
  if (!origin.startsWith('https://') || resource !== origin + '/mcp' ||
      typeof generation !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(generation)) {
    throw new Error('Invalid OAuth route')
  }
  return 'issuer-' + digest(JSON.stringify([resource, generation]))
}

// ChatGPT retains the public client ID when the owner disconnects. Only this
// identifier belongs to the resource; grants and rotation keys never cross generations.
const registrationEntry = resource => 'registration-' + digest(resource)

export async function clearIssuerGrant(resource, generation, vault) {
  const entry = vault(issuerEntryName(resource, generation))
  const stored = await entry.getPassword()
  if (stored != null) {
    // Damaged state must not prevent deletion of the old credentials.
    let client
    try { client = JSON.parse(stored)?.client } catch { /* no registration to keep */ }
    if (typeof client === 'string' && opaque.test(client)) {
      await vault(registrationEntry(resource)).setPassword(client)
    }
    await entry.deletePassword()
  }
}

export async function createIssuer({config, vault, publishGrant = async () => {}, report = () => {}}) {
  const {resource, generation} = config
  const entry = vault(issuerEntryName(resource, generation))
  const origin = new URL(resource).origin
  const stored = await entry.getPassword()
  let state = stored == null ? {version: 1, client: null, grant: null} : JSON.parse(stored)
  if (state?.version !== 1) throw new Error('Invalid OAuth state')
  if (stored == null) {
    const client = await vault(registrationEntry(resource)).getPassword()
    if (typeof client === 'string' && opaque.test(client)) state.client = client
  }

  config.issuer = origin
  config.clientId = 'chatgpt'
  config.subject = 'local-owner'

  const pending = new Map()
  const codes = new Map()
  let saving = Promise.resolve()
  let requests = 0

  async function save(change) {
    const next = {...state, ...change}
    await entry.setPassword(JSON.stringify(next))
    state = next
    if (Object.hasOwn(change, "grant")) await publishGrant(state.grant)
  }

  function serialize(operation) {
    const result = saving.then(operation)
    saving = result.catch(() => {})
    return result
  }

  async function register(req, res) {
    parseRegistration(await readBody(req, 'application/json'))
    await serialize(async () => {
      // A single public client per route: repeated anonymous registration cannot fill the vault.
      if (!state.client) await save({client: secret()})
      json(res, 201, {
        client_id: state.client, redirect_uris: [callback], token_endpoint_auth_method: 'none',
        grant_types: grantTypes, response_types: ['code'], scope: 'mcp'
      })
    })
  }

  function redirect(res, request, result, headers) {
    const url = new URL(callback)
    url.searchParams.set('iss', origin)
    if (request.state !== null) url.searchParams.set('state', request.state)
    for (const [name, value] of Object.entries(result)) url.searchParams.set(name, value)
    respond(res, 303, '', {location: url.href, ...headers})
  }

  function prune(entries) {
    for (const [key, value] of entries) {
      if (value.expires <= now()) entries.delete(key)
    }
  }

  function consentPage(res, handle, message, headers) {
    const nonce = secret()
    respond(res, 200, `<!doctype html>
<html lang="es"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Conectar Dot | Session Scheduler</title>
<style nonce="${nonce}">
  *{box-sizing:border-box}body{margin:0;background:#141516;color:#fafafa;font:16px/1.5 system-ui,sans-serif}
  main{margin:clamp(1rem,10vh,7rem) auto;padding:1.5rem;max-width:34rem}
  header{font-weight:600}h1{font-size:1.7rem;line-height:1.2;margin:2rem 0 1rem}
  p{color:#c5c9cb}section{padding:1rem;background:#212326;border:1px solid #45484c;border-radius:12px}
  code{display:block;user-select:all;font:600 clamp(1rem,5vw,1.5rem) monospace;margin:.5rem 0 1rem}
  button{font:inherit;font-weight:600;cursor:pointer;color:inherit;background:#33363a;border:1px solid #777;border-radius:8px;padding:.6rem 1rem}
  button:focus-visible{outline:3px solid #94d8ff;outline-offset:3px}form button{background:#a7efc2;color:#102319;border:0;width:100%}
  button:disabled{background:#303437;color:#c5c9cb;cursor:default}small{color:#bcc2c6}
</style></head><body><main>
<header>Session Scheduler</header><h1>Autoriza a Dot en tu equipo</h1>
<p>Abre <strong>Conexiones</strong> en Session Scheduler. Comprueba que el código coincida, pégalo en la app y pulsa <strong>Aprobar</strong>.</p>
<section><small>Código de esta solicitud</small><code>${handle}</code><button id="copy" type="button" hidden>Copiar código</button></section>
<p id="status" role="status">${message}</p>
<form method="post" action="${authorization}">
  <input type="hidden" name="handle" value="${handle}">
  <button type="submit">Continuar en ChatGPT</button>
</form><p><small>El código vence en cinco minutos. Si no iniciaste esta conexión, recházala en la app.</small></p>
<script nonce="${nonce}">
  const copy = document.querySelector('#copy'), form = document.querySelector('form')
  const next = form.querySelector('button'), statusLine = document.querySelector('#status')
  copy.hidden = !navigator.clipboard
  copy.onclick = async () => {
    try { await navigator.clipboard.writeText(form.elements.handle.value); copy.textContent = 'Código copiado' }
    catch { copy.textContent = 'Selecciona el código para copiarlo' }
  }
  next.disabled = true
  const deadline = Date.now() + 300000
  async function check() {
    try {
      const body = new URLSearchParams({handle:form.elements.handle.value,status:'only'})
      const result = await fetch(form.action,{method:'POST',body,redirect:'error',signal:AbortSignal.timeout(6000)})
      if (result.status === 400 || Date.now() > deadline) {
        statusLine.textContent = 'La solicitud ya no está disponible. Vuelve a conectar desde ChatGPT.'
        return
      }
      if (!result.ok) throw Error()
      if ((await result.json()).ready) {
        statusLine.textContent = 'Decisión recibida. Vuelve a ChatGPT para terminar.'
        next.disabled = false
      } else setTimeout(check,2000)
    } catch {
      statusLine.textContent = 'Después de responder en la app, pulsa Continuar en ChatGPT.'
      next.disabled = false
    }
  }
  check()
</script></main></body></html>`, {
      'content-type': 'text/html; charset=utf-8',
      'referrer-policy': 'same-origin',
      'content-security-policy': `default-src 'none'; connect-src 'self'; script-src 'nonce-${nonce}'; style-src 'nonce-${nonce}'; form-action 'self' https://chatgpt.com; frame-ancestors 'none'; base-uri 'none'`,
      'x-frame-options': 'DENY',
      ...headers
    })
  }

  const consentCookie = handle => '__Host-scheduler-consent-' + handle
  const cookieOptions = '; Path=/; Secure; HttpOnly; SameSite=Strict'

  function beginConsent(res, params) {
    const client = params.get('client_id')
    const request = {client, state: params.get('state'), challenge: params.get('code_challenge')}
    if (!client || client !== state.client || params.get('redirect_uri') !== callback ||
        request.state?.length > 1024) throw new OAuthError('invalid_request')
    if (params.get('response_type') !== 'code') {
      return redirect(res, request, {error: 'unsupported_response_type'})
    }
    if (params.get('resource') !== resource) return redirect(res, request, {error: 'invalid_target'})
    if (params.has('scope') && params.get('scope') !== 'mcp') {
      return redirect(res, request, {error: 'invalid_scope'})
    }
    if (params.get('code_challenge_method') !== 'S256' || !opaque.test(request.challenge)) {
      return redirect(res, request, {error: 'invalid_request'})
    }
    prune(pending)
    if (pending.size >= maxPending) return redirect(res, request, {error: 'temporarily_unavailable'})
    const handle = randomBytes(12).toString('base64url')
    const browser = secret()
    pending.set(handle, {...request, browser: digest(browser), expires: now() + consentLifetime})
    report('consent ' + handle)
    setTimeout(()=>{
      if (pending.delete(handle)) report('expired ' + handle)
    }, consentLifetime * 1000).unref()
    consentPage(res, handle, 'Esperando tu decisión en Session Scheduler.', {
      'set-cookie': `${consentCookie(handle)}=${browser}; Max-Age=${consentLifetime}${cookieOptions}`
    })
  }

  async function confirmConsent(req, res) {
    if (req.headers.origin !== origin) throw new OAuthError('invalid_request')
    const params = parameters(await readBody(req, formType))
    const handle = params.get('handle')
    const request = pending.get(handle)
    const cookieName = consentCookie(handle) + '='
    const browser = req.headers.cookie?.split(/; */).find(cookie => cookie.startsWith(cookieName))?.slice(cookieName.length)
    if (!request || request.expires <= now() || !opaque.test(browser) || digest(browser) !== request.browser) {
      throw new OAuthError('invalid_request')
    }
    if (params.get('status') === 'only') return json(res, 200, {ready:Boolean(request.decision)})
    if (!request.decision) return consentPage(res, handle, 'Aún falta tu decisión en Session Scheduler.')
    prune(codes)
    if (request.decision === 'approved' && codes.size >= maxPending) {
      return consentPage(res, handle, 'Hay varias solicitudes en curso. Vuelve a intentarlo en un momento.')
    }
    pending.delete(handle)
    const headers = {'set-cookie': `${consentCookie(handle)}=; Max-Age=0${cookieOptions}`}
    if (request.decision === 'denied') return redirect(res, request, {error: 'access_denied'}, headers)
    const code = secret()
    codes.set(digest(code), {idleExpiry: request.idleExpiry, runtimeModeCeiling: request.runtimeModeCeiling, client: request.client, challenge: request.challenge, expires: now() + codeLifetime})
    redirect(res, request, {code}, headers)
  }

  function decide(handle, decision, ceiling, idleExpiry = false) {
    if (typeof idleExpiry !== 'boolean') return false
    if (decision === 'approved' && !['read-only','supervised','auto-accept-edits','auto','full-access'].includes(ceiling)) return false
    const request = pending.get(handle)
    if (!request || request.expires <= now() || request.decision) return false
    request.idleExpiry = idleExpiry
    request.runtimeModeCeiling = ceiling
    request.decision = decision
    return true
  }

  function newGrant(idleExpiry) {
    return {id: secret(), key: secret(), rotation: 0, expires: idleExpiry ? now() + grantLifetime : null}
  }

  // Authenticate the rotation number so even an older, already rotated token
  // can revoke its own family without storing an ever-growing list of tokens.
  function refreshToken(grant, rotation) {
    const counter = String(rotation)
    const mac = createHmac('sha256', Buffer.from(grant.key, 'base64url'))
      .update(counter).digest('base64url')
    return counter + '.' + mac
  }

  function refreshRotation(grant, value) {
    const match = /^(0|[1-9][0-9]{0,14})\.[A-Za-z0-9_-]{43}$/.exec(value)
    if (!match) return null
    const rotation = Number(match[1])
    const expected = refreshToken(grant, rotation)
    return timingSafeEqual(Buffer.from(value), Buffer.from(expected)) && rotation <= grant.rotation
      ? rotation : null
  }

  async function issue(res, grant, previousAccess) {
    const token = secret()
    const nowSeconds = now()
    const expiresIn = accessLifetime
    if (grant.expires !== null && grant.expires <= nowSeconds) throw new OAuthError('invalid_grant')
    const access = {hash: digest(token), expires: nowSeconds + expiresIn}
    await save({grant: {...grant, access, previousAccess}})
    if (grant.rotation === 0) report('authorized')
    json(res, 200, {
      access_token: token, token_type: 'Bearer', expires_in: expiresIn,
      refresh_token: refreshToken(grant, grant.rotation), scope: 'mcp'
    }, {pragma: 'no-cache'})
  }

  async function revokeGrant() {
    await save({grant: null})
    report('revoked')
  }

  function liveGrant() {
    return state.grant?.expires === null || state.grant?.expires > now() ? state.grant : null
  }

  function accessRecord(grant, value) {
    if (typeof value !== 'string' || !opaque.test(value)) return null
    const hash = digest(value)
    return [grant.access, grant.previousAccess].find(access => access?.hash === hash) ?? null
  }

  async function exchange(res, params) {
    const type = params.get('grant_type')
    if (!grantTypes.includes(type)) throw new OAuthError('unsupported_grant_type')
    if ((type === 'authorization_code' || params.has('resource')) && params.get('resource') !== resource) {
      throw new OAuthError('invalid_target')
    }
    if (params.has('scope') && params.get('scope') !== 'mcp') throw new OAuthError('invalid_scope')
    if (type === 'authorization_code') {
      const code = params.get('code')
      const verifier = params.get('code_verifier')
      const codeHash = opaque.test(code) ? digest(code) : null
      const authorizationCode = codes.get(codeHash)
      if (!authorizationCode || authorizationCode.expires <= now() ||
          authorizationCode.client !== params.get('client_id') || params.get('redirect_uri') !== callback ||
          !/^[A-Za-z0-9._~-]{43,128}$/.test(verifier) || digest(verifier) !== authorizationCode.challenge) {
        throw new OAuthError('invalid_grant')
      }
      await issue(res, {...newGrant(authorizationCode.idleExpiry), runtimeModeCeiling: authorizationCode.runtimeModeCeiling}, null)
      codes.delete(codeHash)
      return
    }
    const grant = liveGrant()
    const rotation = grant && refreshRotation(grant, params.get('refresh_token'))
    if (rotation === null) throw new OAuthError('invalid_grant')
    if (rotation !== grant.rotation) {
      await revokeGrant()
      throw new OAuthError('invalid_grant')
    }
    await issue(res, {...grant, rotation: rotation + 1}, grant.access)
  }

  async function tokenRequest(req, res, path) {
    const params = parameters(await readBody(req, formType))
    await serialize(async () => {
      const client = params.get('client_id')
      if (!client || client !== state.client || req.headers.authorization ||
          params.has('client_secret') || params.has('client_assertion')) {
        throw new OAuthError('invalid_client')
      }
      if (path === tokenEndpoint) return exchange(res, params)
      const token = params.get('token')
      if (!token) throw new OAuthError('invalid_request')
      const grant = liveGrant()
      if (grant && (accessRecord(grant, token) || refreshRotation(grant, token) !== null)) await revokeGrant()
      respond(res, 200, '')
    })
  }

  function expire() {
    return serialize(async () => {
      if (state.grant && !liveGrant()) await revokeGrant()
    })
  }

  function renew(id) {
    return serialize(async () => {
      const grant = liveGrant()
      if (!grant || grant.id !== id) throw Error('Inactive grant')
      if (grant.expires !== null) await save({grant: {...grant, expires: now() + grantLifetime}})
    })
  }

  async function introspect(token) {
    await expire()
    const grant = liveGrant()
    const access = grant && accessRecord(grant, token)
    if (!access || access.expires <= now()) return {active: false}
    return {
      active: true, iss: origin, sub: config.subject, aud: resource, client_id: config.clientId,
      token_type: 'Bearer', scope: 'mcp', exp: access.expires, grant_id: grant.id, runtimeModeCeiling: grant.runtimeModeCeiling
    }
  }

  async function handle(req, res) {
    const target = req.url ?? ''
    const mark = target.indexOf('?')
    const path = mark === -1 ? target : target.slice(0, mark)
    if (![discovery, registration, authorization, tokenEndpoint, revocation].includes(path)) return false
    if (target.length > maxBody) {
      json(res, 414, {error: 'invalid_request'})
      return true
    }
    const methods = path === authorization ? ['GET', 'POST'] : [path === discovery ? 'GET' : 'POST']
    if (!methods.includes(req.method)) {
      json(res, 405, {error: 'invalid_request'}, {allow: methods.join(', ')})
      return true
    }
    if (requests >= maxRequests) {
      json(res, 429, {error: 'temporarily_unavailable'})
      return true
    }
    requests++
    try {
      const query = mark === -1 ? '' : target.slice(mark + 1)
      if (path === authorization && req.method === 'GET') {
        beginConsent(res, parameters(query))
        return true
      }
      if (query || (path !== authorization && req.headers.origin)) throw new OAuthError('invalid_request')
      if (path === authorization) {
        await confirmConsent(req, res)
        return true
      }
      if (path === registration) await register(req, res)
      else if (path === tokenEndpoint || path === revocation) await tokenRequest(req, res, path)
      else json(res, 200, {
        issuer: origin,
        authorization_response_iss_parameter_supported: true,
        authorization_endpoint: origin + authorization,
        token_endpoint: origin + tokenEndpoint,
        registration_endpoint: origin + registration,
        revocation_endpoint: origin + revocation,
        token_endpoint_auth_methods_supported: ['none'],
        revocation_endpoint_auth_methods_supported: ['none'],
        code_challenge_methods_supported: ['S256'],
        grant_types_supported: grantTypes,
        response_types_supported: ['code'],
        scopes_supported: ['mcp']
      })
    } catch (error) {
      if (error instanceof OAuthError) json(res, error.status, {error: error.message})
      else json(res, 503, {error: 'temporarily_unavailable'})
    } finally {
      requests--
    }
    return true
  }

  if (state.grant && !liveGrant()) await expire()
  else await publishGrant(liveGrant())
  return {
    handle, introspect, renew, expire,
    grantId: async () => {
      await saving
      return liveGrant()?.id
    },
    active: () => Boolean(liveGrant()),
    approve: async (handle, ceiling, idleExpiry) => decide(handle, 'approved', ceiling, idleExpiry),
    deny: async handle => decide(handle, 'denied')
  }
}
