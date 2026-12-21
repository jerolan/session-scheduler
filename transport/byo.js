import { Resolver } from 'node:dns/promises'
import https from 'node:https'
import { BlockList, isIP } from 'node:net'

export function validateResource(value, trialResource) {
  const invalid = () => new TypeError('Expected a stable public HTTPS MCP URL ending in /mcp')
  if (typeof value !== 'string') throw invalid()
  const input = value.trim()
  if (!/^https:\/\/[^\s/\\?#@%]+\/mcp$/iu.test(input)) throw invalid()
  if (!URL.canParse(input)) throw invalid()
  const url = new URL(input)
  if (url.port || url.pathname !== '/mcp') throw invalid()

  const hostname = url.hostname.replace(/\.$/, '')
  const labels = hostname.split('.')
  const temporary = hostname === 'trycloudflare.com' || hostname.endsWith('.trycloudflare.com')
  if (temporary && (input !== trialResource || !/^https:\/\/[a-z0-9-]+\.trycloudflare\.com\/mcp$/.test(input))) throw invalid()
  if (isIP(hostname) || labels.length < 2 || hostname.length > 253 ||
      !labels.every(label => /^[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?$/i.test(label)) ||
      /(?:^|\.)(?:localhost|local|internal|home\.arpa|onion)$/.test(hostname)) {
    throw invalid()
  }
  return `https://${hostname}/mcp`
}

const nonPublic = new BlockList()
// IANA special-purpose ranges and multicast/reserved space. On IPv6, require
// global unicast and exclude special-purpose, transition and documentation ranges.
for (const [address, prefix] of [
  ['0.0.0.0', 8], ['10.0.0.0', 8], ['100.64.0.0', 10], ['127.0.0.0', 8],
  ['169.254.0.0', 16], ['172.16.0.0', 12], ['192.0.0.0', 24], ['192.0.2.0', 24],
  ['192.88.99.0', 24], ['192.168.0.0', 16], ['198.18.0.0', 15], ['198.51.100.0', 24],
  ['203.0.113.0', 24], ['224.0.0.0', 3]
]) nonPublic.addSubnet(address, prefix)
for (const [address, prefix] of [
  ['2001::', 23], ['2001:db8::', 32], ['2002::', 16], ['3fff::', 20]
]) nonPublic.addSubnet(address, prefix, 'ipv6')
const publicIPv6 = new BlockList()
publicIPv6.addSubnet('2000::', 3, 'ipv6')

function isPublic({address, family}) {
  if (isIP(address) !== family) return false
  if (family === 4) return !nonPublic.check(address)
  return publicIPv6.check(address, 'ipv6') && !nonPublic.check(address, 'ipv6')
}

async function pinnedLookup(hostname, signal) {
  const resolver = new Resolver()
  const cancel = () => resolver.cancel()
  const records = async (query, family) => {
    try {
      return (await query).map(address => ({address, family}))
    } catch (error) {
      if (['ENODATA', 'ENOTFOUND'].includes(error.code)) return []
      throw error
    }
  }
  signal.throwIfAborted()
  signal.addEventListener('abort', cancel, {once: true})
  try {
    const answers = (await Promise.all([
      records(resolver.resolve4(hostname), 4), records(resolver.resolve6(hostname), 6)
    ])).flat()
    if (!answers.length || !answers.every(isPublic)) throw new Error('No public DNS route')

    // Keep the original hostname for Host and TLS; only the TCP addresses are pinned.
    return (name, options, callback) => {
      const candidates = answers.filter(({family}) => !options.family || family === options.family)
      if (name !== hostname || !candidates.length) return callback(new Error('No pinned DNS route'))
      if (options.all) return callback(null, candidates)
      const [{address, family}] = candidates
      callback(null, address, family)
    }
  } finally {
    signal.removeEventListener('abort', cancel)
    resolver.cancel()
  }
}

function request(origin, lookup, signal, path, body) {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted()
    const req = https.request({
      hostname: origin.hostname, servername: origin.hostname, port: 443, path,
      method: body ? 'POST' : 'GET', agent: false, lookup, signal, rejectUnauthorized: true,
      headers: body ? {
        'accept': 'application/json, text/event-stream', 'content-type': 'application/json',
        'content-length': Buffer.byteLength(body)
      } : {'accept': 'application/json'}
    }, response => {
      if ([408, 429].includes(response.statusCode) || (response.statusCode >= 500 && response.statusCode < 600)) {
        response.destroy()
        reject(new Error("HTTPS gateway unavailable"))
      } else resolve(response)
    })
    req.on('error', reject)
    req.end(body)
  })
}

async function readJson(response) {
  if (response.statusCode !== 200 ||
      response.headers['content-type']?.split(';')[0].trim().toLowerCase() !== 'application/json') {
    response.destroy()
    return
  }
  const chunks = []
  let size = 0
  for await (const chunk of response) {
    size += chunk.length
    if (size > 16384) return
    chunks.push(chunk)
  }
  try { return JSON.parse(Buffer.concat(chunks).toString('utf8')) } catch { return }
}

function metadataPath(challenge, origin) {
  const bearer = /^Bearer[ \t]+(.+)$/i.exec(challenge ?? '')
  if (!bearer) return
  const parameter = /[ \t]*([\w-]+)[ \t]*=[ \t]*(?:"((?:[^"\\]|\\.)*)"|([\w.!#$%&'*+^`|~-]+))[ \t]*(,|$)/y
  const fields = new Map()
  let position = 0
  while (position < bearer[1].length) {
    parameter.lastIndex = position
    const match = parameter.exec(bearer[1])
    if (!match) return
    const [, key, quoted, token, separator] = match
    const name = key.toLowerCase()
    if (fields.has(name) || (separator && parameter.lastIndex === bearer[1].length)) return
    fields.set(name, quoted ?? token)
    position = parameter.lastIndex
  }
  const advertised = fields.get('resource_metadata')
  return ['/.well-known/oauth-protected-resource/mcp', '/.well-known/oauth-protected-resource']
    .find(path => advertised === origin.origin + path)
}

const initialize = JSON.stringify({jsonrpc: '2.0', id: 1, method: 'initialize', params: {
  protocolVersion: '2025-11-25', capabilities: {}, clientInfo: {name: 'Session Scheduler', version: '1.0'}
}})

export async function probeResource(resource, nonce, trialResource) {
  try {
    resource = validateResource(resource, trialResource)
  } catch {
    return 'unreachable'
  }
  if (typeof nonce !== 'string' || !/^[a-z\d_-]{1,128}$/i.test(nonce)) return 'wrong_ingress'

  const origin = new URL(resource)
  const signal = AbortSignal.timeout(8000)
  try {
    const lookup = await pinnedLookup(origin.hostname, signal)
    const send = (path, body) => request(origin, lookup, signal, path, body)
    const proof = await readJson(await send(`/.well-known/session-scheduler/${nonce}`))
    if (proof?.nonce !== nonce) return 'wrong_ingress'

    const mcp = await send('/mcp', initialize)
    const discovery = mcp.statusCode === 401 && metadataPath(mcp.headers['www-authenticate'], origin)
    mcp.destroy()
    if (!discovery) return 'auth_failed'
    const metadata = await readJson(await send(discovery))
    return metadata?.resource === resource ? 'verified' : 'auth_failed'
  } catch (error) {
    return /^(?:ERR_TLS_|ERR_SSL_|CERT_|UNABLE_TO_|SELF_SIGNED_|DEPTH_ZERO_|EPROTO)/.test(error.code)
      ? 'tls_failed' : 'unreachable'
  }
}
