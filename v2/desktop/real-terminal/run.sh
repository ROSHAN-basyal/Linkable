#!/usr/bin/env bash
# Random sequences in a real terminal widget, inside an invisible private session (see lk-app/headless.sh).
# Usage: run.sh SEED…      Needs mutter, python3-gobject and VTE for GTK 4. Runs up to five at a time.
set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bin="${LK_BIN:-$here/../target/debug/linkable}"
out="${LK_OUT:-$here/../target/real-terminal}"
mkdir -p "$out"
for seed in "$@"; do
  while [ "$(jobs -rp | wc -l)" -ge 5 ]; do sleep 0.2; done
  LINKABLE_UI_TIMEOUT=60 bash "$here/../crates/lk-app/headless.sh" \
    env LK_BIN="$bin" LK_OUT="$out" LK_IDLE=1 LK_TRACE="${LK_TRACE:-}" python3 -I "$here/sequence.py" "$seed" 2>&1 |
    grep -vE "Warning|Message|^$" &
done
wait
