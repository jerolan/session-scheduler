import { createServer } from 'node:http'

export const grantLifetime = 30 * 86400
export function authorized(claims, config) {
  const now = Date.now() / 1000
  const audiences = [claims?.aud].flat()
  return claims?.active === true && claims.iss === config.issuer &&
    claims.sub === config.subject && claims.client_id === config.clientId &&
    audiences.includes(config.resource) && claims.token_type?.toLowerCase() === 'bearer' &&
    Number.isSafeInteger(claims.exp) && claims.exp > now &&
    (claims.nbf === undefined || (Number.isSafeInteger(claims.nbf) && claims.nbf <= now)) &&
    typeof claims.scope === 'string' && claims.scope.split(' ').includes('mcp')
}

export function ingress(config, introspect, forward, report = () => {}, routes) {
  const metadata = '/.well-known/oauth-protected-resource/mcp'
  return createServer({requestTimeout:15000,headersTimeout:10000}, async (req, res) => {
    const reply = (code, body = '') => {
      res.writeHead(code, {'content-type': 'application/json', 'cache-control': 'no-store'})
      res.end(body)
    }
    if (routes && req.url !== '/mcp') {
      try { if (await routes(req,res)) return }
      catch { if (!res.headersSent) reply(400); else res.destroy(); return }
    }
    if (req.headers.origin) return reply(403)
    if (config.issuer && req.method === 'GET' &&
        [metadata, '/.well-known/oauth-protected-resource'].includes(req.url)) {
      return reply(200, JSON.stringify({
        resource: config.resource, authorization_servers: [config.issuer],
        scopes_supported: ['mcp'], bearer_methods_supported: ['header']
      }))
    }
    if (req.url !== '/mcp') return reply(404)
    if (req.method !== 'POST') return reply(405)
    try {
      const token = /^Bearer ([A-Za-z0-9._~+/-]+=*)$/i.exec(req.headers.authorization)?.[1]
      const chunks = []
      let size = 0
      for await (const part of req) {
        size += part.length
        if (size > 1048576) return reply(413)
        chunks.push(part)
      }
      const claims = token && await introspect(token)
      if (!authorized(claims, config)) {
        report(config.issuer && !req.headers.authorization ? 'oauth_challenge' : 'denied')
        res.setHeader('www-authenticate', config.issuer ?
          'Bearer resource_metadata="' + new URL(metadata, config.resource) + '", scope="mcp"' +
            (token ? ', error="invalid_token"' : '') : 'Bearer')
        return reply(401)
      }
      if (req.headers['content-type']?.split(';')[0].trim().toLowerCase() !== 'application/json') return reply(415)
      let request
      try { request = JSON.parse(Buffer.concat(chunks).toString()) } catch { return reply(400) }
      if (request?.jsonrpc !== '2.0' || typeof request.method !== 'string') return reply(400)
      const response = await forward(request, req.headers["mcp-protocol-version"], claims, token)
      const body = await response.text()
      if (response.ok) {
        report('accepted')
        const tool = request.method === 'tools/call' && request.params?.name
        if (tool === 'list_sessions' || tool === 'confirm_event') {
          const result = JSON.parse(body)?.result
          if (result?.isError === false) {
            const value = JSON.parse(result.content[0].text)
            if (tool === 'list_sessions' && Array.isArray(value)) report('read_verified')
            if (tool === 'confirm_event' && value?.confirmed === true) report('acknowledged')
          }
        }
        const completion = request.params?.name === 'turn.completed'
        if (completion && request.method === 'events/unsubscribe' && JSON.parse(body)?.result) report('unsubscribed')
        if (completion && request.method === 'events/subscribe') {
          report(JSON.parse(body)?.result?.id ? 'subscribed' : 'subscription_failed')
        }
      } else report('core_rejected')
      reply(response.status, body)
    } catch {
      report('unavailable')
      reply(503)
    }
  })
}
