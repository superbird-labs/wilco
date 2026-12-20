#!/bin/sh
# The real-browser tests of Browse (the ignored ones in crates/wilco-core/tests/browse.rs), on an
# invisible headless sway of their own (never the real desktop), with a private session bus and
# data folders, inside bwrap --unshare-net: loopback only, so nothing can leave the computer.
# usage: tools/check-browse.sh [filter]
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
if [ "${1:-}" != inside ]; then
  # build before the desk is up, so the tests below only run
  BIN=$(cargo test --manifest-path "$ROOT/Cargo.toml" -p wilco-core --features real-browser-tests --test browse --no-run 2>&1 \
    | sed -n 's/.*Executable tests\/browse.rs (\(.*\))$/\1/p' | tail -1)
  [ -n "$BIN" ] || { echo "FAIL: the browse tests did not build"; exit 1; }
  case "$BIN" in /*) ;; *) BIN="$ROOT/$BIN" ;; esac
  T=$(mktemp -d); chmod 700 "$T"
  # anything still running with this desk's runtime folder, or naming a file in it, is a leftover
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill -9 "$p" 2>/dev/null; done; true; }
  trap 'sweep; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  trap 'exit 1' INT TERM
  printf 'output HEADLESS-1 resolution 1280x800 scale 1\ndefault_border none\n' > "$T/sway.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CONFIG_HOME="$T/config" XDG_CACHE_HOME="$T/cache"
  . "$ROOT/tools/private-data.sh"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK CHROMIUM_USER_FLAGS
  # after private-data.sh, which finds the real engines through HOME
  export HOME="$T/home"; mkdir -m 700 "$HOME"
  # verdicts on fd 3; the bus and what it starts (portals) talk into the logs
  dbus-run-session -- sh "$0" inside "$T" "$BIN" "${1:-}" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; BIN=$3; FILTER=${4:-}
exec 1>&3 3>&-
[ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in"; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in"; exit 1; }
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT
sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
for _ in $(seq 100); do [ -S "$T/wayland-1" ] && break; sleep 0.1; done
[ -S "$T/wayland-1" ] || { echo "FAIL: the desk never came up"; tail -5 "$T/sway.log"; exit 1; }
export WAYLAND_DISPLAY=wayland-1
SWAYSOCK=$(ls "$T"/sway-ipc.*.sock); export SWAYSOCK
set +e
bwrap --dev-bind / / --unshare-net --die-with-parent -- "$BIN" --ignored --test-threads=1 $FILTER > "$T/tests.log" 2>&1
status=$?
set -e
sed -n 's/^test \(.*\) \.\.\. ok$/PASS: \1/p; s/^test \(.*\) \.\.\. FAILED$/FAIL: \1/p' "$T/tests.log"
if [ $status -ne 0 ]; then
  sed -n '/^---- .* stdout ----$/,/^failures:$/p' "$T/tests.log"
  grep -q '^test result' "$T/tests.log" || { echo "FAIL: the tests did not run"; tail -20 "$T/tests.log"; }
fi
exit $status
