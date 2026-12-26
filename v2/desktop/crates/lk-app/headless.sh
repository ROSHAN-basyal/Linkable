#!/usr/bin/env bash
# Runs a command inside a private, invisible desktop session: its own message bus, home, runtime folder and
# compositor. Nothing appears on the user's screen and nothing reaches the user's session.
# Usage: headless.sh COMMAND [ARGUMENT…]
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for tool in mutter dbus-run-session; do
  command -v "$tool" >/dev/null || { echo "headless.sh needs $tool" >&2; exit 3; }
done

private="$(mktemp -d "${TMPDIR:-/tmp}/linkable-ui.XXXXXX")"
trap 'rm -rf -- "$private"' EXIT
mkdir -m 700 "$private/run"
icons="$private/data/icons/hicolor"
mkdir -p "$private/home" "$private/config/gtk-4.0" "$icons/scalable/apps" "$icons/symbolic/apps"
# What GNOME sets; without its settings service GTK would use other fonts and window buttons.
printf '[Settings]\ngtk-font-name=Adwaita Sans 11\ngtk-decoration-layout=appmenu:close\n' \
  > "$private/config/gtk-4.0/settings.ini"
cp "$here/../../../docs/design/icon.svg" "$icons/scalable/apps/dev.linkable.Linkable.svg"
cp "$here/../../../docs/design/icon-symbolic.svg" "$icons/symbolic/apps/dev.linkable.Linkable-symbolic.svg"

# A clean environment: no display, bus or runtime folder of the real session can leak in.
env -i PATH=/usr/bin:/bin LANG="${LANG:-C.UTF-8}" HOME="$private/home" XDG_RUNTIME_DIR="$private/run" \
  XDG_DATA_HOME="$private/data" XDG_CONFIG_HOME="$private/config" XDG_CACHE_HOME="$private/cache" \
  XDG_STATE_HOME="$private/state" GSETTINGS_BACKEND=memory GIO_USE_VFS=local ADW_DISABLE_PORTAL=1 GDK_BACKEND=wayland \
  GTK_A11Y=none GDK_DEBUG=no-portals LINKABLE_UI_TEST=1 ${LINKABLE_DEMO_ICON:+LINKABLE_DEMO_ICON="$LINKABLE_DEMO_ICON"} \
  timeout --kill-after=5 "${LINKABLE_UI_TIMEOUT:-300}" \
  dbus-run-session -- mutter --headless --wayland --no-x11 --virtual-monitor 1280x1200 -- "$@" \
  2> >(grep -v -E "^$|libmutter|mutter-|Gdk-WARNING.*portal|dbus-daemon" >&2)
