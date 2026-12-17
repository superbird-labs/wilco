#!/bin/sh
# Records the microphone from the panel in an invisible headless sway, from a
# virtual microphone playing known speech (never the room), and writes it down;
# all on a PipeWire of its own with no hardware, ended after, and Quit leaves no engine.
# usage: tools/check-mic.sh <wilco binary> <screenshot dir> <speech recording> <a word said in it>
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); DO="record:20"; SPEECH=$(realpath "$3"); WORD="$4"
# a virtual microphone on a PipeWire of the check's own (private-sound.sh): speech
# played into a virtual speaker, whose sound becomes a source of its own. A target
# that does not exist would make pw-record fall back to another source, so it is checked.
export WILCO_MIC=wilco_check_mic
PLAY= T=
# cleanup first, so every way out (a failed step, Ctrl-C) ends the player and the private sound server
cleanup() {
  [ -n "$PLAY" ] && { pkill -P "$PLAY" 2>/dev/null; kill "$PLAY" 2>/dev/null; } || true
  command -v sound_stop > /dev/null && sound_stop
  [ -n "$T" ] && { for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"; } || true
}
trap cleanup EXIT
trap 'exit 1' INT TERM
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
# the real sound server is never touched
. "$(dirname "$0")/private-sound.sh"
pactl load-module module-null-sink sink_name=wilco_check sink_properties=device.description=wilco-check > /dev/null
pactl load-module module-remap-source master=wilco_check.monitor source_name=wilco_check_mic source_properties=device.description=wilco-check-mic > /dev/null
pactl list short sources | grep -q "wilco_check_mic" || { echo "FAIL: no virtual microphone"; exit 1; }
( while :; do XDG_RUNTIME_DIR=$SND pw-play --target wilco_check -P "{ node.dont-fallback = true }" "$SPEECH" 2>/dev/null || exit; done ) & PLAY=$!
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
    grep -q "selftest: \\(Done\\|Failed\\)" "$0/wilco.log" && [ ! -e "$0/shot" ] && { sleep 1; grim "$2/dropdown-recorded-live.png"; touch "$0/shot"; }
    [ -n "$(mine wilco)" ] || break; sleep 1
  done
  grep "selftest: piece" "$0/wilco.log" | tr "\\n" ";"; echo
  words=$(sed -n "s/^selftest: Done //p" "$0/wilco.log" | head -1)
  [ -n "$words" ] || { echo "FAIL: nothing written down"; grep "selftest: Failed" "$0/wilco.log"; tail -5 "$0/wilco.log"; exit 1; }
  echo "words: $words" | cut -c1-400
  echo "$words" | grep -qiE "$3" || { echo "FAIL: \"$3\" was said but not written down"; exit 1; }
  grep -q "selftest: recording" "$0/wilco.log" || { echo "FAIL: the microphone never opened"; exit 1; }
  sleep 1
  n=$(mine llama-server | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n llama-server left"; exit 1; }
  echo "PASS: recorded the microphone from the panel, wrote it down, Quit left no engine"
' "$T" "$BIN" "$OUT" "$WORD"
