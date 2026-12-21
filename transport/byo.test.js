import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { Resolver } from 'node:dns/promises'
import { EventEmitter } from 'node:events'
import https from 'node:https'
import { Readable } from 'node:stream'
import { probeResource, validateResource } from './byo.js'

test('canonicalizes a stable HTTPS MCP resource', () => {
  assert.equal(validateResource(' https://Mcp.Example.COM:443/mcp '), 'https://mcp.example.com/mcp')
  assert.equal(validateResource('https://agent.tailnet.ts.net/mcp'), 'https://agent.tailnet.ts.net/mcp')
})

test('rejects resources with unstable hosts, local addresses, credentials or non-MCP paths', () => {
  for (const value of [null, 'http://mcp.example.com/mcp', 'https://localhost/mcp',
    'https://node.local/mcp', 'https://127.0.0.1/mcp', 'https://[::1]/mcp',
    'https://100.100.100.100/mcp', 'https://demo.trycloudflare.com/mcp',
    'https://user:password@mcp.example.com/mcp', 'https://mcp.example.com/mcp?key=sample',
    'https://mcp.example.com/mcp?', 'https://mcp.example.com/mcp#', 'https://mcp.example.com:9443/mcp',
    'https://mcp.example.com/MCP', 'https://mcp.example.com/mcp/doctor', 'https://mcp.example.com/other/../mcp',
    'https://mcp.example.com\\mcp']) {
    assert.throws(() => validateResource(value), /HTTPS MCP/)
  }
})

const resource = 'https://agent.tailnet.ts.net/mcp'
const nonce = 'test-nonce_1'
const proofPath = '/.well-known/session-scheduler/test-nonce_1'
const metadataPath = '/.well-known/oauth-protected-resource/mcp'
const challenge = `Bearer resource_metadata="https://agent.tailnet.ts.net${metadataPath}", scope="mcp"`

function json(statusCode, body) {
  return {statusCode, headers: {'content-type': 'application/json'}, body: JSON.stringify(body)}
}

function mockNetwork(t, {ipv4 = ['93.184.215.14'], ipv6 = [], replies = []} = {}) {
  t.mock.method(Resolver.prototype, 'resolve4', async () => ipv4)
  t.mock.method(Resolver.prototype, 'resolve6', async () => ipv6)
  const requests = []
  t.mock.method(https, 'request', (options, callback) => {
    const request = new EventEmitter()
    const reply = replies[requests.length]
    request.end = body => {
      requests.push({options, body})
      queueMicrotask(() => {
        if (reply instanceof Error || !reply) {
          request.emit('error', reply ?? new Error('Unexpected request'))
          return
        }
        const response = Readable.from(reply.body === undefined ? [] : [Buffer.from(reply.body)])
        response.statusCode = reply.statusCode
        response.headers = reply.headers ?? {}
        callback(response)
      })
    }
    return request
  })
  return requests
}

test('verifies a public Funnel only after a matching ingress nonce and MCP protected resource', async t => {
  const requests = mockNetwork(t, {ipv6: ['2606:4700::1111'], replies: [
    json(200, {nonce}), {statusCode: 401, headers: {'www-authenticate': challenge}},
    json(200, {resource})
  ]})
  assert.equal(await probeResource(resource, nonce), 'verified')
  assert.deepEqual(requests.map(({options}) => [options.method, options.path]), [
    ['GET', proofPath], ['POST', '/mcp'], ['GET', metadataPath]
  ])
  assert.equal(JSON.parse(requests[1].body).method, 'initialize')
  for (const {options} of requests) {
    assert.equal(options.hostname, 'agent.tailnet.ts.net')
    assert.equal(options.servername, 'agent.tailnet.ts.net')
    assert.equal(options.agent, false)
    assert.equal(options.rejectUnauthorized, true)
    assert.ok(options.signal instanceof AbortSignal)
    assert.equal(options.signal, requests[0].options.signal)
    assert.equal(options.headers?.authorization, undefined)
    const pinned = await new Promise((resolve, reject) => {
      options.lookup(options.hostname, {all: true}, (error, addresses) => {
        if (error) reject(error)
        else resolve(addresses)
      })
    })
    assert.deepEqual(pinned, [{address: '93.184.215.14', family: 4}, {address: '2606:4700::1111', family: 6}])
  }
})

test('rejects private and mixed DNS answers before sending any request', async t => {
  const cases = [
    ['private Tailscale Serve', ['100.105.4.8'], []],
    ['mixed public and loopback', ['93.184.215.14', '127.0.0.1'], []],
    ['mixed public and IPv6 unique local', ['93.184.215.14'], ['fd7a:115c:a1e0::1']],
    ['IPv6 link local', [], ['fe80::1']],
    ['IPv4-mapped IPv6', [], ['::ffff:192.168.1.1']],
    ['no DNS records', [], []]
  ]
  for (const [name, ipv4, ipv6] of cases) {
    await t.test(name, async t => {
      const requests = mockNetwork(t, {ipv4, ipv6})
      assert.equal(await probeResource(resource, nonce), 'unreachable')
      assert.equal(requests.length, 0)
    })
  }
})

