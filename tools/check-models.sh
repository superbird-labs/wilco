#!/bin/sh
# Drives the panel's Models view for real in an invisible headless sway:
#   load:<id>    load a model and see its live states (loading, then on the card)
#   get:<repo>   download a model from Hugging Face into the models folder for
#                real, see the engine restart with it, and see it listed
# usage: tools/check-models.sh <wilco binary> <screenshot dir> [load:<id> | get:<repo> <id it should get>]
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); DO=${3:-load:lfm3-1.7b}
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
  # the app quits itself when the step is over; a download may take a while
  for i in $(seq 1800); do
    grep -q "selftest: \(state Loaded\|fetch\)" "$0/wilco.log" && [ ! -e "$0/shot" ] && { grim "$2/dropdown-models-live.png"; touch "$0/shot"; }
    [ -n "$(mine wilco)" ] || break; sleep 1
  done
  grep "selftest: \(state\|fetch\|models\)" "$0/wilco.log" | uniq -c | tr -s " " | tr "\n" ";"; echo
  case "$3" in
  load:*)
    grep -q "selftest: state Loading" "$0/wilco.log" || { echo "FAIL: never saw it loading"; tail -5 "$0/wilco.log"; exit 1; }
    grep -q "selftest: state Loaded" "$0/wilco.log" || { echo "FAIL: never saw it on the card"; tail -5 "$0/wilco.log"; exit 1; } ;;
  get:*)
    grep -q "selftest: fetch Done" "$0/wilco.log" || { echo "FAIL: not downloaded"; tail -5 "$0/wilco.log"; exit 1; }
    grep -q "selftest: models .*$4" "$0/wilco.log" || { echo "FAIL: $4 not listed after the restart"; tail -5 "$0/wilco.log"; exit 1; } ;;
  esac
  [ -z "$(mine wilco)" ] || { echo "FAIL: wilco did not quit"; exit 1; }
  sleep 1; n=$(mine llama-server | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n engines left"; exit 1; }
  echo "PASS: $3 from the panel, Quit left no engine"
' "$T" "$BIN" "$OUT" "$DO" "${4:-}"
