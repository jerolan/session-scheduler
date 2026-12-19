# Offline contract. Shadow every OS, file and network query used by the checkpoint.
$ErrorActionPreference = 'Stop'
$checkpoint = Join-Path $PSScriptRoot 'windows_secure_checkpoint.ps1'
$root = Join-Path $env:LOCALAPPDATA 'SessionSchedulerLocal'
$fake = @{ port=52107; client=22; server=11; fault=''; requests=@() }

function Get-Process($Name, $Id) {
    if ($Name -eq 'tunnel-client' -or $Id -eq $fake.client) {
        $path = Join-Path $root 'tunnel-client-v0.0.21\tunnel-client.exe'
        if ($fake.fault -eq 'foreign') { $path = Join-Path $root 'other.exe' }
        $client = [pscustomobject]@{Id=$fake.client; Path=$path; StartTime=[datetime]::new(2026,1,$fake.client)}
        if ($fake.fault -eq 'two clients') { $client }
        return $client
    }
    if ($Id -ne $fake.server) { throw 'unexpected process query' }
    [pscustomobject]@{Id=$Id; Path=(Join-Path $root 'session-scheduler.exe'); StartTime=[datetime]::new(2026,1,1)}
}
function Get-NetTCPConnection($State, $LocalPort, $OwningProcess) {
    if (!$LocalPort -and !$OwningProcess) { throw 'unscoped TCP query' }
    if ($State -eq 'Listen') {
        if ($LocalPort -eq 48321) {
            return [pscustomobject]@{LocalAddress='127.0.0.1'; LocalPort=48321; OwningProcess=$fake.server}
        }
        if ($LocalPort -and $LocalPort -ne $fake.port) { return }
        if ($OwningProcess -and $OwningProcess -ne $fake.client) { throw 'unexpected listener query' }
        if ($fake.fault -eq 'missing') { return }
        $addr = if ($fake.fault -eq 'wildcard') { '0.0.0.0' } else { '127.0.0.1' }
        $owner = if ($fake.fault -eq 'race' -and $fake.requests.Count) { 99 } else { $fake.client }
        [pscustomobject]@{LocalAddress=$addr; LocalPort=$fake.port; OwningProcess=$owner}
        if ($fake.fault -eq 'two listeners') {
            [pscustomobject]@{LocalAddress=$addr; LocalPort=51999; OwningProcess=$owner}
        }
        return
    }
    if ($State -ne 'Established') { throw 'unexpected TCP state' }
    if ($OwningProcess -eq $fake.client) {
        [pscustomobject]@{LocalAddress='192.0.2.1'; LocalPort=49990; RemoteAddress='192.0.2.2'; RemotePort=443}
        # Diagnostic keep-alive is not a second outbound MCP connection.
        [pscustomobject]@{LocalAddress='127.0.0.1'; LocalPort=$fake.port; RemoteAddress='127.0.0.1'; RemotePort=50200}
        if ($fake.fault -eq 'idle') { return }
        if ($fake.fault -in 'wrong target','two targets') {
            [pscustomobject]@{LocalAddress='127.0.0.1'; LocalPort=50222; RemoteAddress='127.0.0.1'; RemotePort=48322}
            if ($fake.fault -eq 'wrong target') { return }
        }
        [pscustomobject]@{LocalAddress='127.0.0.1'; LocalPort=50111; RemoteAddress='127.0.0.1'; RemotePort=48321}
        return
    }
    if ($OwningProcess -ne $fake.server) { throw 'unexpected peer query' }
    if ($fake.fault -ne 'no reverse') {
        [pscustomobject]@{LocalAddress='127.0.0.1'; LocalPort=48321; RemoteAddress='127.0.0.1'; RemotePort=50111}
    }
}
function Get-FileHash($LiteralPath) {
    $hash = if ($fake.fault -eq 'changed binary' -and $LiteralPath -like '*tunnel-client.exe') {'B'} else {'A'}
    @{Hash=$hash * 64}
}
function Get-Content([switch]$Raw, $LiteralPath) {
    if (!$Raw -or $LiteralPath -ne 'baseline.json') { throw 'unexpected file read' }
    $fake.baseline
}
function Invoke-WebRequest([uri]$Uri, [switch]$UseBasicParsing, [switch]$NoProxy, $MaximumRedirection, $TimeoutSec) {
    if (!$NoProxy -or $MaximumRedirection -ne 0 -or $Uri.Host -ne '127.0.0.1' -or $Uri.Port -ne $fake.port) { throw 'unsafe probe' }
    $fake.requests += $Uri.AbsolutePath
    if ($fake.fault -eq 'redirect') { return @{StatusCode=302} }
    if ($fake.fault -eq 'missing metrics') { return @{StatusCode=200; Content=''} }
    @{StatusCode=200; Content="commands_queue_length 0`ndispatcher_worker_pool_occupancy 0`ncommands_poll_last_successful_timestamp_seconds 1.7e9`n"}
}
function Assert-Rejected($Fault, $Reason, [switch]$Normal) {
    $fake.fault=$Fault
    $fake.requests=@()
    try { $null = & $checkpoint -Baseline baseline.json -AfterRestore:(!$Normal) }
    catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        if ($Fault -notin 'race','redirect','missing metrics' -and $fake.requests.Count) { throw "Probed before rejecting $Fault" }
        Write-Output "PASS reject $Fault"
        return
    }
    throw "Accepted $Fault"
}
$fake.baseline = & $checkpoint
$first = $fake.baseline | ConvertFrom-Json
if ($first.tunnel.port -ne $fake.port -or ($fake.requests -join ',') -ne '/readyz,/metrics') { throw 'wrong discovery' }
Write-Output 'PASS dynamic listener'
$null = & $checkpoint -Baseline baseline.json
$fake.port=54109
Assert-Rejected 'port drift' 'Mismatch in tunnel port' -Normal
Assert-Rejected 'same process changed port' 'client restart'
$fake.client=23
$fake.fault=''
$restored = & $checkpoint -Baseline baseline.json -AfterRestore | ConvertFrom-Json
if ($restored.tunnel.port -ne 54109 -or $restored.tunnel.pid -ne 23) { throw 'wrong restore' }
Write-Output 'PASS restored client and port'
$fake.server=12
Assert-Rejected 'scheduler drift' 'Mismatch in scheduler pid'
$fake.server=11
Assert-Rejected 'changed binary' 'Mismatch in tunnel sha256'
Assert-Rejected 'foreign' 'client identity'
Assert-Rejected 'two clients' 'client identity'
foreach ($case in 'missing','wildcard','two listeners','race') { Assert-Rejected $case 'diagnostic listener' }
foreach ($case in 'idle','wrong target','two targets','no reverse') { Assert-Rejected $case 'destination' }

Assert-Rejected 'redirect' 'diagnostic status'
Assert-Rejected 'missing metrics' 'Missing commands_queue_length'
$fake.fault=''
$fake.baseline = '{}'
Assert-Rejected 'empty baseline' 'baseline'
try { $null = & $checkpoint -AfterRestore; throw 'Accepted absent baseline' }
catch { if ($_.Exception.Message -ne 'Restoration requires a baseline') { throw } }
Write-Output 'PASS reject absent baseline'
