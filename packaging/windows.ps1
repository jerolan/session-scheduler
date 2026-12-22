#requires -Version 7.0
# Build on Windows, or package a prebuilt x64 Windows payload on Linux.
param([string]$WindowsX64Payload)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($IsWindows) {
    if ($WindowsX64Payload) { throw 'Build from source on Windows; -WindowsX64Payload is for Linux.' }
    $npm = 'npm.cmd'
    $npmTarget = @()
} elseif ($IsLinux -and $WindowsX64Payload) {
    $WindowsX64Payload = (Resolve-Path -LiteralPath $WindowsX64Payload).ProviderPath
    $npm = 'npm'
    $npmTarget = @('--os=win32','--cpu=x64')
} else {
    throw 'On Linux, supply a directory with x64 Windows session-scheduler.exe, scheduler-desktop.exe and node.exe.'
}

Push-Location (Split-Path $PSScriptRoot)
try {
    $stage = Join-Path $PWD 'target/package'
    if (Test-Path -LiteralPath $stage) { throw 'Use a clean staging directory for the installer.' }
    if ($IsWindows) {
        cargo build --release --locked
        cargo build --release --locked --manifest-path desktop/Cargo.toml
        $binaries = 'target/release/session-scheduler.exe','desktop/target/release/scheduler-desktop.exe',(Get-Command node.exe).Source
    } else {
        $binaries = @('session-scheduler.exe','scheduler-desktop.exe','node.exe' | ForEach-Object {
            $file = Join-Path $WindowsX64Payload $_
            if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing Windows payload: $_" }
            $file
        })
    }
    New-Item -ItemType Directory -Path "$stage/transport","$stage/adapter","$stage/claude" | Out-Null
    Copy-Item -LiteralPath $binaries -Destination $stage
    Copy-Item -LiteralPath 'packaging/codex-acp.cmd' -Destination $stage
    Get-ChildItem -LiteralPath 'transport' -Filter '*.js' -File |
        Where-Object Name -NotLike '*.test.js' | Copy-Item -Destination "$stage/transport"
    Copy-Item -LiteralPath 'transport/package.json','transport/package-lock.json' -Destination "$stage/transport"
    Copy-Item -LiteralPath 'packaging/adapter/package.json','packaging/adapter/package-lock.json' -Destination "$stage/adapter"
    Copy-Item -LiteralPath 'packaging/claude/ask.mjs','packaging/claude/package.json','packaging/claude/package-lock.json' -Destination "$stage/claude"
    & $npm ci --prefix "$stage/claude" --ignore-scripts --omit=optional --omit=dev @npmTarget
    if ($LASTEXITCODE) { throw 'Claude SDK installation failed' }
    & $npm ci --prefix "$stage/transport" --ignore-scripts --omit=dev --include=optional @npmTarget
    if ($LASTEXITCODE) { throw 'Transport installation failed' }
    & $npm ci --prefix "$stage/adapter" --ignore-scripts --include=optional @npmTarget
    if ($LASTEXITCODE) { throw 'Adapter installation failed' }

    if ($IsWindows) {
        & "$stage/node.exe" "$PSScriptRoot/../tests/packaged_codex.mjs" "$stage"
        if ($LASTEXITCODE) { throw 'Bundled Codex CLI or ACP setup failed' }
        rustc --edition=2021 tests/fixtures/claude_sdk_cli.rs -o target/claude_sdk_cli.exe
        Copy-Item -LiteralPath tests/fixtures/claude_sdk.mjs -Destination target
        & "$stage/node.exe" "$PSScriptRoot/../tests/claude_questions.mjs" "$stage/session-scheduler.exe" --fixture "$PWD/target/claude_sdk_cli.exe"
        if ($LASTEXITCODE) { throw 'Claude SDK stdio contract failed' }
        $makensis = 'makensis.exe'
        $define = '/D'
    } else {
        # A foreign-target npm install must contain both optional Windows binaries.
        if (!(Test-Path -LiteralPath "$stage/transport/node_modules/@napi-rs/keyring-win32-x64-msvc" -PathType Container) -or
            !(Test-Path -LiteralPath "$stage/adapter/node_modules/@openai/codex-win32-x64" -PathType Container)) {
            throw 'Missing Windows x64 native dependencies. Use npm with --os and --cpu support.'
        }
        $makensis = 'makensis'
        $define = '-D'
    }
    $stage = (Resolve-Path -LiteralPath $stage).ProviderPath
    $version = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
    if (!$version) { throw "Missing product version" }
    $output = Join-Path (Split-Path $stage) 'SessionSchedulerSetup.exe'
    & $makensis "${define}VERSION=$version" "${define}STAGE=$stage" "${define}INSTALLER=$output" (Resolve-Path -LiteralPath 'packaging/windows.nsi').ProviderPath
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $output -PathType Leaf)) { throw 'NSIS packaging failed' }
} finally { Pop-Location }
