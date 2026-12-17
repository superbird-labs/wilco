#!/bin/sh
# Draws a real picture from the panel in an invisible headless sway: the
# engine is fetched if needed, the steps arrive with previews, the picture is
# saved as a PNG in the check's own Pictures folder, and Quit leaves no engine of either kind.
# usage: tools/check-draw.sh <wilco binary> <screenshot dir> [description]
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); DO="draw:${3:-a lighthouse on a cliff at dusk, ink and watercolour}"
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
  for i in $(seq 900); do
    grep -q "selftest: step [4-9] " "$0/wilco.log" && [ ! -e "$0/shot1" ] && { sleep 1; grim "$2/dropdown-drawing-live.png"; touch "$0/shot1"; }
    grep -q "selftest: Done" "$0/wilco.log" && [ ! -e "$0/shot2" ] && { sleep 1; grim "$2/dropdown-drawn-live.png"; touch "$0/shot2"; }
    [ -n "$(mine wilco)" ] || break; sleep 1
  done
  grep "selftest: \\(step\\|Waiting\\|Done\\|Failed\\)" "$0/wilco.log" | cut -c1-90 | uniq -c | tr -s " " | tr "\\n" ";"; echo
  grep -q "selftest: step .* preview" "$0/wilco.log" || { echo "FAIL: no step came with a preview"; tail -5 "$0/wilco.log"; exit 1; }
  pic=$(sed -n "s/^selftest: Done //p" "$0/wilco.log" | head -1)
  [ -n "$pic" ] || { echo "FAIL: no picture"; grep "selftest: Failed" "$0/wilco.log"; exit 1; }
  file "$pic" | grep -q "PNG image data, 768 x 768" || { echo "FAIL: $pic is not a 768 x 768 PNG"; exit 1; }
  echo "picture: $pic"
  case "$pic" in "$0"/pictures/*) ;; *) echo "FAIL: the picture went outside the check'"'"'s own folder"; exit 1 ;; esac
  sleep 1
  for e in llama-server sd-server; do n=$(mine $e | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n $e left"; exit 1; }; done
  echo "PASS: drew a picture from the panel, step by step, saved it, Quit left no engine"
' "$T" "$BIN" "$OUT"
