#!/bin/bash
# Disposable hosted runner only. Compare the original system pkg with the user domain.
set -euo pipefail
[[ $GITHUB_ACTIONS == true && $(id -u) != 0 && $(uname -m) == arm64 ]]
name='Session Scheduler.app'
[[ ! -e /Applications/"$name" && ! -e ~/Applications/"$name" ]]
legacy="$RUNNER_TEMP/legacy.pkg"
pkgbuild --root "$RUNNER_TEMP/expanded/app.pkg/Payload" --install-location /Applications \
  --identifier com.jerolan.session-scheduler --version "$(python3 packaging/release_gate.py --version)" "$legacy"
sudo installer -pkg "$legacy" -target /
stat -f '%Su %Sg %Sp %N' /Applications "/Applications/$name"
if [[ -w "/Applications/$name" ]]; then echo 'System bundle writable'; else echo 'System bundle read-only'; fi
sudo rm -rf "/Applications/$name"
installer -pkg target/SessionScheduler.pkg -target CurrentUserHomeDirectory
app="$HOME/Applications/$name"
stat -f '%Su %Sg %Sp %N' "$HOME/Applications" "$app"
[[ -O $app && -w $app && -w $HOME/Applications ]]
touch "$HOME/Applications/.write-test"
rm "$HOME/Applications/.write-test"
codesign --verify --deep --strict "$app"
python3 tests/macos_login.py "$app/Contents"
