#requires -Version 7.0
<#
.SYNOPSIS
Print a read-only Session Scheduler cutover inventory as sanitized JSON.
.DESCRIPTION
Run as the Windows user who owns the installations. A path match is evidence of
association, not proof of ownership or authorization to remove an item. Reports
use fixed path aliases and omit raw arguments, endpoints, secrets and task names.
Compare snapshots before and after authorized actions, and verify manual-review
items separately. The earlier profile directory contains the new Connections
profile, so only its known files are listed. -TrialRoot scans only the known
relative filesystem layout.
#>
param([string]$TrialRoot)
$ErrorActionPreference = 'Stop'
$WarningPreference = 'SilentlyContinue'

if (!$TrialRoot -and !$IsWindows) { throw 'Live inventory requires Windows.' }
$base = if ($TrialRoot) { [IO.Path]::GetFullPath($TrialRoot) } else { $env:LOCALAPPDATA }
if (!$base) { throw 'Local application data location is unavailable.' }

# Read metadata one segment at a time so a junction never redirects a probe.
function Get-PathStatus([string]$Root, [string]$Relative, [switch]$Directory) {
    if ($IsWindows -and $Root -notmatch '^[A-Za-z]:[\\/]') { return 'unavailable' }
    $path = $Root
    $segments = @('') + @($Relative -split '/' | Where-Object { $_ })
    for ($i = 0; $i -lt $segments.Count; $i++) {
        if ($segments[$i]) { $path = Join-Path $path $segments[$i] }
        try { $flags = [IO.File]::GetAttributes($path) }
        catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return 'not-found' }
        catch { return 'unavailable' }
        if ($flags -band [IO.FileAttributes]::ReparsePoint) { return 'reparse-point' }
        $expectedDirectory = $Directory -or ($i -lt $segments.Count - 1)
        if ($flags.HasFlag([IO.FileAttributes]::Directory) -ne $expectedDirectory) { return 'unexpected-type' }
    }
    'present'
}

$binaryFiles = @('scheduler-desktop.exe','session-scheduler.exe','node.exe','transport/main.js')
$stateFiles = @('state/registry/sessions.sqlite','state/registry/sessions.sqlite-wal',
    'state/registry/sessions.sqlite-shm','state/event-subscriptions.json','state/pending-events.json',
    'state/revoked-event-grants.json',
    'state/workspaces.json','environment.json','oauth-grant.json','connection.json','tunnel.enc')
$layout = [ordered]@{
    'legacy-service' = @{ Path = 'SessionSchedulerLocal'; Files = $stateFiles + @(
        'session-scheduler.exe','Start-SessionScheduler.ps1','Get-DesktopMcpHeaders.ps1',
        'tunnel-client-v0.0.21/tunnel-client.exe') }
    'earlier-desktop' = @{ Path = 'Programs/Session Scheduler'; Files = $binaryFiles }
    'earlier-profile' = @{ Path = 'Session Scheduler'; Files = $stateFiles }
    'connections-desktop' = @{ Path = 'Programs/SessionSchedulerConnections'; Files = $binaryFiles }
    'connections-profile' = @{ Path = 'Session Scheduler/Connections'; Files = $stateFiles }
}
if ($TrialRoot) {
    $layout['trial-desktop'] = @{ Path = 'app'; Files = $binaryFiles }
    $layout['trial-profile'] = @{ Path = 'profile'; Files = $stateFiles }
}

$targets = @{}
$artifacts = @(foreach ($scope in $layout.Keys) {
    $entry = $layout[$scope]
    if ($scope -ne 'earlier-profile') {
        [ordered]@{ scope = $scope; artifact = '.'; status = Get-PathStatus $base $entry.Path -Directory }
    }
    foreach ($file in $entry.Files) {
        $relative = "$($entry.Path)/$file"
        $status = Get-PathStatus $base $relative
        $record = [ordered]@{ scope = $scope; artifact = $file; status = $status }
        if ($status -in 'present','not-found' -and $file -match '\.(exe|ps1)$') {
            $absolute = [IO.Path]::GetFullPath((Join-Path $base $relative))
            $targets[$absolute] = $record
        }
        $record
    }
})

# Store exact path matches only; never emit filenames/arguments from Windows.
function Find-LaunchTarget([string]$Execute, [string]$Arguments) {
    if (!$Execute) { return }
    $command = [Environment]::ExpandEnvironmentVariables($Execute.Trim('"'))
    if ($targets.ContainsKey($command)) { return $targets[$command] }
    if ([IO.Path]::GetFileName($command) -notmatch '^(powershell|pwsh)(\.exe)?$') { return }
    if ($Arguments -match '^(?:(?:-NoProfile|-NoLogo|-NonInteractive|-ExecutionPolicy \w+|-WindowStyle \w+)\s+)*-File\s+(?:"([^"]+)"|(\S+))(?:\s|$)') {
        $script = [Environment]::ExpandEnvironmentVariables($Matches[1] + $Matches[2])
        if ($targets.ContainsKey($script)) { return $targets[$script] }
    }
}
function Find-CommandTarget([string]$Command) {
    if ($Command -match '^\s*(?:"([^"]+)"|(\S+))(?:\s+(.*))?$') {
        Find-LaunchTarget ($Matches[1] + $Matches[2]) $Matches[3]
    }
}

