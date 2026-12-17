#!/bin/sh
# Asks a real question through the dropdown in an invisible headless sway, then
# quits from the tray's Quit path and checks no engine is left behind.
# usage: tools/check-end-to-end.sh <wilco binary> <screenshot dir> [question] [model id for Ask]
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); Q=${3:-Why is the sky orange at sunset? Two sentences.}
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WILCO_SELFTEST="ask:$Q"
unset WAYLAND_DISPLAY DISPLAY
# its own settings, so it never fights a running Wilco for the port
mkdir -p "$T/config/wilco"
TALK=${4:+, \"aliases\": {\"talk\": \"$4\"\}}
printf '{"gateway_port": %d, "key": "wilco-check"%s}' $((20000 + $$ % 20000)) "$TALK" > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config"
. "$(dirname "$0")/private-data.sh"
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$0/sway.conf" > "$0/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
  # only the processes of this check: they all carry its private XDG_RUNTIME_DIR
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  "$1" toggle > "$0/wilco.log" 2>&1 &
  for i in $(seq 300); do grep -q "selftest: done" "$0/wilco.log" && break; sleep 1; done
  grep -q "selftest: done" "$0/wilco.log" || { echo "FAIL: no answer in 300 s"; tail -5 "$0/wilco.log"; exit 1; }
  sleep 2; grim "$2/dropdown-live.png"
  for i in $(seq 30); do [ -n "$(mine wilco)" ] || break; sleep 0.5; done
  [ -z "$(mine wilco)" ] || { echo "FAIL: wilco did not quit"; exit 1; }
  sleep 1; n=$(mine llama-server | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n engines left after Quit"; exit 1; }
  grep "selftest: tray" "$0/wilco.log" | uniq -c | tr -s " " | tr "\n" ";"; echo
  grep -q "selftest: tray flight" "$0/wilco.log" || { echo "FAIL: the tray never flew"; exit 1; }
  [ "$(grep "selftest: tray" "$0/wilco.log" | tail -1)" = "selftest: tray still" ] || { echo "FAIL: the tray did not stand still"; exit 1; }
' "$T" "$BIN" "$OUT"
echo "PASS: answered, tray flew and rested, Quit left no engine"
