import { create } from '@opentunnel/client'
import { createInterface } from 'node:readline'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { createHash } from 'node:crypto'
import { AsyncEntry } from '@napi-rs/keyring'
import { start, credentialName, oauth, openIssuer } from './service.js'

const account = (directory, name) => createHash('sha256').update(directory).digest('hex')+'-'+name
if (process.argv[2] === '--entry') {
  const [, , , mode, directory] = process.argv
  try {
    const settings = JSON.parse(await readFile(join(directory,'connection.json'),'utf8'))
    if (!['open','secure'].includes(mode) || !settings[mode]) throw Error()
    console.log(account(directory,credentialName(mode,settings[mode])))
  } catch {
    console.error('Check mode and profile connection.json')
    process.exitCode = 1
  }
} else if (process.argv[2] === '--check-open') {
  const directory = process.argv[3]
  let failure = 'profile_invalid'
  try {
    const {open} = JSON.parse(await readFile(join(directory,'connection.json'),'utf8'))
    openIssuer(open)
    failure = 'credential_required'
    const vault = new AsyncEntry('Session Scheduler',account(directory,credentialName('open',open)))
    failure = 'discovery_failed'
    await oauth(open,vault,status=>{
      if (status === 'credential_required') failure = status
      else console.log(status)
    })
  } catch {
    console.error(failure)
    process.exitCode = 1
  }
} else run()

function run() {
  const input = createInterface({input:process.stdin})
  input.once('close',()=>process.exit(0))
  input.once('line',async line=>{
    try {
      const args = JSON.parse(line)
      const settings = JSON.parse(await readFile(join(args.directory,'connection.json'),'utf8'))
      const vault = name => new AsyncEntry('Session Scheduler',account(args.directory,name))
      const service = await start(args,settings[args.mode],vault,status=>console.log(status),create)
      if (service.closed) {
        await service.closed
        process.exit(1)
      }
    } catch {
      console.log('configuration_failed')
      process.exit(1)
    }
  })
}
