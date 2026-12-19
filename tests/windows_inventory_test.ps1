#requires -Version 7.0
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('scheduler-inventory-' + [guid]::NewGuid())
$legacy = Join-Path $root 'SessionSchedulerLocal'
$state = [IO.Directory]::CreateDirectory((Join-Path $legacy 'state')).FullName
$outside = [IO.Directory]::CreateDirectory((Join-Path $root 'unrelated')).FullName
$freshState = [IO.Directory]::CreateDirectory((Join-Path $root 'Session Scheduler/Connections/state')).FullName
$bytes = 'private-fixture-dont-report'
Set-Content -LiteralPath "$legacy/session-scheduler.exe" $bytes
Set-Content -LiteralPath "$state/event-subscriptions.json" $bytes
Set-Content -LiteralPath "$freshState/event-subscriptions.json" $bytes
Set-Content -LiteralPath "$outside/sessions.sqlite" $bytes
$linkType = if ($IsWindows) { 'Junction' } else { 'SymbolicLink' }
$link = New-Item -ItemType $linkType -Path (Join-Path $state 'registry') -Target $outside
try {
    $database = [IO.File]::Open("$outside/sessions.sqlite", 'Open', 'Read', 'None')
    try {
        $subscriptions = [IO.File]::Open("$state/event-subscriptions.json", 'Open', 'Read', 'None')
        try { $json = & "$PSScriptRoot/../packaging/windows-inventory.ps1" -TrialRoot $root }
        finally { $subscriptions.Dispose() }
    } finally { $database.Dispose() }
    $report = $json | ConvertFrom-Json
    function Assert-Artifact($Scope, $Name, $Expected) {
        $actual = @($report.artifacts | Where-Object { $_.scope -ceq $Scope -and $_.artifact -ceq $Name })
        if ($actual.Count -ne 1 -or $actual[0].status -ne $Expected) { throw "Unexpected result for $Scope/$Name" }
    }
    Assert-Artifact 'legacy-service' 'session-scheduler.exe' 'present'
    Assert-Artifact 'legacy-service' 'state/event-subscriptions.json' 'present'
    Assert-Artifact 'legacy-service' 'state/registry/sessions.sqlite' 'reparse-point'
    Assert-Artifact 'legacy-service' 'Get-DesktopMcpHeaders.ps1' 'not-found'
    Assert-Artifact 'connections-profile' 'state/event-subscriptions.json' 'present'
    Assert-Artifact 'earlier-profile' 'state/event-subscriptions.json' 'not-found'
    if ($report.artifacts | Where-Object { $_.scope -eq 'earlier-profile' -and $_.artifact -eq '.' }) {
        throw 'Shared parent directory attributed to the earlier profile'
    }
    $encodedRoot = ($root | ConvertTo-Json -Compress).Trim('"')
    if ($json.Contains($bytes) -or $json.Contains($encodedRoot) -or $json.Contains('unrelated')) { throw 'Inventory leaked private fixture data' }
    if ((Get-Content -LiteralPath "$outside/sessions.sqlite") -ne $bytes -or
        (Get-Content -LiteralPath "$state/event-subscriptions.json") -ne $bytes -or
        @(Get-ChildItem -LiteralPath $root -Force).Count -ne 3) { throw 'Inventory modified the fixture' }
    if ($report.observations.processes -ne 'not-scanned' -or $report.observations.startup -ne 'not-scanned' -or
        $report.manualReview -notcontains 'dot-connectors') { throw 'Inventory overstates fixture coverage' }
    'PASS: sanitized metadata inventory preserves the fixture and skips junctions'
} finally {
    [IO.Directory]::Delete($link.FullName)
    Remove-Item -LiteralPath $root -Recurse -Force
}
