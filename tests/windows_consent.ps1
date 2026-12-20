# Exercise a disposable OAuth client on loopback, never the user's connector or browser.
using namespace System.Windows.Automation
param([Parameter(Mandatory)][string]$Install)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
$Install = (Resolve-Path -LiteralPath $Install).Path
$trial = [IO.Directory]::CreateTempSubdirectory('scheduler-consent-').FullName
$previous = $env:SCHEDULER_DESKTOP_PROFILE
$env:SCHEDULER_DESKTOP_PROFILE = $trial
$generation = [guid]::NewGuid().ToString('N')
$origin = 'https://scheduler.invalid'
$resource = "$origin/mcp"
$reservation = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$reservation.Start()
$port = $reservation.LocalEndpoint.Port
$reservation.Stop()
$base = "http://127.0.0.1:$port"
@{workspaces=@($trial);connection=@{mode='https';generation=$generation;port=$port;resource=$resource}} |
    ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$trial/access.json" -Encoding utf8NoBOM
function Control([string]$Id) {
    $deadline = [datetime]::UtcNow.AddSeconds(18)
    do {
        $window.Refresh()
        if ($window.HasExited) {throw 'Trial app exited'}
        if ($window.MainWindowHandle -and $window.MainWindowTitle -eq 'Session Scheduler') {
            $root = [AutomationElement]::FromHandle($window.MainWindowHandle)
            if ($root.Current.ProcessId -ne $window.Id) {throw 'Unexpected window owner'}
            $element = $root.FindFirst([TreeScope]::Descendants,[PropertyCondition]::new([AutomationElement]::AutomationIdProperty,$Id))
            if ($element) {return $element}
        }
        Start-Sleep -Milliseconds 120
    } while ([datetime]::UtcNow -lt $deadline)
    throw "Missing control: $Id"
}
$window = $null
try {
    $window = Start-Process "$Install/scheduler-desktop.exe" -PassThru
    (Control connections).GetCurrentPattern([InvokePattern]::Pattern).Invoke()
    $null = Control dot-copy-url
    $deadline = [datetime]::UtcNow.AddSeconds(18)
    do {
        $listener = Get-NetTCPConnection -State Listen -LocalPort $port -LocalAddress 127.0.0.1 -ErrorAction SilentlyContinue
        if ($listener) {break}
        Start-Sleep -Milliseconds 200
    } while ([datetime]::UtcNow -lt $deadline)
    if (!$listener -or (Get-Process -Id $listener.OwningProcess).Path -ne (Join-Path $Install 'node.exe')) {throw 'Invalid gateway'}
    $callback = 'https://chatgpt.com/connector_platform_oauth_redirect'
    $registration = Invoke-RestMethod "$base/oauth/register" -Method Post -ContentType application/json -Body (@{redirect_uris=@($callback)}|ConvertTo-Json) -NoProxy -MaximumRedirection 0
    $query = @{client_id=$registration.client_id;redirect_uri=$callback;resource=$resource;response_type='code';code_challenge_method='S256';code_challenge='E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM'}
    $page = Invoke-WebRequest "$base/oauth/authorize" -Body $query -NoProxy -MaximumRedirection 0
    if ($page.Content -notmatch '<code>([a-zA-Z0-9_-]{16})</code>') {throw 'No verification code'}
    $code = $Matches[1]
    $field = Control dot-browser-code
    $approve = Control dot-approve
    $bounds = $window.MainWindowHandle
    $rect = [AutomationElement]::FromHandle($bounds).Current.BoundingRectangle
    if ($approve.Current.IsEnabled -or $approve.Current.IsOffscreen -or !$rect.Contains($approve.Current.BoundingRectangle)) {throw 'Approval hidden or enabled before verification'}
    $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue($code)
    $deadline = [datetime]::UtcNow.AddSeconds(5)
    do {
        $enabled = (Control dot-approve).Current.IsEnabled
        if ($enabled) {break}
        Start-Sleep -Milliseconds 100
    } while ([datetime]::UtcNow -lt $deadline)
    if (!$enabled) {throw 'Matching code did not enable local decision'}
    (Control dot-deny).GetCurrentPattern([InvokePattern]::Pattern).Invoke()
    $null = Control dot-copy-url
    Write-Output 'PASS: consent appeared without refresh or scroll, required matching code, and cleared after rejection'
} finally {
    $env:SCHEDULER_DESKTOP_PROFILE = $previous
    if ($window -and !$window.HasExited) {
        $null = $window.CloseMainWindow()
        if (!$window.WaitForExit(6000)) { $window.Kill(); $window.WaitForExit() }
    }
    Push-Location $Install
    try {
        $cleanup = @"
const {createHash}=require('node:crypto');const {createRequire}=require('node:module');
const {AsyncEntry}=createRequire(require('node:path').resolve('transport/main.js'))('@napi-rs/keyring');
const hash=s=>createHash('sha256').update(s).digest('hex');
const [dir,resource,generation]=process.argv.slice(1);
new AsyncEntry('Session Scheduler',hash(dir)+'-issuer-'+createHash('sha256').update(JSON.stringify([resource,generation])).digest('base64url')).deleteCredential().catch(()=>{process.exitCode=1});
"@
        & "$Install/node.exe" -e $cleanup $trial $resource $generation
        if ($LASTEXITCODE) {throw 'Failed to clear trial credential'}
    } finally { Pop-Location }
}
