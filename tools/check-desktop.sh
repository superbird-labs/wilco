#!/bin/sh
# Runs wilco in an invisible headless sway with its own message bus, so nothing
# appears on the real desktop, and checks the panel: it maps as a layer surface,
# toggles, and a second launch never starts a second engine.
# usage: tools/check-desktop.sh <wilco binary> <screenshot dir>
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); mkdir -p "$OUT"
T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
cat > "$T/sway.conf" <<CONF
output HEADLESS-1 resolution 1280x800 bg #e9ebee solid_color
default_border none
CONF
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
unset WAYLAND_DISPLAY DISPLAY
# its own settings, so it never fights a running Wilco for the port
mkdir -p "$T/config/wilco"
printf '{"gateway_port": %d, "key": "wilco-check"}' $((20000 + $$ % 20000)) > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config"
# its own data folders before the binary runs at all
. "$(dirname "$0")/private-data.sh"
# the desktop it may change is this private one, never the session's Hyprland
unset HYPRLAND_INSTANCE_SIGNATURE
# the wing's menu: Start with the computer edits only its own line, with a backup, and undoes cleanly
mkdir -p "$T/config/hypr"; printf -- '-- Extra autostart processes.\n' > "$T/config/hypr/autostart.lua"
"$BIN" autostart on > /dev/null; "$BIN" autostart on > /dev/null
[ "$(grep -c 'launch_on_start(.*wilco' "$T/config/hypr/autostart.lua")" = 1 ] || { echo "FAIL: autostart on did not add one line"; exit 1; }
ls "$T/config/hypr"/autostart.lua.bak.* > /dev/null || { echo "FAIL: no backup before the change"; exit 1; }
"$BIN" autostart off > /dev/null
[ "$(cat "$T/config/hypr/autostart.lua")" = "-- Extra autostart processes." ] || { echo "FAIL: autostart off left a change"; exit 1; }
[ "$("$BIN" unload-all)" = "Wilco is not running." ] || { echo "FAIL: unload-all started Wilco"; exit 1; }
[ "$("$BIN" desk stop)" = "Wilco is not running." ] || { echo "FAIL: desk stop started Wilco"; exit 1; }
[ "$("$BIN" call hangup)" = "Wilco is not running." ] || { echo "FAIL: call hangup started Wilco"; exit 1; }
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$0/sway.conf" > "$0/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
  # only the processes of this check: they all carry its private XDG_RUNTIME_DIR
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  fail() { echo "FAIL: $1"; grep -v "^\[" "$0/wilco.log" | tail -5; exit 1; }
  # first start from a launcher: `wilco toggle` with nothing running opens the panel
  WAYLAND_DEBUG=1 "$1" toggle > "$0/wilco.log" 2>&1 &
  sleep 4
  grep -q "get_layer_surface.*\"wilco\"" "$0/wilco.log" || fail "the first start did not open the panel"
  grim "$2/panel-first.png"
  "$1" toggle; sleep 1; "$1" toggle; sleep 2
  grim "$2/panel-open.png"
  "$1" toggle; sleep 1
  grim "$2/panel-closed.png"
  [ "$(magick compare -metric AE "$2/panel-open.png" "$2/panel-closed.png" null: 2>&1 | cut -d" " -f1)" != "0" ] || fail "toggling changed nothing"
  "$1"; sleep 3
  n=$(mine llama-server | wc -l)
  [ "$n" -le 2 ] || fail "$n engines running" # the router, and at most one model it started
  [ "$(mine wilco | wc -l)" = 1 ] || fail "more than one Wilco running"
  # no private desk: the wing menu'"'"'s desk stop says so, and the bar is not told of one
  [ "$("$1" desk stop)" = "There is no private desk." ] || fail "desk stop with no desk"
  [ ! -e "$XDG_RUNTIME_DIR/wilco.desk" ] || fail "the bar was told of a desk with none"
  # no call: the wing menu'"'"'s call commands say so and change nothing
  [ "$("$1" call mute)" = "There is no call." ] || fail "call mute with no call"
  [ "$(cat "$XDG_RUNTIME_DIR/wilco.state")" != call ] || fail "the bar says call with no call"
  "$1" quit; sleep 3
  [ -z "$(mine wilco)" ] || fail "wilco quit left Wilco running"
  [ "$(cat "$XDG_RUNTIME_DIR/wilco.state")" = off ] || fail "the bar was not told Wilco is off"
  echo "PASS: autostart on/off with a backup, unload-all, desk stop and call start nothing, layer surface mapped, first start opens, toggles, one instance, $n engine, wilco quit"
' "$T" "$BIN" "$OUT"
