import { createHmac, createHash, randomBytes, timingSafeEqual } from 'node:crypto'
import { readFile, writeFile, rename } from 'node:fs/promises'
import { join } from 'node:path'
import { createServer } from 'node:http'
import { CredentialError, identityStore } from './profile.js'
import { authorized, ingress, grantLifetime } from './ingress.js'


const digest = value => createHash('sha256').update(value).digest('hex')
const listen = (server, port) => new Promise((resolve,reject) => {
  server.once('error',reject)
  server.listen(port,'127.0.0.1',()=>resolve(server.address().port))
})
const strict = () => ({redirect:'error',signal:AbortSignal.timeout(4500)})
export const credentialName = (mode, config) => mode === 'secure' ? 'secure' :
  'introspection-'+digest(JSON.stringify([config.issuer,config.introspectionClient]))

async function credential(vault, report, minimum) {
  try {
    const value = await vault.getPassword()
    if (value && value.length >= minimum) return value
  } catch { /* Do not expose native keyring errors. */ }
  report('credential_required')
  throw Error()
}

export function openIssuer(config) {
  for (const value of [config.issuer,config.clientId,config.subject,config.introspectionClient]) {
    if (typeof value !== 'string' || !value.trim()) throw Error()
  }
  const issuer = new URL(config.issuer)
  if (issuer.protocol !== 'https:' || issuer.username || issuer.password || issuer.search || issuer.hash) throw Error()
  return issuer
}

export async function oauth(config, vault, report = ()=>{}) {
  let issuer
  try { issuer = openIssuer(config) } catch { throw invalidConfig() }
  const secret = await credential(vault, report, 1)
  const metadataURL = new URL('/.well-known/oauth-authorization-server'+issuer.pathname.replace(/\/$/,''),issuer)
  const discovery = await fetch(metadataURL,strict())
  if (!discovery.ok) throw Error()
  const metadata = await discovery.json()
  const supports = (values, value) => Array.isArray(values) && values.includes(value)
  if (metadata.issuer !== config.issuer ||
      !supports(metadata.code_challenge_methods_supported,'S256') ||
      !supports(metadata.response_types_supported,'code') ||
      !supports(metadata.grant_types_supported,'authorization_code') ||
      !supports(metadata.grant_types_supported,'refresh_token')) throw Error()
  for (const name of ['authorization_endpoint','token_endpoint','revocation_endpoint','introspection_endpoint']) {
    const endpoint = new URL(metadata[name])
    if (endpoint.protocol !== 'https:' || endpoint.username || endpoint.password || endpoint.hash) throw Error()
    // Only introspection receives the scheduler's client secret.
    if (name === 'introspection_endpoint' && endpoint.origin !== issuer.origin) throw Error()
  }
  // ChatGPT selects its redirect from the issuer's advertised capabilities.
  report(metadata.authorization_response_iss_parameter_supported === true ?
    'callback_stable' : 'callback_specific')
  const basic = Buffer.from(config.introspectionClient+':'+secret).toString('base64')
  return async token => {
    const result = await fetch(metadata.introspection_endpoint,{
      ...strict(),method:'POST',headers:{authorization:'Basic '+basic},
      body:new URLSearchParams({token,token_type_hint:'access_token'})
    })
    if (!result.ok) throw Error()
    const claims = await result.json()
    if (claims.code_challenge_method !== 'S256' || typeof claims.grant_id !== 'string' || !claims.grant_id.trim()) return {active:false}
    return claims
  }
}

function deliveryGuard({key, permit, report}) {
  return createServer(async (req,res)=>{
    if (req.method !== 'POST' || req.url !== '/permit' || Number(req.headers['content-length']) > 1024) {
      res.writeHead(403).end()
      return
    }
    try {
      let body = ''
      for await (const chunk of req) {
        body+=chunk
        if (body.length > 1024) throw Error()
      }
      const id = JSON.parse(body).grant
      if (!/^[a-f0-9]{64}$/.test(id)) throw Error()
      if (!await permit(id)) {
        report('denied')
        res.writeHead(403).end()
        return
      }
      res.end(createHmac('sha256',key).update(body).digest('hex'))
    } catch { res.writeHead(503).end() }
  })
}

function accessEntryName(mode, config, id) {
  return 'access-'+digest(JSON.stringify([
    mode, config.issuer, config.clientId, config.introspectionClient, config.resource, config.subject, id
  ]))
}

