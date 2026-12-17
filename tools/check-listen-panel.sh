#!/bin/sh
# Writes down a real recording from the panel in an invisible headless sway, its
# path given in the box as a person would paste it (no button picks Listen):
# the speech model answers piece by piece, the words come back, and Quit
# leaves no engine.
# usage: tools/check-listen-panel.sh <wilco binary> <screenshot dir> <recording> <a word said in it>
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); DO="listen:$(realpath "$3")"; WORD="$4"
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WILCO_SELFTEST="$DO"
unset WAYLAND_DISPLAY DISPLAY
# its own settings, so it never fights a running Wilco for the port
mkdir -p "$T/config/wilco"
printf '{"gateway_port": %d, "key": "wilco-check"}' $((20000 + $$ % 20000)) > "$T/config/wilco/config.json"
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
  for i in $(seq 600); do
    grep -q "selftest: \\(Done\\|Failed\\)" "$0/wilco.log" && [ ! -e "$0/shot" ] && { sleep 1; grim "$2/dropdown-listened-live.png"; touch "$0/shot"; }
    [ -n "$(mine wilco)" ] || break; sleep 1
  done
  grep "selftest: piece" "$0/wilco.log" | tr "\\n" ";"; echo
  words=$(sed -n "s/^selftest: Done //p" "$0/wilco.log" | head -1)
  [ -n "$words" ] || { echo "FAIL: nothing written down"; grep "selftest: Failed" "$0/wilco.log"; tail -5 "$0/wilco.log"; exit 1; }
  echo "words: $words" | cut -c1-400
  echo "$words" | grep -qi "$3" || { echo "FAIL: \"$3\" was said but not written down"; exit 1; }
  grep -q "selftest: piece 2 of" "$0/wilco.log" || { echo "FAIL: a long recording should come in pieces"; exit 1; }
  # the engine takes about 9 s to stop on this laptop
  for i in $(seq 30); do [ -z "$(mine llama-server)" ] && break; sleep 0.5; done
  mine llama-server | while read p; do echo "left: $p $(tr "\\0" " " < /proc/$p/cmdline | cut -c1-120)"; done
  echo "engine gone after $i tries"
  n=$(mine llama-server | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n llama-server left"; exit 1; }
  echo "PASS: wrote down a recording from the panel, piece by piece, Quit left no engine"
' "$T" "$BIN" "$OUT" "$WORD"
