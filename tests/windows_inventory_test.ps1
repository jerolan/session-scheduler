#requires -Version 7.0
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('scheduler-inventory-' + [guid]::NewGuid())
$legacy = Join-Path $root 'SessionSchedulerLocal'
$state = [IO.Directory]::CreateDirectory((Join-Path $legacy 'state')).FullName
$outside = [IO.Directory]::CreateDirectory((Join-Path $root 'unrelated')).FullName
$bytes = 'private-fixture-dont-report'
Set-Content -LiteralPath "$legacy/session-scheduler.exe" $bytes
Set-Content -LiteralPath "$state/event-subscriptions.json" $bytes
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
    $artifacts = $report.artifacts | Where-Object scope -EQ 'legacy-service'
    function Assert-Artifact($Name, $Expected) {
        $actual = @($artifacts | Where-Object artifact -CEQ $Name)
        if ($actual.Count -ne 1 -or $actual[0].status -ne $Expected) { throw "Unexpected result for $Name" }
    }
    Assert-Artifact 'session-scheduler.exe' 'present'
    Assert-Artifact 'state/event-subscriptions.json' 'present'
    Assert-Artifact 'state/registry/sessions.sqlite' 'reparse-point'
    Assert-Artifact 'Get-DesktopMcpHeaders.ps1' 'not-found'
    $encodedRoot = ($root | ConvertTo-Json -Compress).Trim('"')
    if ($json.Contains($bytes) -or $json.Contains($encodedRoot) -or $json.Contains('unrelated')) { throw 'Inventory leaked private fixture data' }
    if ((Get-Content -LiteralPath "$outside/sessions.sqlite") -ne $bytes -or
        (Get-Content -LiteralPath "$state/event-subscriptions.json") -ne $bytes -or
        @(Get-ChildItem -LiteralPath $root -Force).Count -ne 2) { throw 'Inventory modified the fixture' }
    if ($report.observations.processes -ne 'not-scanned' -or $report.observations.startup -ne 'not-scanned' -or
        $report.manualReview -notcontains 'dot-connectors') { throw 'Inventory overstates fixture coverage' }
    'PASS: sanitized metadata inventory preserves the fixture and skips junctions'
} finally {
    [IO.Directory]::Delete($link.FullName)
    Remove-Item -LiteralPath $root -Recurse -Force
}
