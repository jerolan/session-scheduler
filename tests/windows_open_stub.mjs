// Only installed into a temporary copy of the app in windows_open_restart.mjs.
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'

const issuer = 'https://issuer.invalid'
const localFetch = globalThis.fetch
globalThis.fetch = async url => {
  assert.equal(String(url),issuer+'/.well-known/oauth-authorization-server')
  return Response.json({
    issuer, authorization_endpoint:issuer+'/authorize', token_endpoint:issuer+'/token',
    revocation_endpoint:issuer+'/revoke', introspection_endpoint:issuer+'/introspect',
    code_challenge_methods_supported:['S256'], response_types_supported:['code'],
    grant_types_supported:['authorization_code','refresh_token']
  })
}

export function create({store}) {
  return {tunnel:{
    async ensure() {
      const saved = await store.load('default')
      if (saved) return saved
      const identity = {hostname:randomUUID()+'.invalid',certificateExpiry:new Date(Date.now()+600000)}
      await store.save('default',identity)
      return identity
    },
    async connect({routes,onEvent}) {
      assert.match(routes['@'],/^127\.0\.0\.1:[0-9]+$/)
      const response = await localFetch('http://'+routes['@']+'/mcp',{
        method:'POST', redirect:'error', signal:AbortSignal.timeout(2000)
      })
      assert.equal(response.status,401)
      onEvent({type:'connected'})
      return {closed:new Promise(()=>{}),close:async()=>{}}
    }
  }}
}
