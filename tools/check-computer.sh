#!/bin/sh
# Use this computer end to end, with no model and never on the real desktop:
# Wilco runs in an invisible headless sway of its own, with its own data,
# settings and sound, and a scripted stand-in engine (tools/fake-engine.py) in
# place of llama-server. The panel starts the private desk (a sway nested in
# that one), the test app is opened on it from the tray's Open an app (its
# desktop entry in the check's own data folder), and the job "press the Send button"
# goes through the panel, every card approved with Enter: Send is clicked,
# "hello" is typed, typing into the password field is refused, and Stop ends
# the job within a second. Then Wilco is killed outright (SIGKILL): the desk's
# sway, its guard, its bus and its apps must all go with it. Then Wilco starts
# again and quits as the person would (wilco quit, as the menu's Quit): the desk goes too.
# Last, the wing menu's wilco desk stop ends the desk and Wilco runs on.
# usage: tools/check-computer.sh <wilco binary>
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1:-}" != inside ]; then
  BIN=$(realpath "$1")
  T=$(mktemp -d); chmod 700 "$T"
  # anything still running with this check's runtime folder (or the desk's, inside it), or
  # naming a file in it, is a leftover: sway hides its environment (it has a file capability)
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'command -v sound_stop > /dev/null && sound_stop; sweep; for m in doc gvfs wilco/desk/doc wilco/desk/gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  trap 'exit 1' INT TERM
  # any sound goes to a PipeWire of the check's own with no hardware
  . "$ROOT/tools/private-sound.sh"
  # one model that sees, as the work model: two empty files, read by nobody but the stand-in
  mkdir -p "$T/config/wilco" "$T/files" "$T/models"
  : > "$T/files/qwen.gguf"; : > "$T/files/mmproj.gguf"
  printf '[qwen3.6-35b-a3b]\nmodel = %s\nmmproj = %s\n' "$T/files/qwen.gguf" "$T/files/mmproj.gguf" > "$T/models.ini"
  printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": "%s", "aliases": {"work": "qwen3.6-35b-a3b"}}' \
    $((20000 + $$ % 20000)) "$T/models" "$T/models.ini" > "$T/config/wilco/config.json"
  export XDG_CONFIG_HOME="$T/config"
  . "$ROOT/tools/private-data.sh"
  # the test app, installed for the check only; its words go to app.out
  mkdir -p "$T/data/applications"
  printf '[Desktop Entry]\nType=Application\nName=Wilco desk test app\nExec=sh -c "exec python3 -I \047%s\047 > \047%s\047 2> \047%s\047"\n' \
    "$ROOT/tools/desk-test-app.py" "$T/app.out" "$T/app.err" > "$T/data/applications/wilco-desk-test.desktop"
  # the stand-in in place of every engine build (private-data.sh linked the real ones: only the links go)
  BUILD=$(sed -n 's/^pub const LLAMA_BUILD: &str = "\(.*\)";/\1/p' "$ROOT/crates/wilco-core/src/engines.rs")
  for v in cuda-12.8 cuda-13.5 vulkan rocm-10.0 cpu; do
    d="$T/data/wilco/engines/$BUILD-$v"
    [ -L "$d" ] && rm "$d"
    mkdir -p "$d"
    printf '#!/bin/sh\nexec python3 -I "%s" "$@"\n' "$ROOT/tools/fake-engine.py" > "$d/llama-server"
    chmod +x "$d/llama-server"
  done
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CACHE_HOME="$T/cache" WILCO_SELFTEST="pc:Press the Send button"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK
  # verdicts on fd 3; what the buses and the services they start print goes to logs
  dbus-run-session -- sh "$0" inside "$T" "$BIN" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; BIN=$3; bad=0
# first, before anything starts: "inside" can also be run by hand, straight from the real desktop
[ -n "$T" ] && [ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in" >&3; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in" >&3; exit 1; }
exec 2>> "$T/stderr.log"
ok() { echo "PASS: $*" >&3; }
no() { echo "FAIL: $*" >&3; bad=1; }
wait_for() { n=$1; shift; for _ in $(seq "$n"); do "$@" && return 0; sleep 0.02; done; return 1; }
said() { grep -q "^selftest: $1" "$T/wilco.log"; }
mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT

sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
wait_for 250 test -S "$T/wayland-1" || { echo "FAIL: the desk never came up" >&3; exit 1; }
export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
"$BIN" toggle > "$T/wilco.log" 2>&1 &

# the panel started the private desk and opened the test app on it from Open an app
D="$T/wilco/desk"
wait_for 3000 said desk || { echo "FAIL: the private desk never came up" >&3; grep "selftest:\|rror" "$T/wilco.log" | tail -5 >&3; exit 1; }
wait_for 500 said "opened the test app" || no "the tray's Open an app did not offer the test app"
wait_for 500 grep -q ready "$T/app.out" && ok "the test app opened from Open an app, on the desk" \
  || no "the test app did not come up from Open an app"
for p in $(pgrep -u "$(id -u)" -f desk-test-app.py); do
  grep -qzx "XDG_RUNTIME_DIR=$D" /proc/$p/environ 2>/dev/null && grep -qzx "DBUS_SESSION_BUS_ADDRESS=unix:path=$D/bus" /proc/$p/environ 2>/dev/null \
    && ! grep -qz "^HYPRLAND_INSTANCE_SIGNATURE=" /proc/$p/environ && echo "$p"; done | grep -q . \
  && ok "the opened app has the desk's runtime folder and bus" || no "the opened app is not on the desk's own environment"