test('distinguishes TLS errors, network failure, and a total probe timeout', async t => {
  for (const [code, expected] of [
    ['ERR_TLS_CERT_ALTNAME_INVALID', 'tls_failed'], ['CERT_HAS_EXPIRED', 'tls_failed'],
    ['ECONNREFUSED', 'unreachable']
  ]) {
    await t.test(code, async t => {
      const failure = Object.assign(new Error('fixture failure'), {code})
      mockNetwork(t, {replies: [failure]})
      assert.equal(await probeResource(resource, nonce), expected)
    })
  }
  await t.test('timeout cancels outstanding DNS without making an HTTPS request', async t => {
    const deadline = new AbortController()
    t.mock.method(AbortSignal, 'timeout', () => deadline.signal)
    const requests = mockNetwork(t)
    let rejectDns
    const pending = new Promise((resolve, reject) => { rejectDns = reject })
    t.mock.method(Resolver.prototype, 'resolve4', () => pending)
    t.mock.method(Resolver.prototype, 'cancel', () => rejectDns(new Error('cancelled')))
    const result = probeResource(resource, nonce)
    deadline.abort()
    assert.equal(await result, 'unreachable')
    assert.equal(requests.length, 0)
  })
})

test('requires the exact nonce from the ingress and never follows its redirects', async t => {
  for (const [name, proof] of [
    ['other Scheduler instance', json(200, {nonce: 'another-nonce'})],
    ['non-JSON body', {statusCode: 200, headers: {'content-type': 'text/html'}, body: '{"nonce":"test-nonce_1"}'}],
    ['oversized body', json(200, {nonce, excess: 'x'.repeat(16384)})],
    ['redirect', {statusCode: 302, headers: {location: `https://elsewhere.example.com${proofPath}`}}]
  ]) {
    await t.test(name, async t => {
      const requests = mockNetwork(t, {replies: [proof]})
      assert.equal(await probeResource(resource, nonce), 'wrong_ingress')
      assert.deepEqual(requests.map(({options}) => options.path), [proofPath])
    })
  }
  await t.test('invalid nonce cannot modify the proof request path', async t => {
    const requests = mockNetwork(t)
    assert.equal(await probeResource(resource, '../other'), 'wrong_ingress')
    assert.equal(requests.length, 0)
  })
})

test('rejects missing or mismatched MCP authentication without following redirects', async t => {
  const unsolicitedSuccess = json(200, {jsonrpc: '2.0', id: 1, result: {}})
  const cases = [
    ['unauthenticated MCP succeeds', unsolicitedSuccess, undefined],
    ['MCP redirects', {statusCode: 302, headers: {location: metadataPath}}, undefined],
    ['Basic challenge', {statusCode: 401, headers: {'www-authenticate': 'Basic realm="sample"'}}, undefined],
    ['challenge metadata on another host', {statusCode: 401, headers: {
      'www-authenticate': `Bearer resource_metadata="https://elsewhere.example.com${metadataPath}"`
    }}, undefined],
    ['metadata advertises another resource', {statusCode: 401, headers: {'www-authenticate': challenge}},
      json(200, {resource: 'https://elsewhere.example.com/mcp'})],
    ['metadata redirects', {statusCode: 401, headers: {'www-authenticate': challenge}},
      {statusCode: 302, headers: {location: '/not-followed'}}]
  ]
  for (const [name, mcp, metadata] of cases) {
    await t.test(name, async t => {
      const requests = mockNetwork(t, {replies: [json(200, {nonce}), mcp, metadata]})
      assert.equal(await probeResource(resource, nonce), 'auth_failed')
      const paths = [proofPath, '/mcp']
      if (metadata) paths.push(metadataPath)
      assert.deepEqual(requests.map(({options}) => options.path), paths)
    })
  }
})

test('a disposable Cloudflare test admits only its exact public resource and never changes the default',()=>{
  const trial='https://trial.trycloudflare.com/mcp'
  assert.equal(validateResource(trial,trial),trial)
  assert.throws(()=>validateResource('https://different.trycloudflare.com/mcp',trial))
  assert.throws(()=>validateResource('https://localhost/mcp','https://localhost/mcp'))
  assert.throws(()=>validateResource(trial))
})

for (const statusCode of [408, 429, 502, 503, 504]) {
  test(`HTTP ${statusCode} is retryable at every HTTPS probe step`, async t => {
    const proof = json(200, {nonce})
    const discovery = {statusCode: 401, headers: {'www-authenticate': challenge}}
    mockNetwork(t, {replies: [{statusCode}, proof, {statusCode}, proof, discovery, {statusCode}]})
    for (const step of ['nonce', 'MCP', 'metadata']) {
      assert.equal(await probeResource(resource, nonce), 'unreachable', step)
    }
  })
}

test('a manual HTTPS check supersedes a slower periodic probe', async t => {
  const {start} = await import('./service.js')
  const delayed = Promise.withResolvers()
  mockNetwork(t, {replies: [Object.assign(new Error(), {code: 'CERT_HAS_EXPIRED'})]})
  Resolver.prototype.resolve4.mock.mockImplementation(async () => [])
  const reports = []
  const directory = await mkdtemp(join(tmpdir(), "scheduler-"))
  t.after(() => rm(directory, {recursive: true, force: true}))
  const service = await start({directory, mode: 'https', guardPort: 0},
    {resource, port: 0, generation: 'a'.repeat(32)}, () => ({getPassword: async () => null}),
    event => reports.push(event))
  t.after(service.close)
  reports.length = 0
  Resolver.prototype.resolve4.mock.mockImplementationOnce(() => delayed.promise)
  const periodic = service.check()
  await service.check()
  delayed.resolve(['93.184.215.14'])
  await periodic
  assert.deepEqual(reports, ['unreachable'])
})
