// Run with the installed Node and transport on a disposable macOS runner only.
import {createHash, randomBytes} from 'node:crypto'
import {readFileSync, writeFileSync} from 'node:fs'
import {createRequire} from 'node:module'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'

assert.equal(process.env.GITHUB_ACTIONS, 'true')
const [, , profile, action] = process.argv
const transport = join(process.cwd(), 'transport')
const {AsyncEntry} = createRequire(join(transport, 'main.js'))('@napi-rs/keyring')
const {issuerEntryName} = await import(pathToFileURL(join(transport, 'issuer.js')))
const {connection: {mode, resource, generation}} = JSON.parse(readFileSync(join(profile, 'environment.json')))
const hash = data => createHash('sha256').update(data).digest('hex')
const account = hash(profile) + '-' + issuerEntryName(resource, generation)
const entry = new AsyncEntry('Session Scheduler', account)
const receipt = join(profile, 'oauth-grant.json')
const secret = () => randomBytes(32).toString('base64url')
if (action === 'seed') {
  assert.ok(await entry.getPassword() == null)
  const grant = {id: secret(), key: secret(), rotation: 0, expires: null, runtimeModeCeiling: 'supervised'}
  await entry.setPassword(JSON.stringify({version: 1, client: secret(), grant}))
  const id = hash(JSON.stringify([mode, resource, new URL(resource).origin, 'local-owner', 'chatgpt', grant.id]))
  writeFileSync(receipt, JSON.stringify({generation, grant: id, runtimeModeCeiling: 'supervised', expiresAt: null}), {mode: 0o600})
}
// Compare only the fingerprint in the parent process. Never print the issuer data.
const stored = await entry.getPassword()
assert.ok(stored)
process.stdout.write(hash(stored))
