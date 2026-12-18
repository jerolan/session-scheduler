# Build on Windows with Rust, Node 22+ and NSIS on the build host.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location (Split-Path $PSScriptRoot)
try {
    cargo build --release --locked
    cargo build --release --locked --manifest-path desktop/Cargo.toml
    $stage = Join-Path $PWD 'target/package'
    if (Test-Path -LiteralPath $stage) { throw 'Use a clean staging directory for the installer.' }
    New-Item -ItemType Directory -Path "$stage/transport","$stage/adapter" | Out-Null
    Copy-Item -LiteralPath 'target/release/session-scheduler.exe','desktop/target/release/scheduler-desktop.exe','packaging/codex-acp.cmd',(Get-Command node.exe).Source -Destination $stage
    Copy-Item -LiteralPath 'transport/main.js','transport/ingress.js','transport/profile.js','transport/service.js','transport/package.json','transport/package-lock.json' -Destination "$stage/transport"
    Copy-Item -LiteralPath 'packaging/adapter/package.json','packaging/adapter/package-lock.json' -Destination "$stage/adapter"
    npm.cmd ci --prefix "$stage/transport" --ignore-scripts --omit=dev
    npm.cmd ci --prefix "$stage/adapter" --ignore-scripts --include=optional
    if ($LASTEXITCODE -ne 0) { throw "Adapter installation failed" }
    & "$stage/node.exe" "$stage/adapter/node_modules/@openai/codex/bin/codex.js" --version
    if ($LASTEXITCODE -ne 0) { throw "Bundled Codex CLI failed" }
    # NSIS resolves wildcards relative to the script directory and expects Windows separators.
    $stage = (Resolve-Path -LiteralPath $stage).ProviderPath
    $output = Join-Path (Split-Path $stage) 'SessionSchedulerSetup.exe'
    makensis.exe "/DSTAGE=$stage" "/DINSTALLER=$output" (Resolve-Path -LiteralPath 'packaging/windows.nsi').ProviderPath
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $output -PathType Leaf)) { throw 'NSIS packaging failed' }
} finally { Pop-Location }
