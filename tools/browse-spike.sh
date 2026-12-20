#!/bin/sh
# The Browse prove-it runner (spec, Order of building, step 0).
#   check        items A, C and B-on-fixtures, in a private headless sway of its own, with the
#                browser inside bwrap --unshare-net (loopback only): never the real desktop or network
#   google       the owner's manual step: a throwaway browser window on his desktop, real network
#   site <url>   the same for one of his own sites
# usage: tools/browse-spike.sh check | google | site https://<site>
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
case "${1:-}" in
check)
  T=$(mktemp -d); chmod 700 "$T"
  # anything still running with this desk's runtime folder, or naming a file in it, is a leftover
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'sweep; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  trap 'exit 1' INT TERM
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CONFIG_HOME="$T/config" XDG_CACHE_HOME="$T/cache"
  . "$ROOT/tools/private-data.sh"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK CHROMIUM_USER_FLAGS
  dbus-run-session -- sh "$0" inside "$T" "$ROOT" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $? ;;
inside)
  T=$2; ROOT=$3
  [ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in" >&3; exit 1; }
  [ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in" >&3; exit 1; }
  trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT
  sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
  for _ in $(seq 100); do [ -S "$T/wayland-1" ] && break; sleep 0.1; done
  [ -S "$T/wayland-1" ] || { echo "FAIL: the desk never came up" >&3; exit 1; }
  export WAYLAND_DISPLAY=wayland-1
  bwrap --dev-bind / / --unshare-net --die-with-parent -- python3 -I "$ROOT/tools/browse-spike.py" check >&3 3>&- 2>> "$T/stderr.log"
  ;;
google|site)
  [ -n "${WAYLAND_DISPLAY:-}" ] || { echo "Run this from your desktop: it opens a window there." >&2; exit 1; }
  [ "$1" = google ] || case "${2:-}" in https://?*) ;; *) echo "usage: tools/browse-spike.sh site https://<site>" >&2; exit 1 ;; esac
  OUTER="${XDG_RUNTIME_DIR:?}/$WAYLAND_DISPLAY"
  # everything in tmpfs: the nested desk's runtime folder holds the throwaway profiles too
  T=$(mktemp -d -p "$XDG_RUNTIME_DIR" wilco-spike.XXXXXX); chmod 700 "$T"
  trap 'kill $(jobs -p) 2>/dev/null; sleep 0.5; rm -rf "$T"' EXIT
  trap 'exit 1' INT TERM
  # the window opens straight on the desktop (a nested sway crashed on Hyprland); the browser
  # still gets its own runtime, config and cache folders and its own D-Bus, so nothing of yours is used
  inner=$OUTER
  mode=$1; shift
  env -u HYPRLAND_INSTANCE_SIGNATURE -u SWAYSOCK -u DISPLAY -u CHROMIUM_USER_FLAGS \
    XDG_RUNTIME_DIR="$T" WAYLAND_DISPLAY="$inner" XDG_CONFIG_HOME="$T/config" XDG_CACHE_HOME="$T/cache" \
    dbus-run-session -- python3 -I "$ROOT/tools/browse-spike.py" "$mode" "$@" 2>> "$T/stderr.log"
  ;;
*) echo "usage: tools/browse-spike.sh check | google | site https://<site>" >&2; exit 1 ;;
esac