$observations = [ordered]@{ processes = 'not-scanned'; startup = 'not-scanned' }
$processes = @()
$startup = @()
$shortcuts = @()
if (!$TrialRoot) {
    $observations.processes = 'exact-image-paths-only'
    $processes = @(foreach ($process in Get-Process -Name session-scheduler,scheduler-desktop,node,tunnel-client -ErrorAction SilentlyContinue) {
        try {
            $image = $process.Path
            if (!$image) { $observations.processes = 'incomplete'; continue }
            if (!$targets.ContainsKey($image)) { continue }
            $started = $process.StartTime.ToUniversalTime().ToString('o')
            [ordered]@{ scope = $targets[$image].scope; artifact = $targets[$image].artifact; pid = $process.Id; startedUtc = $started }
        } catch { $observations.processes = 'incomplete' }
    })
    $observations.startup = [ordered]@{}
    try {
        $programs = [Environment]::GetFolderPath('Programs')
        $shell = New-Object -ComObject WScript.Shell
        $shortcuts = @(foreach ($name in 'Session Scheduler.lnk','Session Scheduler/Session Scheduler.lnk') {
            $status = if ($programs) { Get-PathStatus $programs $name } else { 'unavailable' }
            $target = $null
            if ($status -eq 'present') {
                try {
                    $link = $shell.CreateShortcut((Join-Path $programs $name))
                    $target = Find-LaunchTarget $link.TargetPath $link.Arguments
                } catch { $status = 'unreadable' }
            }
            [ordered]@{ entry = $name; status = $status; scope = $target.scope; target = $target.artifact; targetStatus = $target.status }
        })
        $observations.startup['start-menu'] = 'known-entries-only'
    } catch { $observations.startup['start-menu'] = 'unavailable' }
    $startup = @(foreach ($source in 'startup-folders','run-keys','scheduled-tasks','services') {
        $observations.startup[$source] = 'exact-targets-only'
        try {
            $matchesByTarget = @(switch ($source) {
                'startup-folders' {
                    $shell = New-Object -ComObject WScript.Shell
                    foreach ($folder in 'Startup','CommonStartup') {
                        $directory = [Environment]::GetFolderPath($folder)
                        if (!$directory -or (Get-PathStatus $directory '' -Directory) -ne 'present') { continue }
                        $files = Get-ChildItem -LiteralPath $directory -File -Filter '*.lnk' -Force |
                            Where-Object { !($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }
                        foreach ($file in $files) {
                            $link = $shell.CreateShortcut($file.FullName)
                            Find-LaunchTarget $link.TargetPath $link.Arguments
                        }
                    }
                }
                'run-keys' {
                    foreach ($hive in 'HKCU:','HKLM:') {
                        foreach ($key in 'Run','RunOnce') {
                            $path = "$hive\Software\Microsoft\Windows\CurrentVersion\$key"
                            if (Test-Path -LiteralPath $path) {
                                $values = Get-Item -LiteralPath $path
                                foreach ($name in $values.GetValueNames()) { Find-CommandTarget ($values.GetValue($name)) }
                            }
                        }
                    }
                }
                'scheduled-tasks' {
                    foreach ($task in Get-ScheduledTask) {
                        foreach ($action in $task.Actions) { Find-LaunchTarget $action.Execute $action.Arguments }
                    }
                }
                'services' {
                    foreach ($service in Get-CimInstance Win32_Service -Property PathName) { Find-CommandTarget $service.PathName }
                }
            })
            foreach ($group in ($matchesByTarget | Group-Object { "$($_.scope)/$($_.artifact)" })) {
                $record = $group.Group[0]
                [ordered]@{ source = $source; scope = $record.scope; artifact = $record.artifact; targetStatus = $record.status; matches = $group.Count }
            }
        } catch { $observations.startup[$source] = 'unavailable' }
    })
}

$directories = [ordered]@{}
foreach ($scope in $layout.Keys) { $directories[$scope] = $layout[$scope].Path }

[ordered]@{
    schemaVersion = 1
    sampledUtc = [DateTime]::UtcNow.ToString('o')
    mode = if ($TrialRoot) { 'trial-files-only' } else { 'windows-local' }
    root = if ($TrialRoot) { '%TRIALROOT%' } else { '%LOCALAPPDATA%' }
    directories = $directories
    observations = $observations
    artifacts = $artifacts
    processes = $processes
    shortcuts = $shortcuts
    startup = $startup
    manualReview = @('credential-store-and-control-identities','dot-connectors','active-subscriptions',
        'remote-tunnels-and-proxies','custom-roots-and-indirect-startup','native-opencode-and-codex-history')
} | ConvertTo-Json -Depth 6
