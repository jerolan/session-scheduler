import { create } from '@opentunnel/client'
import { createInterface } from 'node:readline'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { createHash } from 'node:crypto'
import { AsyncEntry } from '@napi-rs/keyring'
import { start } from './service.js'

const input = createInterface({input:process.stdin})
input.once('close',()=>process.exit(0))
input.once('line',async line=>{
  try {
    const args = JSON.parse(line)
    const settings = JSON.parse(await readFile(join(args.directory,'connection.json'),'utf8'))
    const profile = createHash('sha256').update(args.directory).digest('hex')
    const vault = name => new AsyncEntry('Session Scheduler',profile+'-'+name)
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
