using namespace System.Windows.Automation
param([int]$DesktopId, [string]$Title, [string]$Message)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
if (!$DesktopId) {
    $root = [AutomationElement]::RootElement
    $bar = $root.FindFirst([TreeScope]::Children, [PropertyCondition]::new([AutomationElement]::ClassNameProperty, 'Shell_TrayWnd'))
    if (!$bar) { exit 2 }
    $icon = $bar.FindFirst([TreeScope]::Descendants, [PropertyCondition]::new([AutomationElement]::NameProperty, 'Session Scheduler'))
    if (!$icon -or $icon.Current.IsOffscreen -or !$icon.Current.IsKeyboardFocusable) { exit 2 }
    Add-Type -AssemblyName System.Windows.Forms
    $icon.SetFocus()
    [System.Windows.Forms.SendKeys]::SendWait('+{F10}')
    Start-Sleep -Milliseconds 500
    $item = $root.FindFirst([TreeScope]::Descendants, [PropertyCondition]::new([AutomationElement]::NameProperty, $Title))
    if (!$item) {
        [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
        exit 2
    }
    $item.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
    Write-Host "Invoked tray item: $Title"
    exit 0
}
$window = Get-Process -Id $DesktopId
$deadline = [DateTime]::UtcNow.AddSeconds(30)
$opened = $false
do {
    Start-Sleep -Milliseconds 150
    $window.Refresh()
    if ($window.HasExited) { throw 'Desktop exited' }
    if (!$window.MainWindowHandle) { continue }
    $root = [AutomationElement]::FromHandle($window.MainWindowHandle)
    $elements = $root.FindAll([TreeScope]::Descendants, [Condition]::TrueCondition)
    if (!$opened) {
        foreach ($el in $elements) {
            if ($el.Current.AutomationId -eq 'diagnostics') {
                $el.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
                $opened = $true
                break
            }
        }
        continue
    }
    $labels = foreach ($el in $elements) { $el.Current.Name }
    if ($labels -contains $Title -and $labels -contains $Message) {
        Write-Host "Diagnóstico: $Title / $Message"
        exit 0
    }
} while ([DateTime]::UtcNow -lt $deadline)
throw "Missing $Title or $Message in Diagnóstico (opened: $opened)"
