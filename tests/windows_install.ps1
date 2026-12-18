# Install only under a new test root. The interactive shortcut and launch are suppressed.
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("rune-install-" + [guid]::NewGuid())
$install = Join-Path $root 'app'
$project = [IO.Directory]::CreateDirectory((Join-Path $root 'project')).FullName
$sentinel = Join-Path $project 'history'
Set-Content -LiteralPath $sentinel -Value 'native-test' -NoNewline
function Install-Trial {
    $process = Start-Process -FilePath $Installer -ArgumentList '/S',"/D=$install" -PassThru -WindowStyle Hidden
    if (!$process.WaitForExit(120000) -or $process.ExitCode) {throw 'Installer failed'}
    foreach ($name in 'scheduler-desktop.exe','session-scheduler.exe','node.exe','transport/main.js','codex-acp.cmd') {
        if (!(Test-Path -LiteralPath (Join-Path $install $name))) { throw "Missing $name" }
    }
}
Install-Trial
$desktop = Join-Path $install 'scheduler-desktop.exe'
& "$PSScriptRoot/windows_rune_smoke.ps1" -DesktopExe $desktop -EvidenceDir "$root/fresh"
Set-Content -LiteralPath "$install/legacy-scheduler.ini" -Value "[owner]`r`nid=session-scheduler-v0" -Encoding ascii
Set-Content -LiteralPath "$install/legacy-registry.sqlite" -Value 'obsolete test data'
Set-Content -LiteralPath "$install/legacy-subscriptions.json" -Value '[]'
Install-Trial
if (Get-ChildItem -LiteralPath $install -Filter 'legacy-*') {throw 'Legacy artifacts remain'}
if ((Get-Content -Raw -LiteralPath $sentinel) -ne 'native-test') {throw 'Foreign file changed'}
& "$PSScriptRoot/windows_rune_smoke.ps1" -DesktopExe $desktop -EvidenceDir "$root/replaced"
Push-Location $install
try {
    & "$install/node.exe" "$PSScriptRoot/windows_secure_route.mjs"
    if ($LASTEXITCODE) {throw 'Secure transport smoke failed'}
} finally { Pop-Location }
Write-Output "PASS: installed and replaced marked trial layout at $root"
