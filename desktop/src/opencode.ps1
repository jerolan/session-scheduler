# Called only for a profile that explicitly opted into the running Windows service.
if (![Console]::IsOutputRedirected) { exit 1 }
$ErrorActionPreference = 'Stop'
$service = @(Get-Process -Name opencode-cli | Where-Object { $_.Path -and $_.SessionId -eq (Get-Process -Id $PID).SessionId })
foreach ($process in $service) {
    $cli = $process.Path
    $signature = Get-AuthenticodeSignature -LiteralPath $cli
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O="Anomaly Innovations, Inc https://anoma.ly/"') { continue }
    $url = (& $cli service status | Out-String).Trim()
    if ($LASTEXITCODE -or $url -notmatch '^http://127\.0\.0\.1:(\d{1,5})/?$') { continue }
    $listener = Get-NetTCPConnection -State Listen -LocalAddress 127.0.0.1 -LocalPort ([int]$Matches[1])
    if ($listener.OwningProcess -ne $process.Id -or $process.HasExited) { continue }
    $password = (& $cli service get password | Out-String).Trim()
    if ($LASTEXITCODE -or !$password) { continue }
    [Console]::Out.WriteLine($url)
    [Console]::Out.WriteLine($password)
    exit 0
}
exit 1
