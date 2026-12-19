# Install and verify Start shortcuts only inside dedicated trial roots.
param(
    [Parameter(Mandatory)][string]$Installer,
    [switch]$CheckOpenOAuth
)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("scheduler-install-" + [guid]::NewGuid())
$install = Join-Path $root 'app'
$project = [IO.Directory]::CreateDirectory((Join-Path $root 'project')).FullName
$sentinel = Join-Path $project 'history'
Set-Content -LiteralPath $sentinel -Value 'native-test' -NoNewline
function Invoke-TrialInstaller([string]$Directory) {
    $process = Start-Process -FilePath $Installer -ArgumentList '/S',"/D=$Directory" -PassThru -WindowStyle Hidden
    if (!$process.WaitForExit(120000)) {
        $process.Kill()
        $process.WaitForExit()
        throw 'Installer timeout'
    }
    $process.ExitCode
}
function Install-Trial([string]$Directory) {
    if ((Invoke-TrialInstaller $Directory) -ne 0) { throw 'Isolated installation failed' }
    foreach ($name in 'scheduler-desktop.exe','session-scheduler.exe','node.exe','transport/main.js','codex-acp.cmd') {
        if (!(Test-Path -LiteralPath (Join-Path $Directory $name) -PathType Leaf)) { throw "Missing $name" }
    }
    $menu = Join-Path (Split-Path $Directory) 'Start Menu'
    $shortcut = Join-Path $menu 'Session Scheduler.lnk'
    if (!(Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw 'Missing Session Scheduler shortcut' }
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($shortcut)
    if ($link.TargetPath -ne (Join-Path $Directory 'scheduler-desktop.exe') -or
        $link.WorkingDirectory -ne $Directory -or $link.Arguments) { throw 'Trial shortcut targets a different installation' }
}
$desktop = Join-Path $install 'scheduler-desktop.exe'
$legacy = Join-Path $root 'SessionSchedulerLocal'
$owned = 'session-scheduler.exe','Start-SessionScheduler.ps1','Get-DesktopMcpHeaders.ps1',
    'state/registry/sessions.sqlite','state/event-subscriptions.json','state/pending-events.json',
    'state/trusted-workspaces.json','tunnel-client-v0.0.21/tunnel-client.exe'
function New-TrialLayout {
    foreach ($name in $owned) {
        $path = Join-Path $legacy $name
        [IO.Directory]::CreateDirectory((Split-Path $path)) | Out-Null
        Set-Content -LiteralPath $path -Value 'inert trial fixture'
    }
}
New-TrialLayout
$registry = "$legacy/state/registry"
$native = "$project/Codex"
Move-Item -LiteralPath $registry -Destination $native
New-Item -ItemType Junction -Path $registry -Target $native | Out-Null
Set-Content "$project/OpenCode.sqlite" 'OpenCode history'
Set-Content "$legacy/other.txt" 'foreign'
$lock = [IO.File]::Open("$legacy/tunnel-client-v0.0.21/tunnel-client.exe",'Open','Read','None')
try {
    $dbLock = [IO.File]::Open("$native/sessions.sqlite",'Open','Read','None')
    try { Install-Trial $install } finally { $dbLock.Dispose() }
} finally {
    $lock.Dispose()
    [IO.Directory]::Delete($registry)
}
Move-Item -LiteralPath $native -Destination $registry
# Reject an occupied install, even if it looks like a previous version.
$appMarker = Join-Path $install 'node.exe'
$before = (Get-FileHash -LiteralPath $appMarker).Hash
if ((Invoke-TrialInstaller $install) -eq 0 -or (Get-FileHash -LiteralPath $appMarker).Hash -ne $before) {
    throw 'Installer accepted or changed an occupied destination'
}
# An occupied shortcut independently blocks installation and remains intact.
$blocked = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) ('scheduler-install-' + [guid]::NewGuid())))
$blockedMenu = [IO.Directory]::CreateDirectory((Join-Path $blocked.FullName 'Start Menu'))
$blockedShortcut = Join-Path $blockedMenu.FullName 'Session Scheduler.lnk'
Set-Content -LiteralPath $blockedShortcut 'existing shortcut sentinel'
$blockedApp = Join-Path $blocked.FullName 'app'
if ((Invoke-TrialInstaller $blockedApp) -eq 0 -or (Test-Path -LiteralPath $blockedApp) -or
    (Get-Content -LiteralPath $blockedShortcut) -ne 'existing shortcut sentinel') {
    throw 'Installer accepted or changed an occupied shortcut'
}
foreach ($name in $owned) {
    if ((Get-Content -LiteralPath (Join-Path $legacy $name)) -ne "inert trial fixture") {throw "Legacy artifact changed: $name"}
}
if ((Get-Content "$project/OpenCode.sqlite") -ne 'OpenCode history') {throw 'Native history changed'}
if (@(Get-ChildItem -Force $root).Count -ne 4) {
    throw 'Unexpected backup or leftover files'
}
if ((Get-Content "$legacy/other.txt") -ne 'foreign') {throw 'Foreign file changed'}
if ((Get-Content -Raw -LiteralPath $sentinel) -ne 'native-test') {throw 'Foreign file changed'}
& "$PSScriptRoot/windows_rune_smoke.ps1" -DesktopExe $desktop -EvidenceDir "$root/replaced"
$fresh = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('scheduler-install-' + [guid]::NewGuid()))
$install = Join-Path $fresh.FullName 'app'
Install-Trial $install
$sourceModules = @(Get-ChildItem -LiteralPath "$PSScriptRoot/../transport" -Filter '*.js' -File |
    Where-Object Name -NotLike '*.test.js' | ForEach-Object Name | Sort-Object)