async function withdrawGrant(port, key, id) {
  if (!/^[a-f0-9]{64}$/.test(id)) throw Error('Invalid saved grant')
  const response = await fetch('http://127.0.0.1:'+port+'/revoke-grant', {
    ...strict(),method:'POST',headers:{authorization:'Bearer '+key,'content-type':'application/json'},
    body:JSON.stringify({grant:id})
  })
  if (!response.ok || (await response.json()).revoked !== true) throw Error('Core did not confirm revocation')
}

// Run in a fresh process after stopping ingress. Every step is repeatable;
// keep the grant marker until the core and credential store have both finished.
export async function cleanupRevocation({directory,port,key}, config, vault) {
  const {mode,generation} = config
  if (!['open','https','secure'].includes(mode) || !/^[a-f0-9]{32}$/.test(generation)) throw Error()
  const grantEntry = vault('grant-'+generation)
  const id = await grantEntry.getPassword()
  if (id != null) await withdrawGrant(port,key,id)
  if (mode === 'secure') {
    await vault('secure-'+generation).deletePassword()
  } else {
    let resource
    if (mode === 'open') {
      try { resource = 'https://'+await readFile(join(directory,'published-host'),'utf8')+'/mcp' }
      catch (error) { if (error.code !== 'ENOENT' || id != null) throw error }
    } else {
      const {validateResource} = await import('./byo.js')
      // Derive the stored name even for a disposable trial. No probe runs here.
      try { resource = validateResource(config.resource,config.resource) }
      catch (error) { if (id != null) throw error }
    }
    if (resource) {
      const {clearIssuerGrant} = await import('./issuer.js')
      const issuer = new URL(resource).origin
      if (id != null) await vault(accessEntryName(mode,{resource,issuer,clientId:'chatgpt',subject:'local-owner'},id)).deletePassword()
      await clearIssuerGrant(resource,generation,vault)
    }
  }
  if (id != null) await grantEntry.deletePassword()
}

export async function start(args, config, vault, report, create) {
  // Distinguish keyring failures from network errors without exposing native errors.
  const credentials = name => {
    let entry
    const call = async (method,...args) => {
      try {
        entry ??= vault(name)
        return await entry[method](...args)
      }
      catch { throw new CredentialError() }
    }
    return {
      getPassword:()=>call('getPassword'),
      setPassword:value=>call('setPassword',value),
      deletePassword:()=>call('deletePassword'),
    }
  }
  try { return await startService(args,config,credentials,report,create) }
  catch (error) {
    if (error instanceof CredentialError) report('credential_required')
    if (error?.code === 'EADDRINUSE') report('port_in_use')
    throw error
  }
}

const invalidConfig = () => Object.assign(Error(), {code:'configuration_failed'})