wait_for 6000 said stop || no "the job never got to Stop"
t0=$(date +%s%N)
wait_for 250 said ended || true
t1=$(date +%s%N)
ms=$(( (t1 - t0) / 1000000 ))
sleep 1
# killed outright, as a crash would: nothing of the desk may stay
on_desk() { for p in $(pgrep -u "$(id -u)"); do { grep -qzE "^XDG_RUNTIME_DIR=$D\$" /proc/$p/environ 2>/dev/null \
  || grep -qzF "$D/" /proc/$p/cmdline 2>/dev/null; } && echo "$p"; done; true; }
desk_sway() { for p in $(pgrep -u "$(id -u)" -x sway); do grep -qzF "$D/sway.conf" /proc/$p/cmdline 2>/dev/null && echo "$p"; done; true; }
sway_pid=$(desk_sway)
guard_pid=$(for p in $(pgrep -u "$(id -u)" -x sh); do
  tr '\0' '\n' < /proc/$p/cmdline 2>/dev/null | grep -qx "$sway_pid" && grep -qzF "kill -TERM" /proc/$p/cmdline && echo "$p"; done; true)
[ -n "$sway_pid" ] && [ -n "$guard_pid" ] || no "no desk sway ($sway_pid) or guard ($guard_pid) before the kill"
kill -9 $(mine wilco) 2>/dev/null || true
for _ in $(seq 20); do [ -z "$(on_desk)" ] && break; sleep 0.25; done
grep "^selftest: \(approve\|failed\|stop\|ended\)" "$T/wilco.log" | sed "s/^/  /" >&3

grep -q "^selftest: approve Click [A-P][1-9] in " "$T/wilco.log" && grep -qx clicked "$T/app.out" \
  && ok "the click on Send was asked for, with its place, and landed" || no "Send was not clicked"
# no note: AT-SPI on the desk's own bus told a text field from a password field
grep -qx "selftest: approve Type in Fields: hello" "$T/wilco.log" && grep -qx "typed hello" "$T/app.out" \
  && ok "typing hello was asked for (AT-SPI saw a text field) and arrived" || no "hello was not typed"
grep -qx "selftest: failed Wilco does not type into password fields." "$T/wilco.log" && ! grep -q "password typed" "$T/app.out" \
  && ok "typing into the password field was refused" || no "the password field was not refused"
stop_line=$(grep -n "^selftest: stop" "$T/wilco.log" | head -1 | cut -d: -f1)
end_line=$(grep -n "^selftest: ended" "$T/wilco.log" | head -1 | cut -d: -f1)
[ -n "$stop_line" ] && [ -n "$end_line" ] && [ "$end_line" -gt "$stop_line" ] && [ "$ms" -le 1000 ] \
  && ok "Stop ended the job in $ms ms" || no "Stop did not end the job within 1 s ($ms ms)"
[ -z "$(mine wilco)" ] || no "Wilco is still running after SIGKILL"
left=$(for p in $(on_desk) $guard_pid; do [ -e /proc/$p ] && cat /proc/$p/comm; done; true)
[ -z "$left" ] && ok "killed outright, Wilco took the desk's sway ($sway_pid), its guard, bus and apps with it" \
  || no "still running after Wilco was killed: $(echo $left)"

"$BIN" toggle > "$T/wilco2.log" 2>&1 &
if wait_for 3000 grep -q "^selftest: desk" "$T/wilco2.log"; then
  sway_pid=$(desk_sway)
  "$BIN" quit > /dev/null 2>&1 || true
  for _ in $(seq 40); do [ -z "$(mine wilco)$(on_desk)" ] && break; sleep 0.25; done
  left=$(for p in $(on_desk); do cat /proc/$p/comm 2>/dev/null; done; true)
  [ -z "$(mine wilco)" ] && [ -n "$sway_pid" ] && [ -z "$left" ] \
    && ok "after Quit, Wilco took the desk's sway ($sway_pid), its bus and apps with it" \
    || no "Quit: Wilco $(mine wilco) or the desk ($sway_pid: $(echo $left)) still running"
  [ ! -e "$T/wilco.desk" ] || no "after Quit the bar is still told of a desk"
else no "the private desk did not come up again"; tail -3 "$T/wilco2.log" >&3; fi

# the wing menu's Stop the private desk (wilco desk stop): the desk goes, Wilco stays
"$BIN" toggle > "$T/wilco3.log" 2>&1 &
if wait_for 3000 grep -q "^selftest: desk" "$T/wilco3.log"; then
  sway_pid=$(desk_sway)
  [ "$(cat "$T/wilco.desk" 2>/dev/null)" = up ] || no "the bar was not told the desk is up"
  "$BIN" desk stop > /dev/null 2>&1 || true
  for _ in $(seq 40); do [ -z "$(on_desk)" ] && break; sleep 0.25; done
  left=$(for p in $(on_desk); do cat /proc/$p/comm 2>/dev/null; done; true)
  [ -n "$(mine wilco)" ] && [ -n "$sway_pid" ] && [ -z "$left" ] && [ ! -e "$T/wilco.desk" ] \
    && ok "wilco desk stop ended the desk ($sway_pid) and told the bar; Wilco runs on" \
    || no "desk stop: Wilco '$(mine wilco)', desk left '$(echo $left)', bar file $(cat "$T/wilco.desk" 2>/dev/null)"
  [ "$("$BIN" desk stop)" = "There is no private desk." ] || no "a second desk stop did not say there is none"
  "$BIN" quit > /dev/null 2>&1 || true
  for _ in $(seq 40); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done
else no "the private desk did not come up a third time"; tail -3 "$T/wilco3.log" >&3; fi
[ "$bad" = 0 ] || { echo "the end of Wilco's log:"; grep -v "^\\[" "$T/wilco.log" | tail -8; tail -3 "$T/app.err"; } >&3
exit $bad
