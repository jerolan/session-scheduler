# Read-only. Never inspect command lines, environment, headers or credential stores.
param([string]$Baseline, [switch]$AfterRestore)
$ErrorActionPreference = 'Stop'
$homeDir = Join-Path $env:LOCALAPPDATA 'SessionSchedulerLocal'
function Get-ListenerIdentity([int]$Port, [string]$Binary) {
    $listeners = @(Get-NetTCPConnection -State Listen -LocalPort $Port)
    if ($listeners.Count -ne 1 -or $listeners[0].LocalAddress -ne '127.0.0.1') { throw "Unexpected listener at $Port" }
    $owner = Get-Process -Id $listeners[0].OwningProcess
    if ($owner.Path -ne (Join-Path $homeDir $Binary)) { throw "Unexpected owner at $Port" }
    [ordered]@{
        port = $Port
        binary = $Binary
        sha256 = (Get-FileHash -LiteralPath $owner.Path).Hash
        pid = $owner.Id
        started = $owner.StartTime.ToUniversalTime().Ticks.ToString()
    }
}
$state = [ordered]@{
    utc = [DateTime]::UtcNow.ToString('o')
    scheduler = Get-ListenerIdentity 48321 'session-scheduler.exe'
    tunnel = Get-ListenerIdentity 62588 'tunnel-client-v0.0.21\tunnel-client.exe'
    launcher = (Get-FileHash -LiteralPath (Join-Path $homeDir 'Start-SessionScheduler.ps1')).Hash
}
if ($Baseline) {
    $old = Get-Content -Raw -LiteralPath $Baseline | ConvertFrom-Json
    if ($old.launcher -ne $state.launcher) { throw 'Launcher changed' }
    foreach ($part in 'scheduler','tunnel') {
        foreach ($key in 'port','binary','sha256','pid','started') {
            if ($AfterRestore -and $part -eq 'tunnel' -and $key -in 'pid','started') { continue }
            if ($old.$part.$key -ne $state[$part][$key]) { throw "Mismatch in $part $key" }
        }
    }
}
$probe = 'http://127.0.0.1:62588'
$state.ready = (Invoke-WebRequest -UseBasicParsing "$probe/readyz" -MaximumRedirection 0 -TimeoutSec 4).StatusCode
if ($state.ready -ne 200) { throw 'Tunnel is not ready' }
$metrics = (Invoke-WebRequest -UseBasicParsing "$probe/metrics" -MaximumRedirection 0 -TimeoutSec 4).Content
foreach ($metric in 'commands_queue_length','dispatcher_worker_pool_occupancy','commands_poll_last_successful_timestamp_seconds') {
    if ($metrics -notmatch "(?m)^$metric(?:\{[^}]*\})? ([0-9.eE+-]+)\s*$") { throw "Missing $metric" }
    $state[$metric] = [double]$Matches[1]
}
$state | ConvertTo-Json -Depth 4
