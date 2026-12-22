#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo 'Build on a macOS host with Xcode tools.' >&2; exit 1; }
cargo build --locked --release
cargo build --locked --release --manifest-path desktop/Cargo.toml
root=$(mktemp -d)
app="$root/Session Scheduler.app"
bin="$app/Contents/MacOS"
mkdir -p "$bin/transport" "$bin/adapter"
cp -R packaging/macos/Library "$app/Contents/"
cp target/release/session-scheduler desktop/target/release/scheduler-desktop packaging/codex-acp "$bin/"
cp "$(command -v node)" "$bin/node"
cp transport/main.js transport/service.js transport/profile.js transport/ingress.js transport/byo.js transport/issuer.js transport/package*.json "$bin/transport/"
cp packaging/adapter/package*.json "$bin/adapter/"
npm ci --prefix "$bin/transport" --ignore-scripts --omit=dev
npm ci --prefix "$bin/adapter" --ignore-scripts --include=optional
"$bin/node" "$bin/adapter/node_modules/@openai/codex/bin/codex.js" --version
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>scheduler-desktop</string>
<key>CFBundleIdentifier</key><string>com.jerolan.session-scheduler</string>
<key>CFBundleName</key><string>Session Scheduler</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
pkgbuild --root "$root" --install-location /Applications --identifier com.jerolan.session-scheduler --version 0.1.0 target/SessionScheduler.pkg
