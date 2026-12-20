#!/bin/sh
# Use this computer on "Your screen", end to end, with no model and never on the real desktop:
# "your screen" here is an invisible headless sway of the check's own (its own runtime folder,
# WAYLAND_DISPLAY and bus), and Wilco runs in it as it would in the person's session, with its
# own data, settings and sound and the scripted stand-in engine (tools/fake-engine.py).
# hyprctl and swaymsg on PATH are stand-ins that log their arguments (swaymsg then runs the real
# one, aimed at the check's sway; hyprctl answers ok and reaches nothing).
# The panel's tray is set to Your screen as a person would, and the job "press the Send button"
# runs there, every card approved with Enter: each action asks, Send is clicked, "hello" is
# typed, the password field is refused, and Super+Esc (pressed on the check's sway) stops the
# job. Super+Esc is bound while the job runs and removed after it. Then Wilco is killed outright
# mid-job: its marker stays, and the next start removes the bind; wilco quit mid-job removes it
# at once. Last, a marker left on a
# Hyprland (a stand-in hyprctl) is cleared the same way at start, the person's own Super+Esc put back.
# The person's clipboard is never emptied there. Pictures of the tray's choice and of a card go
# to ~/.cache/wilco-real-screen.
# usage: tools/check-screen.sh <wilco binary>
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1:-}" != inside ]; then
  BIN=$(realpath "$1")
  SHOTS=${XDG_CACHE_HOME:-$HOME/.cache}/wilco-real-screen; mkdir -p "$SHOTS"
  T=$(mktemp -d); chmod 700 "$T"
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'command -v sound_stop > /dev/null && sound_stop; sweep; for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  trap 'exit 1' INT TERM
  . "$ROOT/tools/private-sound.sh"
  mkdir -p "$T/config/wilco" "$T/files" "$T/models" "$T/bin"
  : > "$T/files/qwen.gguf"; : > "$T/files/mmproj.gguf"
  printf '[qwen3.6-35b-a3b]\nmodel = %s\nmmproj = %s\n' "$T/files/qwen.gguf" "$T/files/mmproj.gguf" > "$T/models.ini"
  printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": "%s", "aliases": {"work": "qwen3.6-35b-a3b"}}' \
    $((20000 + $$ % 20000)) "$T/models" "$T/models.ini" > "$T/config/wilco/config.json"
  export XDG_CONFIG_HOME="$T/config"
  . "$ROOT/tools/private-data.sh"
  BUILD=$(sed -n 's/^pub const LLAMA_BUILD: &str = "\(.*\)";/\1/p' "$ROOT/crates/wilco-core/src/engines.rs")
  for v in cuda-12.8 cuda-13.5 vulkan rocm-10.0 cpu; do
    d="$T/data/wilco/engines/$BUILD-$v"
    [ -L "$d" ] && rm "$d"
    mkdir -p "$d"
    printf '#!/bin/sh\nexec python3 -I "%s" "$@"\n' "$ROOT/tools/fake-engine.py" > "$d/llama-server"
    chmod +x "$d/llama-server"
  done
  # the stand-ins: each logs its arguments; swaymsg then runs the real one
  command -v swaymsg > "$T/real-swaymsg"
  printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/swaymsg.log"\nexec "%s" "$@"\n' "$T" "$(command -v swaymsg)" > "$T/bin/swaymsg"
  printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s/hyprctl.log"\necho ok\n' "$T" > "$T/bin/hyprctl"
  chmod +x "$T/bin/swaymsg" "$T/bin/hyprctl"
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  export PATH="$T/bin:$PATH"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CACHE_HOME="$T/cache"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK WILCO_SELFTEST
  dbus-run-session -- sh "$0" inside "$T" "$BIN" "$SHOTS" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; BIN=$3; SHOTS=$4; bad=0
# first, before anything starts: "inside" can also be run by hand, straight from the real desktop
[ -n "$T" ] && [ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in" >&3; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in" >&3; exit 1; }
[ "$(command -v hyprctl)" = "$T/bin/hyprctl" ] && [ "$(command -v swaymsg)" = "$T/bin/swaymsg" ] || { echo "FAIL: the stand-ins are not first on PATH" >&3; exit 1; }
exec 2>> "$T/stderr.log"
ok() { echo "PASS: $*" >&3; }
no() { echo "FAIL: $*" >&3; bad=1; }
wait_for() { n=$1; shift; for _ in $(seq "$n"); do "$@" && return 0; sleep 0.02; done; return 1; }
said() { grep -q "^selftest: $1" "$2"; }
mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
binds() { cat "$T/swaymsg.log" 2>/dev/null | grep -c "bindsym --no-warn Mod4+Escape exec $BIN stop\$" || true; }
unbinds() { cat "$T/swaymsg.log" 2>/dev/null | grep -cx -- "-s $SWAYSOCK -- unbindsym Mod4+Escape" || true; }
M="$T/wilco/stop-key"
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT

# "your screen": sway 1.12 falls over on an empty SWAYSOCK, so it starts without one
env -u SWAYSOCK sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
wait_for 250 test -S "$T/wayland-1" || { echo "FAIL: the stand-in screen never came up" >&3; exit 1; }
export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
SWAYSOCK=$(ls "$T"/sway-ipc.*.sock); export SWAYSOCK
# AT-SPI on the check's own bus, as a person's session has it
atspi() { command -v "$1" || for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core /usr/lib/at-spi2; do
  [ -x "$d/$1" ] && echo "$d/$1" && return; done; echo "$1"; }
"$(atspi at-spi-bus-launcher)" --launch-immediately > "$T/atspi.log" 2>&1 &
wait_for 250 sh -c 'dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus org.a11y.Bus.GetAddress > /dev/null 2>&1'
"$(atspi at-spi2-registryd)" > "$T/registry.log" 2>&1 &
sleep 0.5
# the person's windows: the test app, open on their screen before the job
python3 -I "$ROOT/tools/desk-test-app.py" > "$T/app.out" 2> "$T/app.err" &
wait_for 250 grep -q ready "$T/app.out" || { echo "FAIL: the test app never came up" >&3; cat "$T/app.err" >&3; exit 1; }

# what the person copied before the job is theirs: no click or key of the job empties it
wl-copy "copied by the person" && wl-copy --primary "selected by the person"
WILCO_SELFTEST="screen:Press the Send button" "$BIN" toggle > "$T/wilco.log" 2>&1 &
L="$T/wilco.log"
wait_for 3000 said "screen chosen" "$L" || { echo "FAIL: Your screen was never picked" >&3; grep "selftest:\|rror" "$L" | tail -5 >&3; exit 1; }
# the job starts 1.5 s after the choice
[ ! -e "$M" ] && [ "$(binds)" = 0 ] && ok "no Super+Esc before the job" || no "Super+Esc was bound before any job"
sleep 0.4
grim "$SHOTS/tray-your-screen.png" && ok "the tray's choice, Your screen, pictured in $SHOTS" || no "no picture of the tray"

# the first card: pictured, and Super+Esc is bound while the job runs
wait_for 6000 grep -q "^selftest: approve Click" "$L" && sleep 0.4 && grim "$SHOTS/card-your-screen.png" \
  && ok "a card on Your screen pictured in $SHOTS" || no "no card to picture"
[ "$(binds)" -ge 1 ] && [ -e "$M" ] && ok "Super+Esc is bound for the job, its marker down" || no "Super+Esc not bound during the job ($(binds), marker $(ls "$M" 2>&1))"
# a reload of the desktop's config mid-job (an Omarchy theme change) drops the bind: the
# stand-in is bypassed, so only the next action can put it back
"$(cat "$T/real-swaymsg")" -s "$SWAYSOCK" unbindsym Mod4+Escape > /dev/null

wait_for 6000 said "failed Wilco does not type into password fields." "$L" || no "the password field was never refused"
# Super+Esc, pressed on "your screen": sway runs wilco stop
sleep 1.5
! said ended "$L" || no "the job ended before Super+Esc was pressed"
wtype -s 200 -M logo -k Escape -m logo
t0=$(date +%s%N)
wait_for 250 said ended "$L" || true
ms=$(( ($(date +%s%N) - t0) / 1000000 ))
grep "^selftest: \(approve\|failed\|ended\)" "$L" | sed "s/^/  /" >&3

# switch, click and type hello each asked; typing into the password field was refused before any card
n=$(grep -c "^selftest: approve " "$L" || true)
[ "$n" = 3 ] && ! grep -q "failed This step could not be shown" "$L" \
  && ok "every action asked first ($n cards: switch, click, type)" || no "an action ran without its card, or one asked that should not ($n cards)"
grep -q "^selftest: approve Click [A-P][1-9] in " "$L" && grep -qx clicked "$T/app.out" \
  && ok "Do it clicked Send on your screen" || no "Send was not clicked"
grep -q "^selftest: approve Type in Fields: hello" "$L" && grep -qx "typed hello" "$T/app.out" \
  && ok "Do it typed hello into the window, brought to the front again" || no "hello was not typed"
[ "$(wl-paste -n)" = "copied by the person" ] && [ "$(wl-paste --primary -n)" = "selected by the person" ] \
  && ok "the person's clipboard and selection are as they left them" || no "the job emptied the person's clipboard ('$(wl-paste -n 2>&1)')"
