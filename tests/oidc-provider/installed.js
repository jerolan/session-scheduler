import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdirSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join } from 'node:path'

export async function provision(t, app, dir, cert, config, secret) {
  const main = join(app, 'transport', 'main.js')
  const {AsyncEntry} = createRequire(main)('@napi-rs/keyring')
  const profile = join(dir, 'profile')
  const ca = join(dir, 'issuer.pem')
  mkdirSync(profile)
  const {issuer, subject, clientId, introspectionClient} = config
  writeFileSync(join(profile, 'connection.json'), JSON.stringify({
    open:{issuer, subject, clientId, introspectionClient},
  }))
  writeFileSync(ca, cert)
  function cli(...args) {
    const result = spawnSync(join(app, 'node.exe'), [main, ...args, profile], {
      cwd:app, windowsHide:true, timeout:10000, encoding:'utf8',
      env:{...process.env, NODE_EXTRA_CA_CERTS:ca},
    })
    if (result.error) throw result.error
    return result
  }
  const account = cli('--entry', 'open')
  assert.equal(account.status, 0)
  const prefix = createHash('sha256').update(profile).digest('hex')
  assert.ok(account.stdout.trim().startsWith(prefix + '-introspection-'))
  const vault = new AsyncEntry('Session Scheduler', account.stdout.trim())
  assert.ok(await vault.getPassword() === null, 'expected an unused test account')
  const missing = cli('--check-open')
  assert.equal(missing.status, 1)
  assert.equal(missing.stderr.trim(), 'credential_required')
  t.diagnostic('installed --check-open returned credential_required')
  await vault.setPassword(secret)
  t.after(async () => {
    if (await vault.getPassword() === secret) await vault.deleteCredential()
    assert.ok(await vault.getPassword() === null, 'test credential was not removed')
  })
  function check() {
    const result = cli('--check-open')
    assert.equal(result.status, 0, result.stderr)
    assert.equal(result.stdout.trim(), 'callback_stable')
    t.diagnostic('installed --check-open returned callback_stable')
  }
  check()
  return {vault, check}
}
