# Install only under a new test root. The interactive shortcut and launch are suppressed.
param(
    [Parameter(Mandatory)][string]$Installer,
    [switch]$CheckOpenOAuth
)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("rune-install-" + [guid]::NewGuid())
$install = Join-Path $root 'app'
$project = [IO.Directory]::CreateDirectory((Join-Path $root 'project')).FullName
$sentinel = Join-Path $project 'history'
Set-Content -LiteralPath $sentinel -Value 'native-test' -NoNewline
function Install-Trial([switch]$ExpectFailure) {
    $process = Start-Process -FilePath $Installer -ArgumentList '/S',"/D=$install" -PassThru -WindowStyle Hidden
    if (!$process.WaitForExit(120000)) {throw 'Installer timeout'}
    if ($ExpectFailure) {
        if ($process.ExitCode -ne 2 -or (Test-Path $install)) {throw 'Unsafe installation permitted'}
        foreach ($name in $owned) {
            if (!(Test-Path -LiteralPath (Join-Path $legacy $name))) {throw "Partial cleanup of $name"}
        }
        return
    }
    if ($process.ExitCode) {throw "Installer failed with $($process.ExitCode) at $root"}
    foreach ($name in 'scheduler-desktop.exe','session-scheduler.exe','node.exe','transport/main.js','codex-acp.cmd') {
        if (!(Test-Path -LiteralPath (Join-Path $install $name))) { throw "Missing $name" }
    }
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
$lock = [IO.File]::Open("$legacy/tunnel-client-v0.0.21/tunnel-client.exe",'Open','Read','None')
try { Install-Trial -ExpectFailure } finally { $lock.Dispose() }
$lock = [IO.File]::Open("$legacy/state/registry/sessions.sqlite",'Open','Read','None')
try { Install-Trial -ExpectFailure } finally { $lock.Dispose() }
$registry = "$legacy/state/registry"
$native = "$project/Codex"
Move-Item -LiteralPath $registry -Destination $native
New-Item -ItemType Junction -Path $registry -Target $native | Out-Null
try { Install-Trial -ExpectFailure } finally { [IO.Directory]::Delete($registry) }
[IO.Directory]::CreateDirectory($registry) | Out-Null
Set-Content "$registry/sessions.sqlite" 'inert trial fixture'
Set-Content "$project/OpenCode.sqlite" 'OpenCode history'
Set-Content "$legacy/other.txt" 'foreign'
Install-Trial
foreach ($name in $owned) {
    if (Test-Path -LiteralPath (Join-Path $legacy $name)) {throw "Legacy artifact remains: $name"}
}
if ((Get-Content "$native/sessions.sqlite") -ne 'inert trial fixture' -or
    (Get-Content "$project/OpenCode.sqlite") -ne 'OpenCode history') {throw 'Native history changed'}
if (@(Get-ChildItem -Force $root).Count -ne 3 -or @(Get-ChildItem -Force $legacy).Count -ne 1) {
    throw 'Unexpected backup or leftover files'
}
if ((Get-Content "$legacy/other.txt") -ne 'foreign') {throw 'Foreign file changed'}
if ((Get-Content -Raw -LiteralPath $sentinel) -ne 'native-test') {throw 'Foreign file changed'}
& "$PSScriptRoot/windows_rune_smoke.ps1" -DesktopExe $desktop -EvidenceDir "$root/replaced"
New-TrialLayout
Install-Trial
if (!(Test-Path "$legacy/session-scheduler.exe")) {throw 'Repeated legacy cleanup'}
$fresh = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('rune-install-' + [guid]::NewGuid()))
$install = Join-Path $fresh.FullName 'app'
Install-Trial
$forbidden = Get-ChildItem -LiteralPath $install -Recurse -Force |
    Where-Object { $_.Name -in 'oidc-provider','issuer.js','issuer.pem','connection.json' -or $_.Name -like '*.sqlite*' } |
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
Write-Output "PASS: installed and replaced isolated trial layout at $root"
