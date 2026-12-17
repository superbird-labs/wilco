#!/bin/sh
# Asks a real question through the dropdown in an invisible headless sway and
# watches the footer and Running now tell the truth the whole way: the model
# loading with its percent, ready in memory, then unloaded from Running now's
# own Unload button. Screenshots of each, then Quit leaves no engine behind.
# usage: tools/check-states.sh <wilco binary> <screenshot dir> [question] [model id for Ask]
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); Q=${3:-Name three colours of a sunset. One line.}
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WILCO_SELFTEST="states:$Q"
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
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  shot() { [ -e "$0/shot-$1" ] || { grim "$2/states-$1.png"; touch "$0/shot-$1"; }; }
  "$1" toggle > "$0/wilco.log" 2>&1 &
  for i in $(seq 3000); do
    grep -q "selftest: foot Loading" "$0/wilco.log" && shot loading "$2"
    grep -q "selftest: shelf" "$0/wilco.log" && { sleep 1; shot ready "$2"; }
    grep -q "selftest: unloaded" "$0/wilco.log" && { sleep 0.5; shot unloaded "$2"; }
    [ -n "$(mine wilco)" ] || break; sleep 0.1
  done
  # the bar line, as the Omarchy widget reads it
  echo "bar line at the end: $(cat "$XDG_RUNTIME_DIR/wilco.line" 2>/dev/null)"
  grep "selftest: \(foot\|line\|shelf\|unload\|still\)" "$0/wilco.log" | uniq | sed "s/^/  /"
  fail() { echo "FAIL: $1"; tail -5 "$0/wilco.log"; exit 1; }
  grep -q "selftest: foot Loading .* · [0-9]*%" "$0/wilco.log" || fail "the footer never said Loading with its percent"
  grep -q "selftest: line Loading .* · [0-9]*%" "$0/wilco.log" || fail "the bar never said Loading"
  grep -q "selftest: shelf Ready" "$0/wilco.log" || fail "Running now never said Ready"
  grep -q "selftest: line Ready, .* in memory" "$0/wilco.log" || fail "the bar never said the model was in memory"
  grep -q "selftest: unloaded" "$0/wilco.log" || fail "the model did not leave Running now"
  grep -q "selftest: line Ready, nothing in memory" "$0/wilco.log" || fail "the bar never said nothing is in memory"
  for i in $(seq 30); do [ -n "$(mine wilco)" ] || break; sleep 0.5; done
  [ -z "$(mine wilco)" ] || fail "wilco did not quit"
  sleep 1; n=$(mine llama-server | wc -l); [ "$n" = 0 ] || fail "$n engines left after Quit"
' "$T" "$BIN" "$OUT"
echo "PASS: Loading, Ready in memory and unloaded, in the footer, Running now and the bar; Quit left no engine"
