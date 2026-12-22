#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo 'Build on a macOS host with Xcode tools.' >&2; exit 1; }
version=$(python3 packaging/release_gate.py --version)
case ${1:-release} in
    release)
        profile=release
        cargo build --locked --release
        cargo build --locked --release --manifest-path desktop/Cargo.toml ;;
    fixture)
        profile=debug
        cargo build --locked
        cargo build --locked --manifest-path desktop/Cargo.toml --features update-fixture ;;
    *) exit 2 ;;
esac
work=$(mktemp -d)
# npm treats a symlinked --prefix (/var → /private/var) as a linked dependency.
work=$(cd "$work" && pwd -P)
trap 'rm -rf "$work"' EXIT
root="$work/root"
app="$root/Session Scheduler.app"
bin="$app/Contents/MacOS"
resources="$app/Contents/Resources"
mkdir -p "$bin"
for component in transport adapter claude; do
    mkdir -p "$resources/$component"
    ln -s "../Resources/$component" "$bin/$component"
done
cp -R packaging/macos/Library "$app/Contents/"
cp target/"$profile"/session-scheduler desktop/target/"$profile"/scheduler-desktop "$bin/"
cp packaging/codex-acp "$resources/"
ln -s ../Resources/codex-acp "$bin/codex-acp"
cp "$(command -v node)" "$bin/node"
cp transport/main.js transport/service.js transport/profile.js transport/ingress.js transport/byo.js transport/issuer.js transport/package*.json "$bin/transport/"
cp packaging/adapter/package*.json "$bin/adapter/"
cp packaging/claude/ask.mjs packaging/claude/package*.json "$bin/claude/"
npm ci --prefix "$resources/claude" --ignore-scripts --omit=optional --omit=dev
npm ci --prefix "$resources/transport" --ignore-scripts --omit=dev
npm ci --prefix "$resources/adapter" --ignore-scripts --include=optional
"$bin/node" "$bin/adapter/node_modules/@openai/codex/bin/codex.js" --version
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>scheduler-desktop</string>
<key>CFBundleIdentifier</key><string>com.jerolan.session-scheduler</string>
<key>CFBundleName</key><string>Session Scheduler</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# Rune always checks the bundle seal, including with MacTeamPolicy::Disabled.
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"
if [ "$profile" = debug ]; then
    ditto -c -k --zlibCompressionLevel 0 --keepParent --norsrc "$app" target/macos-arm64.zip
else
    ditto -c -k --keepParent --norsrc "$app" target/macos-arm64.zip
fi
[ "${2:-}" != archive ] || exit 0
# /Applications is relative to the only enabled domain: CurrentUserHomeDirectory.
pkgbuild --analyze --root "$root" "$work/components.plist"
plutil -replace 0.BundleIsRelocatable -bool NO "$work/components.plist"
pkgbuild --root "$root" --component-plist "$work/components.plist" --install-location /Applications \
    --identifier com.jerolan.session-scheduler.user --version "$version" "$work/app.pkg"
productbuild --distribution packaging/macos/distribution.xml --package-path "$work" target/SessionScheduler.pkg
