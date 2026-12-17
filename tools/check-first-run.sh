#!/bin/sh
# Shows the first-run sheet for real: the app in an invisible headless sway,
# with its own settings, data and an empty models folder, so it finds no model
# to talk to. Checks the sheet comes up with the starter pack, screenshots it,
# and quits. Nothing is downloaded; the real ~/models is only read (for
# "models found elsewhere").
# usage: tools/check-first-run.sh <wilco binary> <screenshot dir>
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2")
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
printf 'output HEADLESS-1 resolution 1280x800 bg #e9ebee solid_color\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WILCO_SELFTEST=first
unset WAYLAND_DISPLAY DISPLAY
mkdir -p "$T/config/wilco" "$T/data" "$T/models"
printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": null}' \
  $((20000 + $$ % 20000)) "$T/models" > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data"
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$0/sway.conf" > "$0/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  "$1" toggle > "$0/wilco.log" 2>&1 &
  for i in $(seq 60); do grep -q "selftest: first" "$0/wilco.log" && break; sleep 0.5; done
  grep "selftest: first" "$0/wilco.log" || { echo "FAIL: the first-run sheet never came up"; tail -5 "$0/wilco.log"; exit 1; }
  sleep 1; grim "$2/first-run.png"
  "$1" quit; sleep 3
  [ -z "$(mine wilco)" ] || { echo "FAIL: wilco did not quit"; exit 1; }
  [ -z "$(ls -A "$0/models")" ] || { echo "FAIL: something was written to the models folder"; exit 1; }
  echo "PASS: first-run sheet shown with an empty models folder, nothing downloaded, quit cleanly"
' "$T" "$BIN" "$OUT"
