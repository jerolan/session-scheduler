#requires -Version 7.0
# Read-only. Never inspect command lines, headers, profiles or credential stores.
param([string]$Baseline, [switch]$AfterRestore)
$ErrorActionPreference = 'Stop'
if ($AfterRestore -and !$Baseline) { throw 'Restoration requires a baseline' }
$homeDir = Join-Path $env:LOCALAPPDATA 'SessionSchedulerLocal'
$clientBinary = 'tunnel-client-v0.0.21\tunnel-client.exe'

function Get-Identity($Owner, [int]$Port, [string]$Binary) {
    if ($Owner.Path -ne (Join-Path $homeDir $Binary)) { throw "Unexpected owner at $Port" }
    $hash = (Get-FileHash -LiteralPath $Owner.Path).Hash
    if ($hash -notmatch '^[a-f0-9]{64}$') { throw 'Binary hash unavailable' }
    [ordered]@{
        port = $Port
        binary = $Binary
        sha256 = $hash
        pid = $Owner.Id
        started = $Owner.StartTime.ToUniversalTime().Ticks.ToString()
    }
}

function Get-Checkpoint {
    $servers = @(Get-NetTCPConnection -State Listen -LocalPort 48321)
    if ($servers.Count -ne 1 -or $servers[0].LocalAddress -ne '127.0.0.1') { throw 'Unexpected Scheduler listener' }
    $server = Get-Process -Id $servers[0].OwningProcess
    $scheduler = Get-Identity $server 48321 'session-scheduler.exe'

    $clients = @(Get-Process -Name 'tunnel-client')
    if ($clients.Count -ne 1 -or $clients[0].Path -ne (Join-Path $homeDir $clientBinary)) {
        throw 'Unverified client identity'
    }
    $client = $clients[0]
    $listeners = @(Get-NetTCPConnection -State Listen -OwningProcess $client.Id)
    if ($listeners.Count -ne 1 -or $listeners[0].LocalAddress -ne '127.0.0.1' -or
        $listeners[0].OwningProcess -ne $client.Id) { throw 'Ambiguous diagnostic listener' }
    $port = [int]$listeners[0].LocalPort
    if ($port -lt 1 -or $port -gt 65535 -or $port -eq 48321) { throw 'Invalid diagnostic listener' }
    $owners = @(Get-NetTCPConnection -State Listen -LocalPort $port)
    if ($owners.Count -ne 1 -or $owners[0].OwningProcess -ne $client.Id -or
        $owners[0].LocalAddress -ne '127.0.0.1') { throw 'Unverified diagnostic listener' }

    # Ignore remote control-plane traffic and inbound requests to the diagnostic port.
    # Require a matching reverse socket owned by the original Scheduler.
    $local = @(Get-NetTCPConnection -State Established -OwningProcess $client.Id | Where-Object {
        $_.LocalPort -ne $port -and [IPAddress]::IsLoopback([IPAddress]$_.RemoteAddress)
    })
    if (!$local.Count) { throw 'No observed loopback destination' }
    $peers = @(Get-NetTCPConnection -State Established -OwningProcess $server.Id)
    foreach ($socket in $local) {
        if ($socket.LocalAddress -ne '127.0.0.1' -or $socket.RemoteAddress -ne '127.0.0.1' -or
            $socket.RemotePort -ne $scheduler.port) { throw 'Unexpected loopback destination' }
        $reverse = @($peers | Where-Object {
            $_.LocalAddress -eq $socket.RemoteAddress -and $_.LocalPort -eq $socket.RemotePort -and
            $_.RemoteAddress -eq $socket.LocalAddress -and $_.RemotePort -eq $socket.LocalPort
        })
        if ($reverse.Count -ne 1) { throw 'Unverified Scheduler destination' }
    }
    [ordered]@{
        scheduler = $scheduler
        tunnel = Get-Identity $client $port $clientBinary
        launcher = (Get-FileHash -LiteralPath (Join-Path $homeDir 'Start-SessionScheduler.ps1')).Hash
        observedLoopbackPort = $scheduler.port
    }
}

function Compare-Checkpoint($Old, $Current, [switch]$Restore) {
    if ($Old.observedLoopbackPort -ne 48321 -or $Old.tunnel.port -lt 1 -or $Old.tunnel.port -gt 65535 -or
        $Old.tunnel.port -eq 48321 -or $Old.tunnel.pid -lt 1 -or
        $Old.tunnel.started -notmatch '^[1-9][0-9]*$') { throw 'Invalid checkpoint baseline' }
    if ($Restore -and ($Old.tunnel.port -ne $Current.tunnel.port -or $Old.tunnel.pid -ne $Current.tunnel.pid -or
        $Old.tunnel.started -ne $Current.tunnel.started) -and
        [long]$Old.tunnel.started -ge [long]$Current.tunnel.started) { throw 'No evidence of client restart' }
    if ($Old.launcher -ne $Current.launcher) { throw 'Launcher changed' }
    if ($Old.observedLoopbackPort -ne $Current.observedLoopbackPort) { throw 'Unverified baseline destination' }
    foreach ($part in 'scheduler','tunnel') {
        foreach ($key in 'port','binary','sha256','pid','started') {
            if ($Restore -and $part -eq 'tunnel' -and $key -in 'pid','started','port') { continue }
            if ($Old.$part.$key -ne $Current.$part.$key) { throw "Mismatch in $part $key" }
        }
    }
}

$state = Get-Checkpoint
if ($Baseline) {
    $old = Get-Content -Raw -LiteralPath $Baseline | ConvertFrom-Json
    Compare-Checkpoint $old $state -Restore:$AfterRestore
}
$probe = "http://127.0.0.1:$($state.tunnel.port)"
function Read-Diagnostic($Path) {
    try {
        $response = Invoke-WebRequest -Uri "$probe/$Path" -UseBasicParsing -NoProxy -MaximumRedirection 0 -TimeoutSec 4
    } catch { throw "Diagnostic request failed at $Path" }
    if ($response.StatusCode -ne 200) { throw "Unexpected diagnostic status at $Path" }
    $response
}
$state.ready = (Read-Diagnostic 'readyz').StatusCode
$metrics = (Read-Diagnostic 'metrics').Content
foreach ($metric in 'commands_queue_length','dispatcher_worker_pool_occupancy','commands_poll_last_successful_timestamp_seconds') {
    if ($metrics -notmatch "(?m)^$metric(?:\{[^}]*\})? ([0-9.eE+-]+)\s*$") { throw "Missing $metric" }
    $state[$metric] = [double]$Matches[1]
}
# No relaxation during a single sample, even in restoration mode.
Compare-Checkpoint $state (Get-Checkpoint)
$state.utc = [DateTime]::UtcNow.ToString('o')
$state | ConvertTo-Json -Depth 4
