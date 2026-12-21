// Use the installed app's native accessibility surface. Release builds ignore Rune dev flags.
import { execFile } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

export async function windowsView(desktop, env, tree, scene, actions = []) {
  const script = fileURLToPath(new URL('./windows_view.ps1', import.meta.url))
  const args = ['-NoProfile', '-NonInteractive', '-File', script,
    '-DesktopExe', desktop, '-Tree', tree, '-Scene', scene]
  if (actions.length) args.push('-Actions', actions.join(','))
  // The fixture limits Rune's PATH to System32. Resolve PowerShell in the parent first.
  const run = promisify(execFile)
  const {stdout} = await run('where.exe', ['pwsh.exe'], {windowsHide:true})
  const pwsh = stdout.trim().split(/\r?\n/)[0]
  await run(pwsh, args, {env, windowsHide:true, timeout:60000})
  const labels = JSON.parse(await readFile(tree, 'utf8'))
  if (scene === 'diagnostics' || actions.includes('banner-diagnostics')) {
    const stages = labels.filter(label => ['Servicio local', 'Túnel', 'Ruta (HTTPS)', 'Dot'].includes(label))
    if (stages.join('|') !== 'Servicio local|Túnel|Ruta (HTTPS)|Dot') throw Error('Unexpected diagnostics stages')
    for (const label of ['Comprobar ahora', 'Lectura MCP', 'Suscripción de finalización', 'Entrega de eventos']) {
      if (!labels.includes(label)) throw Error(`Missing diagnostic: ${label}`)
    }
  }
  return labels.join('\n')
}
