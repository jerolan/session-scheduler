# Build on Windows with Rust, Node 22+ and NSIS on the build host.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location (Split-Path $PSScriptRoot)
try {
    cargo build --release --locked
    cargo build --release --locked --manifest-path desktop/Cargo.toml
    $stage = Join-Path $PWD 'target/package'
    if (Test-Path -LiteralPath $stage) { throw 'Use a clean staging directory for the installer.' }
    New-Item -ItemType Directory -Path "$stage/transport","$stage/adapter","$stage/claude" | Out-Null
    Copy-Item -LiteralPath 'target/release/session-scheduler.exe','desktop/target/release/scheduler-desktop.exe','packaging/codex-acp.cmd',(Get-Command node.exe).Source -Destination $stage
    Copy-Item -LiteralPath 'transport/main.js','transport/ingress.js','transport/profile.js','transport/service.js','transport/package.json','transport/package-lock.json' -Destination "$stage/transport"
    Copy-Item -LiteralPath 'packaging/adapter/package.json','packaging/adapter/package-lock.json' -Destination "$stage/adapter"
    Copy-Item -LiteralPath 'packaging/claude/ask.mjs','packaging/claude/package.json','packaging/claude/package-lock.json' -Destination "$stage/claude"
    npm.cmd ci --prefix "$stage/claude" --ignore-scripts --omit=optional --omit=dev
    if ($LASTEXITCODE) { throw "Claude SDK installation failed" }
    npm.cmd ci --prefix "$stage/transport" --ignore-scripts --omit=dev
    npm.cmd ci --prefix "$stage/adapter" --ignore-scripts --include=optional
    if ($LASTEXITCODE -ne 0) { throw "Adapter installation failed" }
    & "$stage/node.exe" "$PSScriptRoot/../tests/packaged_codex.mjs" "$stage"
    if ($LASTEXITCODE -ne 0) { throw "Bundled Codex CLI or ACP setup failed" }
    rustc --edition=2021 tests/fixtures/claude_sdk_cli.rs -o target/claude_sdk_cli.exe
    Copy-Item -LiteralPath tests/fixtures/claude_sdk.mjs -Destination target
    & "$stage/node.exe" "$PSScriptRoot/../tests/claude_questions.mjs" "$stage/session-scheduler.exe" --fixture "$PWD/target/claude_sdk_cli.exe"
    if ($LASTEXITCODE) { throw "Claude SDK stdio contract failed" }
    # NSIS resolves wildcards relative to the script directory and expects Windows separators.
    $stage = (Resolve-Path -LiteralPath $stage).ProviderPath
    $output = Join-Path (Split-Path $stage) 'SessionSchedulerSetup.exe'
    makensis.exe "/DSTAGE=$stage" "/DINSTALLER=$output" (Resolve-Path -LiteralPath 'packaging/windows.nsi').ProviderPath
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $output -PathType Leaf)) { throw 'NSIS packaging failed' }
} finally { Pop-Location }
