import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdtemp, readFile, readdir } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { identityStore } from './profile.js'

test('an interrupted enrollment and the completed identity survive restarts only with the profile key', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'rune-profile-'))
  let key
  const vault = { getPassword:async()=>key, setPassword:async value=>{key=value} }
  const open = () => identityStore(dir,vault)
  const pending = { privateKey:'fixture-private-key', hostname:'trial.example', token:'fixture-token' }
  await (await open()).savePending('default',pending)
  assert.deepEqual(await (await open()).loadPending('default'),pending)
  const identity = {...pending, certificateExpiry:new Date()}
  await (await open()).save('default',identity)
  assert.deepEqual(await (await open()).load('default'),identity)
  assert.equal(await (await open()).loadPending('default'),undefined)
  for (const path of await readdir(dir)) assert.doesNotMatch(await readFile(join(dir,path),'utf8'),/fixture-/)
  key=undefined
  await assert.rejects(open)
  assert.equal(key,undefined)
})
