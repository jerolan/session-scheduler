import { generateKeyPairSync, randomBytes } from 'node:crypto'
import { storage } from './storage.js'
import { createServer } from 'node:https'
import { once } from 'node:events'
import { Provider, errors } from 'oidc-provider'

const {tls, port, callback, fixtureBrowser} =
  await new Promise(resolve => process.once('message', resolve))
process.on('disconnect', () => process.exit())
const {Adapter, methods, settings} = storage(process.argv[2])
let identity = settings.find('identity')
if (!identity) {
  const {privateKey} = generateKeyPairSync('rsa', {modulusLength:2048})
  const random = () => randomBytes(32).toString('base64url')
  identity = {jwk:privateKey.export({format:'jwk'}), cookie:random(), secret:random()}
  settings.upsert('identity', identity)
}
const {jwk, cookie, secret} = identity
const server = createServer(tls)
server.listen(port, '127.0.0.1')
await once(server, 'listening')
const issuer = 'https://127.0.0.1:' + server.address().port
const config = {issuer, resource:issuer + '/mcp', subject:'fixture', clientId:'consumer', introspectionClient:'scheduler'}
configure(server, config, secret)
process.send({config, secret})

function configure(server, config, secret) {
  const {issuer, resource, clientId, introspectionClient} = config
  const provider = new Provider(issuer, {
    adapter:Adapter,
    jwks:{keys:[jwk]},
    clients:[
      {client_id:clientId, redirect_uris:[callback], grant_types:['authorization_code','refresh_token'],
        token_endpoint_auth_method:'none'},
      {client_id:introspectionClient, client_secret:secret, token_endpoint_auth_method:'client_secret_basic',
        redirect_uris:[], grant_types:[], response_types:[]},
    ],
    cookies:{keys:[cookie]},
    pkce:{required:() => true},
    issueRefreshToken:() => true,
    // Preserve verified PKCE provenance across refreshes of this grant only.
    extraTokenClaims(ctx, token) {
      const code = ctx.oidc.entities.AuthorizationCode
      if (code) {
        if (code.grantId !== token.grantId || code.codeChallengeMethod !== 'S256') throw Error('invalid PKCE')
        methods.upsert(token.grantId, {grantId:token.grantId, method:code.codeChallengeMethod})
      }
      const method = methods.find(token.grantId)?.method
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
          return {scope:'mcp', audience:resource, accessTokenTTL:6}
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
