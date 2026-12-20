#!/bin/sh
# Shows the panel as a window, as on GNOME or X11, for real: an invisible headless sway with
# Xwayland, and Wilco started the way an X11 session starts it (no WAYLAND_DISPLAY, DISPLAY set,
# GTK on X11, so there is no layer shell). Checks the panel is an undecorated, always-on-top
# window at the top right of the screen, that a second toggle hides it, screenshots it and quits.
# Its own runtime dir, settings, data and empty models folder; nothing reaches the real desktop.
# usage: tools/check-window-panel.sh <wilco binary> <screenshot dir>
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2")
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
[ -z "${KEEP:-}" ] || trap - EXIT
printf 'xwayland enable\nfor_window [class="(?i)wilco"] floating enable\noutput HEADLESS-1 resolution 1280x800 bg #e9ebee solid_color\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
unset WAYLAND_DISPLAY DISPLAY GDK_BACKEND GDK_SCALE GDK_DPI_SCALE
export WILCO_SELFTEST=window
mkdir -p "$T/config/wilco" "$T/data" "$T/models"
printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": null}' \
  $((20000 + $$ % 20000)) "$T/models" > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data"
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$0/sway.conf" > "$0/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1
  for i in $(seq 50); do ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock > /dev/null 2>&1 && break; sleep 0.1; done
  export SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -1)
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  # the X display sway gives its children
  swaymsg exec "sh -c \"echo \\\$DISPLAY > $0/display\"" > /dev/null
  for i in $(seq 50); do [ -s "$0/display" ] && break; sleep 0.1; done
  X=$(cat "$0/display") || true
  [ -n "$X" ] || { echo "FAIL: sway gave no X display"; exit 1; }
  unset WAYLAND_DISPLAY
  # `panel` prints the panel window as "id x y w h" (the X id, then its rect), or nothing
  panel() { WAYLAND_DISPLAY=wayland-1 swaymsg -t get_tree | python3 -c "
import json, sys
def walk(n):
    yield n
    for c in n.get(\"nodes\", []) + n.get(\"floating_nodes\", []):
        yield from walk(c)
for n in walk(json.load(sys.stdin)):
    if (n.get(\"window_properties\") or {}).get(\"class\", \"\").lower() == \"wilco\" and n.get(\"window\"):
        r = n[\"rect\"]
        print(n[\"window\"], r[\"x\"], r[\"y\"], r[\"width\"], r[\"height\"])
        print(n.get(\"type\"), n.get(\"name\"), n.get(\"visible\"), n.get(\"fullscreen_mode\"), file=sys.stderr)
        break
"; }
  DISPLAY=$X GDK_BACKEND=x11 "$1" toggle > "$0/wilco.log" 2>&1 &
  for i in $(seq 80); do [ -n "$(panel)" ] && break; sleep 0.5; done
  # the window manager may place it first and Wilco move it a moment later
  sleep 2
  set -- "$@" $(panel)
  [ -n "$3" ] || { echo "FAIL: no wilco window under Xwayland"; tail -5 "$0/wilco.log"; exit 1; }
  ID=$3; X0=$4; Y0=$5; W=$6
  [ "$W" -ge 400 ] && [ "$W" -le 500 ] || { echo "FAIL: the window is $W wide, not the size of the panel"; exit 1; }
  # sway centres every floating window and ignores where a client asks to be, so the corner is
  # checked from what Wilco asked for (its own selftest line); the rect above checks the size
  ask=$(sed -n "s/^selftest: panel asked for \\([-0-9]*\\) \\([-0-9]*\\) size \\([0-9]*\\) .*/\\1 \\2 \\3/p" "$0/wilco.log" | tail -1)
  [ -n "$ask" ] || { echo "FAIL: Wilco never placed its window"; exit 1; }
  set -- "$@" $ask
  AX=$8; AY=$9; AW=${10}
  [ $((1280 - AX - AW)) -le 16 ] && [ $((1280 - AX - AW)) -ge 0 ] || { echo "FAIL: it asked for x $AX, so its right edge is not near 1280"; exit 1; }
  [ "$AY" -le 16 ] && [ "$AY" -ge 0 ] || { echo "FAIL: it asked for y $AY, not the top"; exit 1; }
  state=$(xprop -display $X -id $ID _NET_WM_STATE)
  echo "$state" | grep -q _NET_WM_STATE_ABOVE || { echo "FAIL: not always on top: $state"; exit 1; }
  motif=$(xprop -display $X -id $ID _MOTIF_WM_HINTS 2>/dev/null || true)
  # flags, functions, decorations: decorations must be 0
  [ "$(echo "$motif" | sed -n "s/.*= *\\([^,]*\\), *[^,]*, *\\([^,]*\\).*/\\2/p")" = 0x0 ] || { echo "FAIL: the window has decorations: $motif"; exit 1; }
  sleep 1; WAYLAND_DISPLAY=wayland-1 grim "$2/window-panel.png"
  DISPLAY=$X GDK_BACKEND=x11 "$1" toggle > /dev/null 2>&1
  for i in $(seq 20); do [ -z "$(panel)" ] && break; sleep 0.25; done
  [ -z "$(panel)" ] || { echo "FAIL: a second toggle did not hide the window"; exit 1; }
  DISPLAY=$X GDK_BACKEND=x11 "$1" quit; sleep 3
  [ -z "$(mine wilco)" ] || { echo "FAIL: wilco did not quit"; exit 1; }
  echo "PASS: the panel is an undecorated always-on-top window at the top right (asked for x $AX, y $AY; ${W} wide), a second toggle hides it, and wilco quit"
' "$T" "$BIN" "$OUT"
