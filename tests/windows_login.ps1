# Read-only checks on a disposable Windows account. Run each phase after the named action.
# Install normally, configure a trial route, sign out/in and check Dot before opening the window.
# Disable in Ajustes, sign out/in, then enable again before quitting and uninstalling.
param([Parameter(Mandatory)][ValidateSet('Installed','SignedIn','Disabled','Uninstalled')][string]$Phase)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs/SessionSchedulerConnections'
$exe = Join-Path $dir 'scheduler-desktop.exe'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$command = if (Test-Path $key) { (Get-Item $key).GetValue('com.jerolan.SessionScheduler') }
if ($Phase -in 'Installed','SignedIn') {
    if ($command -ne "`"$exe`" --login") { throw 'Missing or incorrect per-user startup command' }
    if (!(Test-Path "$dir/Uninstall.exe")) { throw 'Missing uninstaller' }
} elseif ($null -ne $command) { throw 'Startup registration remains' }
if ($Phase -eq 'Uninstalled' -and (Test-Path $exe)) { throw 'Desktop still installed' }
if ($Phase -in 'SignedIn','Disabled') {
    $apps = @(Get-Process -Name scheduler-desktop -ErrorAction SilentlyContinue | Where-Object Path -eq $exe)
    $cores = @(Get-Process -Name session-scheduler -ErrorAction SilentlyContinue | Where-Object Path -eq "$dir\session-scheduler.exe")
    if ($Phase -eq 'SignedIn') {
        if ($apps.Count -ne 1 -or $apps[0].MainWindowHandle -ne [IntPtr]::Zero -or $cores.Count -ne 1) {
            throw 'Expected a windowless desktop with one core'
        }
    } elseif ($apps.Count -or $cores.Count) { throw 'Unexpected launch after opting out' }
}
