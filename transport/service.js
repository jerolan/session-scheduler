import { createHmac, createHash, timingSafeEqual } from 'node:crypto'
import { createServer } from 'node:http'
import { identityStore } from './profile.js'
import { authorized, ingress } from './ingress.js'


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
  const issuer = openIssuer(config)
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

function deliveryGuard({key, secureBearer, grants, accessEntry, introspect, config, grant, report}) {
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
      const credential = secureBearer ?? grants.get(id) ?? await accessEntry(id).getPassword()
      if (!credential) throw Error()
      const claims = await introspect(credential)
      if (!authorized(claims, config) || grant(claims) !== id) {
        report('denied')
        res.writeHead(403).end()
        return
      }
      res.end(createHmac('sha256',key).update(body).digest('hex'))
    } catch { res.writeHead(503).end() }
  })
}

export async function start({directory,mode,port,key,guardPort}, config, vault, report, create) {
  if (!config || !['open','secure'].includes(mode)) throw Error()
  const secure = mode === 'secure'
  let client
  let introspect
  let secureBearer
  if (secure) {
    if (config.port === config.readyPort || ![config.port,config.readyPort].every(p=>Number.isInteger(p) && p>0 && p<=65535)) throw Error()
    config = {port:config.port, readyPort:config.readyPort, resource:'secure',subject:'secure',clientId:'secure'}
    const bearer = await credential(vault('secure'), report, 32)
    secureBearer = bearer
    const expected = Buffer.from(digest(bearer))
    introspect = async token => ({
      active: timingSafeEqual(Buffer.from(digest(token)),expected),aud:config.resource,
      sub:config.subject,client_id:config.clientId,iss:config.issuer,
      token_type:'bearer',scope:'mcp',exp:Math.floor(Date.now()/1000)+60,grant_id:digest(bearer)
    })
  } else {
    introspect = await oauth(config,vault(credentialName(mode,config)),report)
    const store = await identityStore(directory,vault('identity'))
    client = create({store,api:'https://opentunnel.xyz'})
    const identity = await client.tunnel.ensure()
    config.resource = 'https://'+identity.hostname+'/mcp'
    report('url '+config.resource)
  }

  const grant = claims => digest(JSON.stringify([mode,config.resource,config.issuer,config.subject,config.clientId,claims.grant_id]))
  const grants = new Map()
  const accessEntry = id => vault('access-'+digest(JSON.stringify([
    mode, config.issuer, config.clientId, config.introspectionClient, config.resource, config.subject, id
  ])))
  const guard = deliveryGuard({key, secureBearer, grants, accessEntry, introspect, config, grant, report})
  await listen(guard,guardPort)
  const gateway = ingress(config, introspect, async (request,version,claims,token)=>{
    const id = grant(claims)
    if (!secure && grants.get(id) !== token) {
      await accessEntry(id).setPassword(token)
      grants.set(id,token)
    }
    if (['events/subscribe','events/unsubscribe'].includes(request.method) ||
        (request.method==='tools/call' && request.params?.name==='confirm_event')) {
      request.params = {...request.params,_schedulerGrant:grant(claims)}
    }
    const headers = {authorization:'Bearer '+key,'content-type':'application/json'}
    if (version) headers['mcp-protocol-version']=version
    return fetch('http://127.0.0.1:'+port+'/mcp',{
      method:'POST',redirect:'error',headers,body:JSON.stringify(request),signal:AbortSignal.timeout(60000)
    })
  },report)
  const local = await listen(gateway,secure ? config.port : 0)
  if (secure) {
    const readiness = async () => {
      try {
        const check = await fetch('http://127.0.0.1:'+config.readyPort+'/readyz', strict())
        report(check.ok?'connected':'disconnected')
      } catch { report('disconnected') }
    }
    await readiness()
    const timer = setInterval(readiness,10000)
    return {close:()=>{clearInterval(timer);gateway.close();guard.close()}}
  } else {
    const connection = await client.tunnel.connect({
      routes:{'@':'127.0.0.1:'+local},onRouteConflict:'fail',
      onEvent:event=>{if (['connected','reconnecting','disconnected'].includes(event.type)) report(event.type)}
    })
    const closed = connection.closed.finally(()=>{
      gateway.close()
      guard.close()
    })
    return {closed,close:async()=>{
      await connection.close()
      await closed
    }}
  }
}
