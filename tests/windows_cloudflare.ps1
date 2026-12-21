# Explicit test only: publish an empty profile with a disposable OAuth client, not ChatGPT.
using namespace System.Windows.Automation
param([Parameter(Mandatory)][string]$Install,[Parameter(Mandatory)][string]$Cloudflared)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient
$Install=(Resolve-Path $Install).Path
$trial=[IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) ('scheduler-cloudflare-'+[guid]::NewGuid().ToString('N')))).FullName
$previous=$env:SCHEDULER_DESKTOP_PROFILE
$oldResource=$env:SCHEDULER_DESKTOP_TRIAL_HTTPS
$env:SCHEDULER_DESKTOP_PROFILE=$trial
$generation=[guid]::NewGuid().ToString('N')
$reservation=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$reservation.Start()
$port=$reservation.LocalEndpoint.Port
$base="http://127.0.0.1:$port"
$window=$null
$tunnel=$null
function Element($id) {
    $window.Refresh()
    if ($window.HasExited) {throw 'Test window closed'}
    if (!$window.MainWindowHandle -or $window.MainWindowTitle -ne 'Session Scheduler') {return}
    $root=[AutomationElement]::FromHandle($window.MainWindowHandle)
    if ($root.Current.ProcessId -ne $window.Id) {throw 'Wrong trial window'}
    $root.FindFirst([TreeScope]::Descendants,[PropertyCondition]::new([AutomationElement]::AutomationIdProperty,$id))
}
function Button($id) {
    $until=[datetime]::UtcNow.AddSeconds(18)
    do {
        $el=Element $id
        if ($el -and $el.Current.IsEnabled) { $el.GetCurrentPattern([InvokePattern]::Pattern).Invoke(); return }
        Start-Sleep -Milliseconds 150
    } while ([datetime]::UtcNow -lt $until)
    throw "Missing button $id"
}
function CloseTrial {
    if ($window -and !$window.HasExited) {
        $null=$window.CloseMainWindow()
        if (!$window.WaitForExit(6000)) { $window.Kill(); $window.WaitForExit() }
    }
}
function PublicRequest($path,$method='GET',$body=$null,$headers=@{},$type='application/json') {
    $params=@{Uri=$origin+$path;Method=$method;Headers=$headers;ContentType=$type;MaximumRedirection=0;SkipHttpErrorCheck=$true;NoProxy=$true;TimeoutSec=12}
    if ($null -ne $body) {$params.Body=$body}
    Invoke-WebRequest @params
}
$step='Quick Tunnel registration'
try {
    $info=[Diagnostics.ProcessStartInfo]::new($Cloudflared)
    $info.UseShellExecute=$false
    $info.CreateNoWindow=$true
    $info.RedirectStandardError=$true
    $info.RedirectStandardOutput=$true
    foreach ($a in 'tunnel','--no-autoupdate','--protocol','http2','--url',$base) {$info.ArgumentList.Add($a)}
    $tunnel=[Diagnostics.Process]::Start($info)
    $end=[datetime]::UtcNow.AddSeconds(45)
    do {
        $line=$tunnel.StandardError.ReadLineAsync()
        if (!$line.Wait(30000) -or $null -eq $line.Result) {throw 'Quick Tunnel unavailable'}
        if ($line.Result -match 'https://[a-z0-9-]+\.trycloudflare\.com') {$origin=$Matches[0];break}
    } while ([datetime]::UtcNow -lt $end)
    if (!$origin) {throw 'No Quick Tunnel hostname'}
    $drain=$tunnel.StandardError.ReadToEndAsync()
    $resource=$origin+'/mcp'
    $env:SCHEDULER_DESKTOP_TRIAL_HTTPS=$resource
    @{workspaces=@();connection=@{mode='https';generation=$generation;port=$port;resource=$resource}}|ConvertTo-Json -Depth 4|Set-Content "$trial/access.json" -Encoding utf8NoBOM
    $reservation.Stop()
    foreach ($run in 1,2) {
        # Windows HTTP and Node's DNS resolver can see a new Quick Tunnel at different times.
        # Wait for the packaged runtime to resolve IPv4; never substitute an address for the probe.
        $step="Quick Tunnel DNS $run"
        $until=[datetime]::UtcNow.AddSeconds(90)
        do {
            & "$Install/node.exe" -e "require('node:dns').resolve4(process.argv[1],(error,addresses)=>{process.exitCode=error||!addresses.length?1:0})" ([uri]$origin).Host
            if (!$LASTEXITCODE) {break}
            Start-Sleep -Seconds 3
        } while ([datetime]::UtcNow -lt $until)
        if ($LASTEXITCODE) {throw 'No Quick Tunnel IPv4 record in the packaged runtime'}
        $step="launch $run"
        $window=Start-Process "$Install/scheduler-desktop.exe" -PassThru
        Button connections
        $step="public challenge $run"
        $end=[datetime]::UtcNow.AddSeconds(55)
        do {
            try {$r=PublicRequest '/mcp' POST '{}'} catch {$r=$null; $reason=$_.Exception.InnerException.GetType().Name}
            if ($r.StatusCode -eq 401) {break}
            if ($tunnel.HasExited) {throw 'Tunnel exited'}
            Start-Sleep -Seconds 2
        } while ([datetime]::UtcNow -lt $end)
        if ($r.StatusCode -ne 401 -or !([string]$r.Headers['WWW-Authenticate']).Contains("$origin/.well-known/oauth-protected-resource/mcp")) {Write-Output "Challenge error: $reason"; throw 'Challenge failed'}
        $step="public boundaries $run"
        foreach ($path in '/sessions','/doctor','/revoke-grant') {
            if ((PublicRequest $path POST '{}').StatusCode -ne 404) {throw 'Private endpoint exposed'}
        }
        if ((PublicRequest '/mcp' POST '{}' @{Authorization='Bearer invalid'}).StatusCode -ne 401) {throw 'Invalid bearer accepted'}
        $metadata=(PublicRequest '/.well-known/oauth-protected-resource/mcp').Content|ConvertFrom-Json
        if ($metadata.resource -ne $resource -or $metadata.authorization_servers[0] -ne $origin) {throw 'Wrong resource'}
        $step="application probe $run"
        $root=[AutomationElement]::FromHandle($window.MainWindowHandle)
        foreach ($el in $root.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)) {
            if ($el.GetSupportedPatterns().ProgrammaticName -contains 'ScrollPatternIdentifiers.Pattern') {$el.GetCurrentPattern([ScrollPattern]::Pattern).SetScrollPercent(-1,100)}
        }
        $retried=$false
        $until=[datetime]::UtcNow.AddSeconds(20)
        do {
            foreach ($el in $root.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition)) {
                if ($el.GetSupportedPatterns().ProgrammaticName -contains 'ScrollPatternIdentifiers.Pattern') {$el.GetCurrentPattern([ScrollPattern]::Pattern).SetScrollPercent(-1,0)}
            }
            $labels=$root.FindAll([TreeScope]::Descendants,[Condition]::TrueCondition).Current.Name
            if ($labels -match 'HTTPS verificado') {break}
            if (!$retried) {
                $retry=Element 'dot-retry'
                try {
                    if ($retry -and $retry.Current.IsEnabled) {
                        $retry.GetCurrentPattern([InvokePattern]::Pattern).Invoke()
                        $retried=$true
                    }
                } catch [ElementNotAvailableException] {
                    # Recovery can remove the button before invocation. Read the next probe.
                }
            }
            Start-Sleep -Milliseconds 350
        } while ([datetime]::UtcNow -lt $until)
        if (!($labels -match 'HTTPS verificado')) {throw 'Application probe failed'}
        Write-Output "PASS $run : Cloudflare TLS, app probe, protected resource, no/invalid token 401, admin 404"
        if ($run -eq 1) {
            $step='disposable OAuth client'
            $callback='https://chatgpt.com/connector_platform_oauth_redirect'
            $client=((PublicRequest '/oauth/register' POST (@{redirect_uris=@($callback)}|ConvertTo-Json)).Content|ConvertFrom-Json).client_id
            $verifier=[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
            $challenge=[Convert]::ToBase64String([Security.Cryptography.SHA256]::HashData([Text.Encoding]::ASCII.GetBytes($verifier))).TrimEnd('=').Replace('+','-').Replace('/','_')
            $request=@{client_id=$client;resource=$resource;redirect_uri=$callback;response_type='code';code_challenge_method='S256';code_challenge=$challenge}
            $page=Invoke-WebRequest "$origin/oauth/authorize" -NoProxy -Body $request -SessionVariable cookies -MaximumRedirection 0 -TimeoutSec 12
            if ($page.Content -notmatch '<code>([a-zA-Z0-9_-]{16})</code>') {throw 'No pending trial'}
            $handle=$Matches[1]
            $step='verify isolated request'
            $until=[datetime]::UtcNow.AddSeconds(15)
            do {$field=Element dot-browser-code; if($field){break}; Start-Sleep -Milliseconds 200}while([datetime]::UtcNow -lt $until)
            if (!$field) {throw 'Missing request'}
            $field.GetCurrentPattern([ValuePattern]::Pattern).SetValue($handle)
            Button dot-approve
            $step='intercept synthetic redirect'
            $redirect=Invoke-WebRequest "$origin/oauth/authorize" -NoProxy -Method Post -Body @{handle=$handle} -WebSession $cookies -Headers @{Origin=$origin} -MaximumRedirection 0 -SkipHttpErrorCheck -TimeoutSec 12 -ErrorAction SilentlyContinue
            if ($redirect.StatusCode -ne 303 -or !([string]$redirect.Headers.Location).StartsWith($callback+'?')) {throw 'Expected 303'}
            $code=[Web.HttpUtility]::ParseQueryString(([uri][string]$redirect.Headers.Location).Query)['code']
            $step='exchange code'
            $form=@{grant_type='authorization_code';code=$code;code_verifier=$verifier;client_id=$client;resource=$resource;redirect_uri=$callback}
            $token=((PublicRequest '/oauth/token' POST $form @{} 'application/x-www-form-urlencoded').Content|ConvertFrom-Json).access_token
            if (!$token) {throw 'No token'}
        }
        $step="read $run"
        $reply=PublicRequest '/mcp' POST '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_sessions","arguments":{}}}' @{Authorization="Bearer $token"}
        if ($reply.StatusCode -ne 200 -or ($reply.Content|ConvertFrom-Json).result.content[0].text -ne '[]') {throw 'Expected empty session list'}
        Write-Output "PASS $run : public MCP list_sessions returned [] with same test grant"
        if ($run -eq 2) {
            $step='public revocation'
            $r=PublicRequest '/oauth/revoke' POST @{client_id=$client;token=$token} @{} 'application/x-www-form-urlencoded'
            if ($r.StatusCode -ne 200 -or (PublicRequest '/mcp' POST '{}' @{Authorization="Bearer $token"}).StatusCode -ne 401) {throw 'Revocation failed'}
            Write-Output 'PASS: previous grant rejected after revocation (401)'
        }
        CloseTrial
    }
} catch {
    throw "Failure at $step (line $($_.InvocationInfo.ScriptLineNumber), $($_.Exception.GetType().Name), HTTP $($r.StatusCode))"
} finally {
    if ($tunnel -and !$tunnel.HasExited) { $tunnel.Kill(); $tunnel.WaitForExit() }
    $reservation.Stop()
    CloseTrial
    $env:SCHEDULER_DESKTOP_PROFILE=$previous
    $env:SCHEDULER_DESKTOP_TRIAL_HTTPS=$oldResource
    if ($resource) {
        Push-Location $Install
        try {
            $cleanup=@"
const {createHash}=require('node:crypto');const {AsyncEntry}=require('./transport/node_modules/@napi-rs/keyring');
const hash=(s,f='hex')=>createHash('sha256').update(s).digest(f);
const [dir,resource,generation]=process.argv.slice(1);
const entry=name=>new AsyncEntry('Session Scheduler',hash(dir)+'-'+name);
(async()=>{const grant=entry('grant-'+generation),id=await grant.getPassword();
if(id)await entry('access-'+hash(JSON.stringify(['https',new URL(resource).origin,'chatgpt',null,resource,'local-owner',id]))).deleteCredential();
await grant.deleteCredential();await entry('issuer-'+hash(JSON.stringify([resource,generation]),'base64url')).deleteCredential()})().catch(()=>{process.exitCode=1});
"@
            & "$Install/node.exe" -e $cleanup $trial $resource $generation
            if ($LASTEXITCODE) {throw 'Trial credential cleanup failed'}
        } finally {Pop-Location}
    }
    Write-Output 'Closed disposable gateway and Quick Tunnel'
}