grep -qx "selftest: failed Wilco does not type into password fields." "$L" && ! grep -q "password typed" "$T/app.out" \
  && ok "typing into the password field was refused" || no "the password field was not refused"
grep -q "^selftest: ended" "$L" && [ "$ms" -le 1500 ] && ! grep -q "^selftest: stop$" "$L" \
  && ok "Super+Esc stopped the job in $ms ms, bound again after a reload took it" || no "Super+Esc did not stop the job within 1.5 s ($ms ms)"
wait_for 250 sh -c '[ ! -e "$0" ]' "$M" || true
[ "$(unbinds)" = 1 ] && [ ! -e "$M" ] && ok "Super+Esc removed when the job ended, the marker with it" \
  || no "after the job: $(unbinds) unbinds, marker $(ls "$M" 2>&1)"
"$BIN" quit > /dev/null 2>&1 || true
for _ in $(seq 40); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done

# a crash mid-job: the bind and its marker stay, and the next start removes them
before=$(binds)
WILCO_SELFTEST="screen:Press the Send button" "$BIN" toggle > "$T/wilco2.log" 2>&1 &
if wait_for 6000 sh -c '[ "$(grep -c "bindsym --no-warn Mod4+Escape exec" "$0")" -gt "$1" ]' "$T/swaymsg.log" "$before"; then
  kill -9 $(mine wilco) 2>/dev/null || true
  for _ in $(seq 20); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done
  [ -e "$M" ] && [ "$(unbinds)" = 1 ] && ok "killed mid-job, Wilco left Super+Esc and its marker" || no "after the kill: marker $(ls "$M" 2>&1), $(unbinds) unbinds"
  WILCO_SELFTEST=idle "$BIN" toggle > "$T/wilco3.log" 2>&1 &
  wait_for 1500 sh -c '[ ! -e "$0" ]' "$M" || true
  [ ! -e "$M" ] && [ "$(unbinds)" = 2 ] && ok "the next start removed the Super+Esc a crash left, and its marker" \
    || no "the next start: marker $(ls "$M" 2>&1), $(unbinds) unbinds"
  "$BIN" quit > /dev/null 2>&1 || true
  for _ in $(seq 40); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done
else no "the second job never bound Super+Esc"; tail -3 "$T/wilco2.log" >&3; fi

# wilco quit mid-job: Super+Esc is the person's own again as Wilco goes
before=$(binds); gone=$(unbinds)
WILCO_SELFTEST="screen:Press the Send button" "$BIN" toggle > "$T/wilco5.log" 2>&1 &
if wait_for 6000 sh -c '[ "$(grep -c "bindsym --no-warn Mod4+Escape exec" "$0")" -gt "$1" ]' "$T/swaymsg.log" "$before"; then
  "$BIN" quit > /dev/null 2>&1 || true
  for _ in $(seq 40); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done
  [ -z "$(mine wilco)" ] && [ ! -e "$M" ] && [ "$(unbinds)" = $((gone + 1)) ] \
    && ok "wilco quit mid-job removed Super+Esc and its marker" || no "after wilco quit: marker $(ls "$M" 2>&1), $(unbinds) unbinds"
else no "the third job never bound Super+Esc"; tail -3 "$T/wilco5.log" >&3; fi

# the same on Hyprland: a marker a crash left there, cleared at start through hyprctl (the stand-in)
printf '{"ipc":{"hypr":"check-hypr"},"restore":["bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system"]}' > "$M"
HYPRLAND_INSTANCE_SIGNATURE=check-hypr WILCO_SELFTEST=idle "$BIN" toggle > "$T/wilco4.log" 2>&1 &
wait_for 1500 sh -c '[ ! -e "$0" ]' "$M" || true
[ ! -e "$M" ] && grep -qx "keyword unbind SUPER,Escape" "$T/hyprctl.log" \
  && grep -qx "keyword bindd SUPER,ESCAPE,Power menu,exec,omarchy-menu system" "$T/hyprctl.log" \
  && ok "on Hyprland the next start unbound Super+Esc with hyprctl and put the person's own back" \
  || no "Hyprland: marker $(ls "$M" 2>&1), hyprctl said: $(cat "$T/hyprctl.log" 2>/dev/null | tr '\n' '|')"
"$BIN" quit > /dev/null 2>&1 || true
for _ in $(seq 40); do [ -z "$(mine wilco)" ] && break; sleep 0.25; done
[ "$bad" = 0 ] || { echo "the end of Wilco's log:"; grep -v "^\\[" "$L" | tail -8; tail -3 "$T/app.err"; } >&3
exit $bad
