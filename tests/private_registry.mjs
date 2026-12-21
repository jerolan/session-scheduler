import {execFileSync} from 'node:child_process'
import {mkdir, writeFile} from 'node:fs/promises'
import {fileURLToPath} from 'node:url'
import {dirname} from "node:path"

export async function writeRegistry(path, entries) {
  const created = await mkdir(dirname(path), {recursive:true, mode:0o700})
  await writeFile(path, JSON.stringify(entries), {mode:0o600})
  if (process.platform === 'win32') {
    const script = fileURLToPath(new URL('./private_registry.ps1', import.meta.url))
    if (created) execFileSync("powershell.exe", ["-NoProfile","-File",script,dirname(path)], {windowsHide:true})
    execFileSync('powershell.exe', ['-NoProfile','-File',script,path], {windowsHide:true})
  }
}
