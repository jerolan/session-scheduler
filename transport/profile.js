import { createCipheriv, createDecipheriv, randomBytes } from 'node:crypto'
import { readFile, rename, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

export class CredentialError extends Error {}

// The certificate chain can exceed the credential manager's entry size.
export async function identityStore(directory, vault) {
  const path = join(directory, 'tunnel.enc')
  let encoded = await vault.getPassword()
  let identity = {}
  let bytes
  try {
    bytes = await readFile(path)
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
  }
  if (bytes && !encoded) throw new CredentialError('Profile key unavailable')
  if (!encoded) {
    encoded = randomBytes(32).toString('base64')
    await vault.setPassword(encoded)
  }
  const key = Buffer.from(encoded, 'base64')
  if (bytes) {
    const decipher = createDecipheriv('aes-256-gcm', key, bytes.subarray(0,12))
    decipher.setAuthTag(bytes.subarray(12,28))
    identity = JSON.parse(Buffer.concat([decipher.update(bytes.subarray(28)), decipher.final()]))
    if (identity.tunnel) identity.tunnel.certificateExpiry = new Date(identity.tunnel.certificateExpiry)
  }
  async function save(next) {
    const iv = randomBytes(12)
    const cipher = createCipheriv('aes-256-gcm',key,iv)
    const payload = Buffer.concat([cipher.update(JSON.stringify(next)),cipher.final()])
    await writeFile(path+'.tmp',Buffer.concat([iv,cipher.getAuthTag(),payload]),{mode:0o600})
    await rename(path+'.tmp',path)
    identity = next
  }
  return {
    load:async () => identity.tunnel,
    loadPending:async () => identity.pending,
    save:(_,tunnel) => save({tunnel}),
    savePending:(_,pending) => save({...identity,pending}),
    profiles:async () => ['default'],
    list:async () => identity.tunnel ? [{profile:'default',tunnel:identity.tunnel}] : [],
    remove:async () => { throw Error('Profile removal is not supported') }
  }
}
