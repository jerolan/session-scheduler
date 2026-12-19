#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")/../../../.."
proof=$(mktemp -d "$HOME/verify-session-scheduler.XXXXXXXX")
echo "Evidencia: $proof" >&2
work=$(mktemp -d "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/scheduler.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
revision=$(git rev-parse HEAD)
if [[ -n $(git status --porcelain -- Cargo.toml Cargo.lock src tests) ]]; then
    echo 'Hay cambios locales en el core o las pruebas. Este recorrido solo verifica HEAD.' >&2
    exit 1
fi
git archive "$revision" | tar -x -C "$work"
cd "$work"
export TMPDIR="$work"
printf '%s\n' "$revision" > "$proof/revision"
echo 'Compilando el core sin red…' >&2
cargo build --locked --offline -j2 --config profile.dev.debug=0 --config profile.dev.incremental=false >&2
sha256sum target/debug/session-scheduler > "$proof/binary.sha256"
run() {
    local log="$proof/$1.log"
    shift
    echo "Ejecutando $*" >&2
    env -i PATH="$PATH" TMPDIR="$work" HOME="$work" "$@" > "$log" 2>&1 || {
        echo "Falló la comprobación. Revisa $log" >&2
        return 1
    }
}
run doctor python3 -B tests/http_events.py -v HttpEvents.test_authenticated_discovery
for suite in dot_access forms native_codex revocation acceptance http_events; do
    run "$suite" python3 -B "tests/$suite.py" -v
done
run windows_dot31 node tests/windows_dot31.mjs target/debug/session-scheduler
rm -rf -- "$work"
trap - EXIT
test ! -e "$work"
test -s "$proof/windows_dot31.log"
printf '{"revision":"%s","evidence":"%s","status":"passed"}\n' "$revision" "$proof"
