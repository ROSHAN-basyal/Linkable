#!/usr/bin/env bash
# Takes a picture of every state of the window, light and dark, without showing anything on the screen.
# Usage: render.sh [FOLDER] [STATE…]      (default folder: target/ui-pictures)
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace="$(cd "$here/../.." && pwd)"
out="$(mkdir -p "${1:-$workspace/target/ui-pictures}" && cd "${1:-$workspace/target/ui-pictures}" && pwd)"
shift || true

(cd "$workspace" && cargo build --quiet -p lk-app --features demo)
app="${CARGO_TARGET_DIR:-$workspace/target}/debug/linkable-app"
[ $# -gt 0 ] || mapfile -t states < <("$app" --demo list)
[ $# -eq 0 ] || states=("$@")

"$here/headless.sh" bash -c '
  app=$1 out=$2; shift 2
  for state in "$@"; do
    "$app" --demo "$state" "$out/$state-light.png" &
    "$app" --demo "$state" --dark "$out/$state-dark.png" &
    wait
  done' _ "$app" "$out" "${states[@]}"
echo "$out"
