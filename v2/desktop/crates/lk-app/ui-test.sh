#!/usr/bin/env bash
# Runs the tests that need a display, in an invisible session of their own.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here/../.."
built="$(cargo test --no-run -p lk-app --features demo --message-format=json)"
# Test programs have a hash in their name; the program itself does not.
mapfile -t tests < <(grep -oE '"executable":"[^"]*/(linkable_app|program)-[0-9a-f]+"' <<<"$built" | cut -d'"' -f4)
[ "${#tests[@]}" -ge 2 ] || { echo "the test programs were not built" >&2; exit 1; }
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
result="$work/result"
# Stands in for the user's terminal app and writes down its arguments.
mkdir "$work/bin"
cat >"$work/bin/xdg-terminal-exec" <<'END'
#!/bin/bash
printf '%s\n' "$@" end >"$LINKABLE_TEST_TERMINAL"
END
chmod +x "$work/bin/xdg-terminal-exec"
# The compositor does not pass on the exit code, so it is written down.
LINKABLE_UI_TIMEOUT=90 "$here/headless.sh" bash -c '
  work=$1 code=0; shift
  export PATH="$work/bin:$PATH" LINKABLE_TEST_TERMINAL="$work/terminal"
  for test in "$@"; do "$test" --ignored --test-threads=1 || code=1; done
  echo $code > "$work/result"' _ "$work" "${tests[@]}" || true
exit "$(grep . "$result" || echo 1)"
