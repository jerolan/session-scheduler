# Read the installed release UI without Rune's debug flags or global keyboard/mouse input.
using namespace System.Windows.Automation
param(
    [Parameter(Mandatory)][string]$DesktopExe,
    [Parameter(Mandatory)][string]$Tree,
    [Parameter(Mandatory)][ValidateSet('sessions','archived','connections','diagnostics')][string]$Scene,
    [string]$Actions = ''
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
foreach ($path in @($DesktopExe,$Tree,$env:SCHEDULER_DESKTOP_PROFILE)) {
    if (![IO.Path]::IsPathFullyQualified([string]$path)) { throw 'Expected absolute paths and an isolated desktop profile' }
}
$steps = if ($Actions) { $Actions.Split(',') }
foreach ($key in $steps) {
    if ($Scene -eq 'diagnostics' -and $key -in 'refresh','check-route') { continue }
    if ($Scene -eq 'connections' -and $key -in 'banner-diagnostics','secure','open','dot-connect','dot-review','dot-cancel-draft','refresh','dot-cancel-publication') { continue }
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
            if ($Id -and $current.AutomationId -eq $Id -and $current.ControlType -in [ControlType]::Button,[ControlType]::CheckBox) {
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
    if ($button.Current.ControlType -eq [ControlType]::CheckBox) {
        $button.GetCurrentPattern([TogglePattern]::Pattern).Toggle()
    } else {
        $button.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
    }
}

$window = Start-Process -FilePath $DesktopExe -PassThru -WindowStyle Hidden
try {
    $null = Wait-RuneElement -Id 'refresh'
    if ($Scene -eq 'archived') {
        Invoke-RuneButton 'show-archived'
        Start-Sleep -Milliseconds 350
    } elseif ($Scene -eq 'diagnostics') {
        Invoke-RuneButton 'diagnostics'
        $null = Wait-RuneElement -Title 'Revisión por etapas'
        $null = Wait-RuneElement -Id 'check-route'
    } elseif ($Scene -eq 'connections') {
        Invoke-RuneButton 'connections'
        $null = Wait-RuneElement -Title 'Servicio local'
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
        if ($key -eq 'banner-diagnostics') {
            $null = Wait-RuneElement -Title 'Revisión por etapas'
            $Scene = 'diagnostics'
        }
        if ($key -eq 'dot-cancel-publication') {
            $null = Wait-RuneElement -Title 'Acceso de Dot revocado'
        } else {
            Start-Sleep -Milliseconds 350
        }
    }
    $labels = foreach ($element in Get-RuneElements) {
        $current = $element.Current
        if ($current.Name -and $current.ControlType -in [ControlType]::Text,[ControlType]::Button,[ControlType]::CheckBox) {
            $current.Name
        }
    }
    $activity = @($labels | Where-Object { $_ -match '^Última (lectura|suscripción):' })
    if ($Scene -eq 'diagnostics') {
        foreach ($date in $activity) {
            if ($date -notmatch '^Última (lectura|suscripción): \d{4}-\d{2}-\d{2} \d{2}:\d{2} UTC$') {
                throw "Unexpected Dot activity date: $date"
            }
        }
    }
    if ($Scene -eq 'connections') {
        if ($activity.Count) { throw 'Unexpected diagnostic dates' }
        foreach ($moved in 'Lectura MCP','Suscripción','Suscripción de finalización','Entrega de eventos') {
            if ($labels -contains $moved) { throw "Unexpected diagnostic row: $moved" }
        }
        if ($labels -contains 'Operativo' -and $labels -notcontains 'Acceso remoto') {
            throw 'Missing remote access row'
        }
        if ($labels -contains "Túnel · Reconectando" -and $labels -contains "La comprobación de la ruta falló") {
            throw "OpenTunnel reconnection reported as a failure"
        }
        if ($labels -contains 'Reintentar ruta') { throw 'Obsolete route retry' }
        $route = $labels -contains 'OpenTunnel integrado' -or $labels -contains 'URL HTTPS propia' -or
            $labels -contains 'Secure MCP Tunnel'
        if ($route -and $labels -notcontains 'Solo local' -and $labels -notcontains 'Reintentar limpieza') {
            $secure = $labels -contains 'Secure MCP Tunnel'
            if ($secure -and $labels -contains 'Retirar conexión') {
                # A revoked Secure grant hides the bearer until the connection is set up again.
                if ($labels -notcontains 'No autorizado' -or $labels -contains 'Bearer MCP' -or
                    $labels -contains 'Abrir ChatGPT') { throw 'Unexpected revoked Secure connection' }
                ConvertTo-Json -InputObject @($labels) | Set-Content -LiteralPath $Tree -Encoding utf8
                return
            }
            $credential = if ($secure) { 'Bearer MCP' } else { 'URL MCP' }
            if ($labels -notcontains $credential) { throw "Missing $credential row" }
            $states = @($labels | Where-Object { $_ -in 'Autorizado','No autorizado','Solicitud pendiente' })
            if ($labels -notcontains 'Dot' -or $states.Count -ne 1) { throw 'Expected one Dot status' }
            if (($labels -contains 'Abrir ChatGPT') -ne ($states[0] -eq 'No autorizado')) {
                throw 'Unexpected ChatGPT action'
            }
            # A pending request can coexist with an existing grant.
            $granted = $states[0] -eq 'Autorizado' -or
                ($states[0] -eq 'Solicitud pendiente' -and $labels -contains 'Revocar acceso')
            $action = if ($granted) { 'Revocar' } else { 'Cancelar' }
            if ($labels -notcontains $action -or ($labels -contains 'Revocar acceso') -ne $granted -or
                ($labels -contains 'Cancelar conexión') -eq $granted) {
                throw 'Unexpected connection management action'
            }
            if ($secure -or $labels -notcontains 'Esperando la URL MCP…') {
                $copyId = if ($secure) { 'dot-copy-bearer' } else { 'dot-copy-url' }
                $copy = Wait-RuneElement -Id $copyId
                if (!$copy.Current.IsEnabled -or $copy.Current.Name -ne 'Copiar') { throw 'Missing MCP copy action' }
            }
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
