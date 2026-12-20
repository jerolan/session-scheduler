# Read the installed release UI without Rune's debug flags or global keyboard/mouse input.
using namespace System.Windows.Automation
param(
    [Parameter(Mandatory)][string]$DesktopExe,
    [Parameter(Mandatory)][string]$Tree,
    [Parameter(Mandatory)][ValidateSet('sessions','history','doctor','connections')][string]$Scene,
    [string]$Actions = ''
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
foreach ($path in @($DesktopExe,$Tree,$env:SCHEDULER_DESKTOP_PROFILE)) {
    if (![IO.Path]::IsPathFullyQualified([string]$path)) { throw 'Expected absolute paths and an isolated desktop profile' }
}
$steps = if ($Actions) { $Actions.Split(',') }
foreach ($key in $steps) {
    if (($Scene -eq 'doctor' -and $key -in 'secure','open','refresh') -or
        ($Scene -eq 'connections' -and $key -in 'dot-connect','dot-review','dot-cancel-draft','refresh','dot-cancel-publication')) { continue }
    throw 'Invalid action for the selected scene'
}

if ($steps -contains 'dot-cancel-publication') {
    $trial = [IO.Path]::GetFullPath($env:SCHEDULER_DESKTOP_PROFILE)
    if ((Split-Path $trial) -ne [IO.Path]::GetTempPath().TrimEnd('\') -or
        (Split-Path $trial -Leaf) -notmatch '^rune-secure-test-[a-zA-Z0-9_-]+$') { throw 'Refusing revocation outside a disposable secure test' }
}

function Get-RuneElements {
    $window.Refresh()
    if ($window.HasExited) { throw "Rune exited with code $($window.ExitCode)" }
    if ($window.MainWindowHandle -eq [IntPtr]::Zero) { return }
    $root = [AutomationElement]::FromHandle($window.MainWindowHandle)
    if ($root.Current.ProcessId -ne $window.Id) { throw 'Unexpected window owner' }
    $root.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)
}

function Wait-RuneElement([string]$Id, [string]$Title) {
    $deadline = [DateTime]::UtcNow.AddSeconds(12)
    do {
        foreach ($element in Get-RuneElements) {
            $current = $element.Current
            if ($Id -and $current.AutomationId -eq $Id -and $current.ControlType -eq [ControlType]::Button) {
                return $element
            }
            if ($Title -and $current.ControlType -eq [ControlType]::Text -and $current.Name -eq $Title) {
                return $element
            }
        }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timed out waiting for Rune element $Id $Title"
}

function Invoke-RuneButton([string]$Id) {
    $button = Wait-RuneElement -Id $Id
    $button.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
}

$window = Start-Process -FilePath $DesktopExe -PassThru -WindowStyle Hidden
try {
    $null = Wait-RuneElement -Id 'refresh'
    if ($Scene -ne 'sessions') {
        Invoke-RuneButton $Scene
        $title = switch ($Scene) {
            'history' { 'Historial' }
            'doctor' { 'Diagnóstico' }
            'connections' { 'Conexiones' }
        }
        $null = Wait-RuneElement -Title $title
    }
    foreach ($key in $steps) {
        # Give the asynchronous transport its diagnostic interval before refreshing the view.
        if ($key -eq 'refresh') { Start-Sleep -Seconds 3 }
        if ($key -eq 'dot-cancel-publication') {
            foreach ($el in Get-RuneElements) {
                if ($el.GetSupportedPatterns().ProgrammaticName -contains 'ScrollPatternIdentifiers.Pattern') {
                    $el.GetCurrentPattern([ScrollPattern]::Pattern).SetScrollPercent(-1,100)
                }
            }
        }
        Invoke-RuneButton $key
        if ($key -eq 'dot-cancel-publication') {
            $null = Wait-RuneElement -Title 'Acceso de Dot revocado'
        } else {
            Start-Sleep -Milliseconds 350
        }
    }
    $labels = foreach ($element in Get-RuneElements) {
        $current = $element.Current
        if ($current.Name -and $current.ControlType -in [ControlType]::Text,[ControlType]::Button) {
            $current.Name
        }
    }
    ConvertTo-Json -InputObject @($labels) | Set-Content -LiteralPath $Tree -Encoding utf8
} finally {
    if (!$window.HasExited) {
        if (!$window.CloseMainWindow() -or !$window.WaitForExit(4000)) {
            $window.Kill()
            $window.WaitForExit()
        }
    }
    $window.Dispose()
}
