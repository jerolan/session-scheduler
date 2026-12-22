# Exercise the installed pair, with a fresh profile or a pre-seeded trial profile.
param(
    [Parameter(Mandatory)][string]$DesktopExe,
    [Parameter(Mandatory)][string]$EvidenceDir,
    [string]$ExpectedSession,
    [string]$ExpectedOutcome,
    [string]$ExpectedTurn,
    [switch]$ExpectedLocalAcp,
    [ValidateSet('Idle','Drain','Force')][string]$InteractiveQuit
)
$ErrorActionPreference = 'Stop'
$DesktopExe = (Resolve-Path -LiteralPath $DesktopExe).Path
$root = [IO.Directory]::CreateDirectory($EvidenceDir).FullName
$env:SCHEDULER_DESKTOP_PROFILE = Join-Path $root 'profile'
function Save-RuneView([string]$Scene, [string]$Executable = $DesktopExe) {
    $tree = Join-Path $root "$Scene.json"
    $pane = if ($Scene -in 'sessions','archived') { $Scene } else { 'connections' }
    & "$PSScriptRoot/windows_view.ps1" -DesktopExe $Executable -Tree $tree -Scene $pane
    (Get-Content -Raw -LiteralPath $tree | ConvertFrom-Json) -join "`n"
}
$view = Save-RuneView sessions
if (!$view.Contains('Sesiones') -or !$view.Contains('En línea')) { throw 'Scheduler unavailable' }
foreach ($expected in @($ExpectedSession, $ExpectedOutcome)) {
    if ($expected -and !$view.Contains($expected)) { throw 'Missing trial metadata' }
}
$history = Save-RuneView archived
if (!$history.Contains('Mostrar archivadas') -or ($ExpectedSession -and !$history.Contains($ExpectedSession))) {
    throw 'Missing history after restart'
}
if ($ExpectedTurn) {
    $turn = "Turno · $ExpectedTurn"
    if ($ExpectedSession) { $turn = "$ExpectedSession`n$turn" }
    if (!$view.Contains($turn) -or !$history.Contains($turn)) {
        throw 'Missing trial turn in sessions or history'
    }
}
$first = Start-Process -FilePath $DesktopExe -PassThru
try {
    $core = Join-Path (Split-Path $DesktopExe) 'session-scheduler.exe'
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        Start-Sleep -Milliseconds 200
        $servers = @(Get-Process -Name session-scheduler -ErrorAction SilentlyContinue | Where-Object Path -eq $core)
    } until ($servers.Count -or [DateTime]::UtcNow -gt $deadline)
    if ($servers.Count -ne 1) { throw 'Expected one trial server' }
    function Wait-MainWindow([bool]$visible) {
        $deadline = [DateTime]::UtcNow.AddSeconds(10)
        do {
            $first.Refresh()
            if ($first.HasExited) { throw 'Closing the window stopped the desktop' }
            if (($first.MainWindowHandle -ne [IntPtr]::Zero) -eq $visible) { return }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        throw "Expected main window visible: $visible"
    }
    Wait-MainWindow $true
    if (!$first.CloseMainWindow()) { throw 'Could not close the main window' }
    Wait-MainWindow $false
    if ($servers[0].HasExited) { throw 'Closing stopped the original core' }
    $duplicate = Start-Process -FilePath $DesktopExe -PassThru
    try {
        if (!$duplicate.WaitForExit(10000) -or $duplicate.ExitCode -ne 0) { throw 'Duplicate launch failed' }
        Wait-MainWindow $true
        $deadline = [DateTime]::UtcNow.AddSeconds(5)
        do {
            $focused = [System.Windows.Automation.AutomationElement]::FocusedElement
            if ($focused -and $focused.Current.ProcessId -eq $first.Id) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        if (!$focused -or $focused.Current.ProcessId -ne $first.Id) { throw 'Original window did not regain focus' }
        $running = @(Get-Process -Name session-scheduler | Where-Object Path -eq $core)
        if ($running.Count -ne 1 -or $running[0].Id -ne $servers[0].Id -or $servers[0].HasExited) {
            throw 'Reopening must preserve the sole original core'
        }
    } finally {
        if (!$duplicate.HasExited) { $duplicate.Kill() }
        $duplicate.Dispose()
    }
    if ($InteractiveQuit) {
        if ($InteractiveQuit -ne 'Idle') {
            $null = Read-Host 'Start a long turn via Dot. Choose Salir, check the tray count and Salir ya, then press Enter while the turn is running'
            Wait-MainWindow $false
            if ($servers[0].HasExited) { throw 'Salir stopped the core before the turn finished' }
            $transport = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($first.Id) AND Name = 'node.exe'" |
                ForEach-Object { Get-Process -Id $_.ProcessId })
            if (!$transport.Count) { throw 'No live transport during deferred quit' }
            if ($InteractiveQuit -eq 'Force') {
                $null = Read-Host 'Choose Salir ya and press Enter. Check recovery in Dot after reopening'
            } else {
                $null = Read-Host 'Send a follow-up via Dot, check queued, finish the turn and check turn.completed, then press Enter'
            }
        } else {
            $null = Read-Host 'With no active turns choose Salir, then press Enter'
        }
        if (!$first.WaitForExit(5000) -or $first.ExitCode -ne 0) { throw 'Desktop did not exit cleanly' }
        if (!$servers[0].WaitForExit(5000)) { throw 'Quit left the core running' }
        if ($InteractiveQuit -ne 'Idle') {
            foreach ($child in $transport) {
                if (!$child.WaitForExit(5000)) { throw 'Quit left the transport running' }
            }
            # The UI capture below kills its desktop. Keep this profile stopped until manual recovery.
            Write-Output "Reopen $DesktopExe with SCHEDULER_DESKTOP_PROFILE=$env:SCHEDULER_DESKTOP_PROFILE to check recovery or queued delivery."
            return
        }
    }
} finally {
    if (!$first.HasExited) { $first.Kill(); $first.WaitForExit() }
}
if (!$servers[0].WaitForExit(5000)) { throw 'Orphaned trial server' }
$doctor = Save-RuneView doctor
if (!$doctor.Contains('Operativo')) { throw 'Local read failed after restart' }
if (!$doctor.Contains('Nivel máximo de Dot')) { throw 'Missing Dot permissions in the connection view' }
if ($ExpectedLocalAcp -and $doctor -notmatch '(?m)^Agentes disponibles\r?\n(?:[^\r\n]*, )?acp(?:, |\r?$)') {
    throw 'Configured ACP provider is missing from diagnostics'
}
$env:SCHEDULER_DESKTOP_PROFILE = Join-Path $root 'connections-profile'
$connectionsTree = Join-Path $root 'connections.json'
$reviewTree = Join-Path $root 'connections-validation.json'
& "$PSScriptRoot/windows_view.ps1" -DesktopExe $DesktopExe -Tree $reviewTree -Scene connections -Actions 'dot-connect,dot-review'
$review = Get-Content -Raw -LiteralPath $reviewTree | ConvertFrom-Json
if ($review -notcontains 'Publicar' -or $review -notcontains 'Workspaces') {
    throw 'OpenTunnel publication should be independent of the workspace registry'
}
& "$PSScriptRoot/windows_view.ps1" -DesktopExe $DesktopExe -Tree $connectionsTree -Scene connections -Actions 'dot-connect,dot-cancel-draft'
$connections = (Get-Content -Raw -LiteralPath $connectionsTree | ConvertFrom-Json) -join "`n"
if (!$connections.Contains('Solo local') -or !$connections.Contains('Conectar Dot') -or
    (Test-Path -LiteralPath (Join-Path $env:SCHEDULER_DESKTOP_PROFILE 'environment.json'))) {
    throw 'Opening and cancelling Dot setup must return to the local-only connection view'
}
$missing = [IO.Directory]::CreateDirectory((Join-Path $root 'missing-core')).FullName
$copy = Join-Path $missing 'scheduler-desktop.exe'
Copy-Item -LiteralPath $DesktopExe -Destination $copy
$failure = Save-RuneView failure $copy
if (!$failure.Contains('Reintentar') -or $failure.Contains('Operativo')) { throw 'Missing recovery action' }
Write-Output 'PASS: Rune sessions, restart and missing core diagnostics'