async function startService({directory,mode,port,key,guardPort,trialResource}, config, vault, report, create) {
  if (!config || !['open','https','secure'].includes(mode)) throw invalidConfig()
  const managed = /^[a-f0-9]{32}$/.test(config.generation ?? '')
  const generation = config.generation
  const own = mode === 'https'
  if (own && !managed) throw invalidConfig()
  const grant = claims => digest(JSON.stringify([mode,config.resource,config.issuer,config.subject,config.clientId,claims.grant_id]))
  let issuer, probe, nonce, lastGrant
  const controls = {}
  const accessEntry = id => vault(accessEntryName(mode,config,id))
  const grantEntry = () => vault('grant-'+generation)
  let grantWork = Promise.resolve()
  function serializeGrant(operation) {
    const result = grantWork.then(operation)
    grantWork = result.catch(()=>{})
    return result
  }
  async function forget() {
    const id = lastGrant ?? await grantEntry().getPassword()
    if (!id) return
    await withdrawGrant(port,key,id)
    if (!secure) await accessEntry(id).deletePassword()
    await grantEntry().deletePassword()
    lastGrant = undefined
  }
  // A failed withdrawal leaves the grant marker in the vault. Never retry
  // against a new grant that has already replaced it.
  let cleanupPending = false
  function retireOAuth(retry = false) {
    return serializeGrant(async()=>{
      if (retry && !cleanupPending) return
      try {
        await forget()
        cleanupPending = false
      } catch {
        cleanupPending = true
        report('cleanup_pending')
      }
    })
  }
  const secure = mode === 'secure'
  const publishGrant = async current => {
    const path = join(directory,'oauth-grant.json')
    const data = current ? {generation, grant:grant({grant_id:current.id}),
      runtimeModeCeiling:current.runtimeModeCeiling, expiresAt:current.expires} : {revoked:true}
    await writeFile(path+'.new',JSON.stringify(data),{mode:0o600})
    await rename(path+'.new',path)
    if (current?.expires) report('deadline_changed')
  }
  const idleSecure = managed && secure && config.idleExpiry === true
  const ceiling = config.runtimeModeCeiling
  const now = () => Math.floor(Date.now()/1000)
  let secureGrant
  async function expireSecure() {
    if (!secureGrant.retired && secureGrant.expires > now()) return false
    if (!secureGrant.retired) {
      await publishGrant(null)
      secureGrant.retired = true
      report('revoked')
    }
    if (!secureGrant.cleaned) await forget()
    secureGrant.cleaned = true
    return true
  }
  let client
  let introspect
  let secureBearer
  if (secure) {
    if (config.port === config.readyPort || ![config.port,config.readyPort].every(p=>Number.isInteger(p) && p>0 && p<=65535)) throw invalidConfig()
    if (managed && (typeof config.platformWorkspace !== "string" || !config.platformWorkspace.trim())) throw invalidConfig()
    config = {port:config.port, readyPort:config.readyPort, resource:'secure',subject:'secure',clientId:'secure'}
    const entry = vault(managed ? 'secure-'+generation : 'secure')
    const fresh = managed && !await entry.getPassword()
    if (fresh) await entry.setPassword(randomBytes(32).toString('hex'))
    const bearer = await credential(entry, report, 32)
    secureBearer = bearer
    if (idleSecure) {
      const id = digest(bearer)
      let expires = now() + grantLifetime
      if (!fresh) {
        const saved = JSON.parse(await readFile(join(directory,'oauth-grant.json'),'utf8'))
        expires = saved.generation === generation && saved.grant === grant({grant_id:id}) &&
          Number.isSafeInteger(saved.expiresAt) ? saved.expiresAt : 0
      }
      secureGrant = {id,expires,runtimeModeCeiling:ceiling}
      if (!await expireSecure()) await publishGrant(secureGrant)
    }
    const expected = Buffer.from(digest(bearer))
    introspect = async token => ({
      active: (!idleSecure || !await serializeGrant(expireSecure)) && timingSafeEqual(Buffer.from(digest(token)),expected),aud:config.resource,
      sub:config.subject,client_id:config.clientId,iss:config.issuer,
      token_type:'bearer',scope:'mcp',exp:Math.floor(Date.now()/1000)+60,grant_id:digest(bearer)
    })
  } else {
    if (own) {
      const byo = await import('./byo.js')
      try { config.resource = byo.validateResource(config.resource,trialResource) }
      catch { throw invalidConfig() }
      probe = byo.probeResource
      nonce = randomBytes(24).toString('hex')
    } else {
      if (!managed) introspect = await oauth(config,vault(credentialName(mode,config)),report)
      const path = join(directory,'published-host')
      let pinned
      if (managed) {
        try { pinned = await readFile(path,'utf8') }
        catch (e) { if (e.code !== 'ENOENT') throw e }
      }
      const store = await identityStore(directory,vault('identity'))
      const saved = await store.load()
      if (pinned !== undefined && (!saved || saved.hostname !== pinned)) {
        report('identity_missing')
        throw Error()
      }
      client = create({store,api:'https://opentunnel.xyz'})
      const identity = await client.tunnel.ensure()
      if (pinned !== undefined && identity.hostname !== pinned) {
        report('identity_missing')
        throw Error()
      }
      if (managed && pinned === undefined) await writeFile(path,identity.hostname,{flag:'wx',mode:0o600})
      config.resource = 'https://'+identity.hostname+'/mcp'
    }
    if (managed) {
      const {createIssuer} = await import('./issuer.js')
      // Only a committed OAuth grant supplies a ceiling. Keep route revocation
      // independent so an exchange cannot overwrite a concurrent desktop revoke.
      issuer = await createIssuer({config,vault,publishGrant,report:status=>{
        if (status === 'revoked') retireOAuth()
        report(status)
      }})
      if (issuer.active()) report('authorized')
      else await retireOAuth()
      introspect = token=>issuer.introspect(token)
      controls.approve = (handle,ceiling,idleExpiry)=>issuer.approve(handle,ceiling,idleExpiry)
      controls.deny = handle=>issuer.deny(handle)
    }
    report('url '+config.resource)
  }

  const grants = new Map()
  const permit = async id => {
    if (issuer) {
      const liveId = await issuer.grantId()
      return liveId !== undefined && grant({grant_id:liveId}) === id
    }
    // Never call back into core revocation while core waits on this delivery check.
    if (idleSecure) return !secureGrant.retired && secureGrant.expires > now() && grant({grant_id:secureGrant.id}) === id
    const credential = secureBearer ?? grants.get(id) ?? await accessEntry(id).getPassword()
    if (!credential) throw Error()
    const claims = await introspect(credential)
    return authorized(claims, config) && grant(claims) === id
  }
  const guard = deliveryGuard({key, permit, report})
  await listen(guard,guardPort)
  const gateway = ingress(config, introspect, async (request,version,claims,token)=>{
    if (issuer) await issuer.renew(claims.grant_id)
    const id = grant(claims)
    if (managed) await serializeGrant(async()=>{
      if (idleSecure) {
        if (await expireSecure()) throw Error('Inactive grant')
        const next = {...secureGrant,expires:now()+grantLifetime}
        await publishGrant(next)
        secureGrant = next
      }
      if (lastGrant === id) return
      const saved = lastGrant ?? await grantEntry().getPassword()
      if (saved != null && saved !== id) await forget()
      await grantEntry().setPassword(id)
      cleanupPending = false
      lastGrant = id
    })
    if (!secure && !managed && grants.get(id) !== token) {
      await accessEntry(id).setPassword(token)
      grants.set(id,token)
    }
    if (((issuer || idleSecure) && request.method==='tools/call') || ['events/subscribe','events/unsubscribe'].includes(request.method) ||
        (request.method==='tools/call' && request.params?.name==='confirm_event')) {
      request.params = {...request.params,_schedulerGrant:grant(claims)}
    }
    const headers = {authorization:'Bearer '+key,'content-type':'application/json'}
    if (version) headers['mcp-protocol-version']=version
    return fetch('http://127.0.0.1:'+port+'/mcp',{
      method:'POST',redirect:'error',headers,body:JSON.stringify(request),signal:AbortSignal.timeout(60000)
    })
  },report,async (req,res)=>{
    if (nonce && req.method === 'GET' && req.url === '/.well-known/session-scheduler/'+nonce) {
      res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'})
      res.end(JSON.stringify({nonce}))
      return true
    }
    return issuer ? issuer.handle(req,res) : false
  })
  const local = await listen(gateway,secure || own ? config.port : 0).catch(e=>{guard.close();throw e})
  if (issuer || idleSecure) {
    const expire = async () => {
      if (!issuer) return serializeGrant(expireSecure)
      if (cleanupPending) await retireOAuth(true)
      await issuer.expire()
    }
    let checking = false
    const timer = setInterval(async()=>{
      if (checking) return
      checking = true
      try { await expire() }
      catch { report('cleanup_pending') }
      finally { checking = false }
    },1000)
    gateway.once('close',()=>clearInterval(timer))
  }
  if (own) {
    let latest = 0
    const check = async()=>{
      const attempt = ++latest
      const result = await probe(config.resource,nonce,trialResource)
      if (attempt === latest) report(result)
    }
    await check()
    return {...controls,check,close:()=>{gateway.close();guard.close()}}
  }
  if (secure) {
    let timer, latest = 0, delay = 1000
    const readiness = async () => {
      const attempt = ++latest
      let ready = false
      try {
        ready = (await fetch('http://127.0.0.1:'+config.readyPort+'/readyz', strict())).ok
      } catch { /* Retry when the local tunnel client is offline. */ }
      if (attempt !== latest) return
      report(ready?'connected':'disconnected')
      timer = setTimeout(readiness, ready ? 10000 : delay)
      delay = ready ? 1000 : Math.min(delay*2,60000)
    }
    const check = () => {
      clearTimeout(timer)
      delay = 1000
      return readiness()
    }
    await check()
    return {...controls,check,close:()=>{
      ++latest
      clearTimeout(timer)
      gateway.close()
      guard.close()
    }}
  } else {
    const connection = await client.tunnel.connect({
      routes:{'@':'127.0.0.1:'+local},onRouteConflict:'fail',
      onEvent:event=>{if (['connected','reconnecting','disconnected'].includes(event.type)) report(event.type)}
    })
    const closed = connection.closed.finally(()=>{
      gateway.close()
      guard.close()
    })
    return {...controls,closed,close:async()=>{
      await connection.close()
      await closed
    }}
  }
}