$installedModules = @(Get-ChildItem -LiteralPath "$install/transport" -Filter '*.js' -File |
    ForEach-Object Name | Sort-Object)
if (($installedModules -join ';') -cne ($sourceModules -join ';')) {
    throw 'Installed top-level transport modules differ from production sources'
}
$forbidden = Get-ChildItem -LiteralPath $install -Recurse -Force |
    Where-Object { ($_.Name -eq 'issuer.js' -and $_.FullName -ne (Join-Path $install 'transport/issuer.js')) -or $_.Name -in 'oidc-provider','issuer.pem','connection.json' -or $_.Name -like '*.sqlite*' } |
    Select-Object -First 1
if ($forbidden) { throw "Unexpected test or profile artifact in package: $($forbidden.FullName)" }
if ($CheckOpenOAuth) {
    $provider = Join-Path $PSScriptRoot 'oidc-provider'
    if (!(Test-Path -LiteralPath "$provider/node_modules/oidc-provider/package.json")) {
        throw 'Missing OAuth test dependencies. Run npm ci --ignore-scripts --prefix tests/oidc-provider first.'
    }
    if (!(Get-Command openssl -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'OpenSSL is required on PATH for -CheckOpenOAuth'
    }
    $previous = $env:RUNE_TEST_INSTALL
    try {
        $env:RUNE_TEST_INSTALL = $install
        & "$install/node.exe" --test "$provider/contract.js"
        if ($LASTEXITCODE) { throw "Installed Open OAuth contract failed with exit code $LASTEXITCODE" }
    } finally {
        $env:RUNE_TEST_INSTALL = $previous
    }
}
& "$PSScriptRoot/windows_rune_smoke.ps1" -DesktopExe "$install/scheduler-desktop.exe" -EvidenceDir "$root/fresh"
Push-Location $install
try {
    & "$install/node.exe" "$PSScriptRoot/windows_secure_route.mjs"
    if ($LASTEXITCODE) {throw 'Secure transport smoke failed'}
} finally { Pop-Location }
Write-Output "PASS: installed in isolation and preserved occupied destinations and legacy artifacts at $root"
