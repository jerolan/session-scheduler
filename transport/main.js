import { execFile } from 'node:child_process'
import { createInterface } from 'node:readline'
import { readFile } from 'node:fs/promises'
import { join, dirname, basename } from 'node:path'
import { tmpdir } from 'node:os'
import { createHash } from 'node:crypto'

async function fail(status) {
  await new Promise(resolve=>process.stdout.write(status+'\n',resolve))
  process.exit(1)
}

function startupFailure(error, configuring) {
  if (configuring || error?.code === 'configuration_failed') return 'configuration_failed'
  if (error?.code === 'denied') return 'startup_denied'
  return ['ERR_MODULE_NOT_FOUND','MODULE_NOT_FOUND','ERR_DLOPEN_FAILED'].includes(error?.code)
    ? 'package_missing' : 'startup_failed'
}

async function dependency(module) {
  try { return await import(module) }
  catch { return fail('package_missing') }
}
const { AsyncEntry } = await dependency('@napi-rs/keyring')
const { start, cleanupRevocation, credentialName, oauth, openIssuer } = await dependency('./service.js')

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
  let service, cleaning
  input.once('close',async()=>{
    if (!cleaning) {
      try { await service?.close() } finally { process.exit(0) }
    }
  })
  input.once('line',async line=>{
    let configuring = true
    try {
      const args = JSON.parse(line)
      cleaning = args.cleanup === true
      const vault = name => new AsyncEntry('Session Scheduler',account(args.directory,name))
      if (cleaning) {
        const settings = JSON.parse(await readFile(join(args.directory,'environment.json'),'utf8'))
        if (settings.revoked !== true || settings.cleanup?.generation !== args.generation) throw Error()
        await cleanupRevocation(args,settings.cleanup,vault)
        console.log('cleanup_complete '+args.generation)
        input.close()
        process.stdin.pause()
        return
      }
      let pendingCheck = false
      input.on('line',async message=>{
        try {
          const {action,handle,runtimeModeCeiling,idleExpiry} = JSON.parse(message)
          if (action==='check') {
            if (!service) pendingCheck = true
            else await service.check?.()
            return
          }
          if (!service) throw Error()
          if (action==='copy' && args.managed && args.mode==='secure' && process.platform==='win32') {
            const value = await vault('secure-'+config.generation).getPassword()
            if (!/^[a-f0-9]{64}$/.test(value)) throw Error()
            const clip = execFile(join(process.env.SystemRoot,'System32','clip.exe'),[],
              {windowsHide:true,timeout:3000},error=>console.log(error?'control_failed':'copied'))
            clip.stdin.on('error',()=>{})
            clip.stdin.end(value,'ascii')
            return
          }
          if (!['approve','deny'].includes(action) || !await service[action](handle,runtimeModeCeiling,idleExpiry)) throw Error()
          console.log('consent_closed')
        } catch { console.log('control_failed') }
      })
      const settings = JSON.parse(await readFile(join(args.directory,args.managed?'environment.json':'connection.json'),'utf8'))
      const config = args.managed ? settings.connection : settings[args.mode]
      if (args.managed && args.mode === "secure") config.runtimeModeCeiling = settings.runtimeModeCeiling
      if (args.managed && (settings.revoked || config.mode!==args.mode || !/^[a-f0-9]{32}$/.test(config.generation))) throw Error()
      // Only a disposable, empty-scope test may opt into an ephemeral hostname.
      // The production UI and persisted settings cannot enable this by themselves.
      const trial = args.managed && args.mode === 'https' && args.directory === process.env.SCHEDULER_DESKTOP_PROFILE &&
        dirname(args.directory) === tmpdir() && /^scheduler-cloudflare-[a-f0-9]{32}$/.test(basename(args.directory)) &&
        (await readFile(join(args.directory,'state','workspaces.json'),'utf8').catch(e=>{if(e.code==='ENOENT') return '[]'; throw e})).trim() === '[]'
      args.trialResource = trial ? process.env.SCHEDULER_DESKTOP_TRIAL_HTTPS : undefined
      configuring = false
      const create = args.mode === 'open' ? (await import('@opentunnel/client')).create : undefined
      service = await start(args,config,vault,status=>console.log(status),create)
      if (pendingCheck) {
        try { await service.check?.() } catch { console.log('control_failed') }
      }
      if (service.closed) {
        await service.closed
        process.exit(1)
      }
    } catch (error) {
      if (cleaning) {
        console.log('cleanup_failed')
        input.close()
        process.stdin.pause()
        process.exitCode = 1
      } else {
        await fail(startupFailure(error,configuring))
      }
    }
  })
}
