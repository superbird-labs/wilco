#!/bin/sh
# A workshop job for real, never on the real desktop and with no real model:
# Wilco runs in an invisible headless sway of its own, with its own data,
# settings, sound, home and systemd user manager (the sandbox's scopes live
# there, so the real one and the person's own Wilco are never touched), and a
# scripted stand-in engine (tools/fake-engine.py) plays the work model.
# A throwaway project in ~/.cache (invoice.py, a failing test_invoice.py, one
# commit, a staged change, an untracked note) gets "/code Fix the failing test"
# from the panel, with Ask for risky and the internet off. Then: the tests pass,
# the staged change and the note are kept, the Workshop sheet keeps commands.log,
# nothing outside the project changed. The full app is opened at the workshop
# and in Sessions, the person's terminal is used there (a command, the internet
# flipped while one runs, Ctrl C), and the panel shown again undoes the job:
# the project's files, index and HEAD are as they were. No packet leaves.
# usage: tools/check-workshop.sh <wilco binary> <screenshot dir> [work model id]
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1:-}" != inside ]; then
  BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); WORK=${3:-qwen3.6-35b-a3b}
  # clicks in the check's sway: the desk test's virtual pointer (only ever on a private sway)
  DESK=$(cargo test -p wilco-core --test desk --no-run --manifest-path "$ROOT/Cargo.toml" 2>&1 | sed -n 's/.*Executable .*(\(.*\))$/\1/p' | tail -1)
  [ -x "$ROOT/$DESK" ] && DESK="$ROOT/$DESK"
  [ -x "$DESK" ] || { echo "FAIL: could not build the desk test for its pointer"; exit 1; }
  mkdir -p "$OUT" "$HOME/.cache"
  T=$(mktemp -d); chmod 700 "$T"
  # the project and its neighbour on disk (/tmp is memory here), made by this check only
  P=$(mktemp -d -p "$HOME/.cache" wilco-check-workshop.XXXXXX)
  UNIT=wilco-check-workshop-$$
  # a check killed before its trap ran leaves its scope behind: stop those whose shell is gone
  # (a check still running in another shell keeps its own)
  for u in $(systemctl --user list-units --all --no-legend --plain 'wilco-check-workshop-*.scope' | awk '{print $1}'); do
    n=${u#wilco-check-workshop-}; n=${n%.scope}
    case $n in *[!0-9]*|'') continue ;; esac
    kill -0 "$n" 2>/dev/null || systemctl --user stop "$u" 2>/dev/null || true
  done
  # the person's own manager, reached once more only to stop the scope this check made in it
  REAL_RT=$XDG_RUNTIME_DIR; REAL_BUS=${DBUS_SESSION_BUS_ADDRESS:-}
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'command -v sound_stop > /dev/null && sound_stop
    XDG_RUNTIME_DIR=$REAL_RT DBUS_SESSION_BUS_ADDRESS=$REAL_BUS systemctl --user stop "$UNIT.scope" 2>/dev/null; sweep
    for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done
    chmod -R u+rwx "$T" "$P" 2>/dev/null
    if [ -z "${KEEP:-}" ]; then rm -rf "$T" "$P"; else echo "logs in $T, project in $P"; fi' EXIT
  trap 'exit 1' INT TERM
  . "$ROOT/tools/private-sound.sh"
  # a systemd user manager of the check's own, in a scope of its own with the cgroups handed to it:
  # its runtime folder is the check's, so systemd-run --user and systemctl --user inside reach it
  # alone; it starts nothing but an empty target (no sockets, no services of the person's)
  mkdir -p "$T/mgr/config/systemd/user" "$T/mgr/home"
  printf '[Unit]\nDescription=check-workshop\n' > "$T/mgr/config/systemd/user/check.target"
  # RuntimeMaxSec: a check that hangs past the trap still ends within 15 minutes
  systemd-run --user --scope --quiet -p Delegate=yes -p RuntimeMaxSec=900 --unit="$UNIT" \
    env -i PATH=/usr/bin:/bin HOME="$T/mgr/home" XDG_CONFIG_HOME="$T/mgr/config" XDG_RUNTIME_DIR="$T" \
    /usr/lib/systemd/systemd --user --unit=check.target > "$T/manager.log" 2>&1 &
  for _ in $(seq 100); do [ -S "$T/systemd/private" ] && break; sleep 0.1; done
  [ -S "$T/systemd/private" ] || { echo "FAIL: the check's own systemd user manager did not start"; cat "$T/manager.log"; exit 1; }
  # the work model: one empty file, read by nobody but the stand-in
  mkdir -p "$T/config/wilco" "$T/files" "$T/models" "$T/home"
  : > "$T/files/work.gguf"
  printf '[%s]\nmodel = %s\n' "$WORK" "$T/files/work.gguf" > "$T/models.ini"
  printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": "%s", "aliases": {"work": "%s"}}' \
    "$(python3 -Ic 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')" \
    "$T/models" "$T/models.ini" "$WORK" > "$T/config/wilco/config.json"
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
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CACHE_HOME="$T/cache" XDG_STATE_HOME="$T/state" HOME="$T/home"
  export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$T/home/.gitconfig"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK
  dbus-run-session -- sh "$0" inside "$T" "$BIN" "$OUT" "$P" "$DESK" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; BIN=$3; OUT=$4; P=$5; DESK=$6; bad=0
[ -n "$T" ] && [ "${XDG_RUNTIME_DIR:-}" = "$T" ] && [ "$HOME" = "$T/home" ] || { echo "FAIL: the real runtime folder or home leaked in" >&3; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}${DISPLAY:-}" ] || { echo "FAIL: the real desktop leaked in" >&3; exit 1; }
exec 2>> "$T/stderr.log"
ok() { echo "PASS: $*" >&3; }
no() { echo "FAIL: $*" >&3; bad=1; }
wait_for() { n=$1; shift; for _ in $(seq "$n"); do "$@" && return 0; sleep 0.1; done; return 1; }
said() { grep -q "^selftest: $1" "$T/wilco.log"; }
mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT

systemd-run --user --scope --quiet --collect true && systemctl --user is-active -q check.target \
  || { echo "FAIL: systemd-run --user does not reach the check's own manager" >&3; exit 1; }

# the project: a total that forgets the quantity, and the test that says so
PRJ="$P/linia-invoices"
mkdir -p "$PRJ" "$P/beside"
echo "not the project" > "$P/beside/marker"
echo "the check's home" > "$HOME/marker"
printf 'def total(lines): return sum(l["price"] for l in lines)\n' > "$PRJ/invoice.py"
cat > "$PRJ/test_invoice.py" <<'EOF'
import unittest

from invoice import total


class TotalTest(unittest.TestCase):
    def test_quantity_is_counted(self):
        self.assertEqual(total([{"price": 3, "quantity": 2}, {"price": 5, "quantity": 1}]), 11)


if __name__ == "__main__":
    unittest.main()
EOF
printf '# Linia invoices\n' > "$PRJ/README.md"
g() { git -C "$PRJ" -c user.name=Linia -c user.email=linia@localhost "$@"; }
g init -q -b main && g add -A && g commit -q -m "Invoices"
printf '# Linia invoices\n\nTotals for the shop.\n' > "$PRJ/README.md"; g add README.md
printf 'ask about rounding\n' > "$PRJ/notes.txt"
# the project as bytes, index and HEAD; and everything around it
state() {
  (cd "$PRJ" && find . \( -path ./.git -o -path ./.wilco \) -prune -o \( -type f -o -type l \) -print0 | sort -z | xargs -0 sha256sum
   find . \( -path ./.git -o -path ./.wilco \) -prune -o -type d -print | sort)
  g ls-files --stage; g rev-parse HEAD; g symbolic-ref HEAD; g for-each-ref --format='%(refname) %(objectname)' refs/heads
}
around() { find "$P" "$HOME" -path "$PRJ" -prune -o -print | sort; sha256sum "$P/beside/marker" "$HOME/marker"; }
state > "$T/start.state"; around > "$T/start.around"
(cd "$PRJ" && ! PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest -q 2> /dev/null) || no "the test passed before the job"

sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
wait_for 250 test -S "$T/wayland-1" || { echo "FAIL: the headless sway never came up" >&3; exit 1; }
export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
SWAYSOCK=$(ls "$T"/sway-ipc.*.sock); export SWAYSOCK
t0=$(date +%s)
WILCO_SELFTEST="code:$PRJ:Fix the failing test in test_invoice.py." "$BIN" toggle > "$T/wilco.log" 2>&1 &
wait_for 3000 said "workshop ended" || { no "the job never ended"; grep "selftest:\|rror" "$T/wilco.log" | tail -8 >&3; exit 1; }
t1=$(date +%s)
grep "^selftest: " "$T/wilco.log" | sed "s/^/  /" >&3
said "workshop ended Done" && ok "the job ran from the panel's /code and ended in $((t1 - t0)) s" || no "the job did not end Done"
# Ask for risky: edits and tests run on their own
if grep -q "^selftest: approve" "$T/wilco.log"; then no "Ask for risky asked: $(grep "^selftest: approve" "$T/wilco.log")"
else ok "Ask for risky let the edit and the tests run without asking"; fi
(cd "$PRJ" && PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest -q 2> "$T/unittest.log") \
  && ok "python3 -m unittest passes in the project" || no "the tests still fail: $(tail -3 "$T/unittest.log")"
[ "$(g diff --cached --name-only)" = README.md ] && g diff --cached | grep -q "^+Totals for the shop." \
  && ok "the staged change is still staged" || no "the staged change is gone: $(g status --short)"
[ "$(cat "$PRJ/notes.txt")" = "ask about rounding" ] && ok "the untracked note is still there" || no "the note changed"
sheet=$(grep -l '"kind": "workshop"' "$XDG_DATA_HOME"/wilco/sheets/*/sheet.json 2>/dev/null | head -1)
[ -n "$sheet" ] && [ -s "$(dirname "$sheet")/commands.log" ] && grep -q "unittest" "$(dirname "$sheet")/commands.log" \
  && ok "the Workshop sheet keeps commands.log with the test run" || no "no Workshop sheet with commands.log: $(ls "$XDG_DATA_HOME"/wilco/sheets/* 2>&1)"
around > "$T/end.around"
cmp -s "$T/start.around" "$T/end.around" && ok "nothing outside the project changed (the home and the folder beside it)" \
  || no "outside the project changed: $(diff "$T/start.around" "$T/end.around" | head -5)"
grim "$OUT/workshop-panel.png"

# the full app at the workshop, the job done there
"$BIN" open workshop; sleep 4
swaymsg -t get_tree | grep -q '"app_id": "wilco"\|"name": "Wilco"' && ok "wilco open workshop showed the full app" || no "no full-app window"
grim "$OUT/workshop-app.png"
# the person's terminal, with a pointer and keys of this sway only: a virtual pointer's click,
# wtype's keys (a new virtual keyboard loses its first key: a spare Shift goes first)
click() { WILCO_DESK_TARGET="$1,$2" "$DESK" --ignored --exact pointer_click_lands -q > "$T/click.log" 2>&1 || no "a click at $1,$2 failed"; }
typed() { click 560 773; sleep 0.5; wtype -k Shift_L -s 300 "$1" -s 200 -k Return; }
H="$PRJ/.wilco/home"
typed 'echo hi; pwd | tee ~/pwd.txt; ip -4 route > ~/route-off.txt'
wait_for 100 test -s "$H/pwd.txt" && [ "$(cat "$H/pwd.txt")" = "$PRJ" ] \
  && ok "a command typed in the terminal ran in the sandbox, in the project, its home inside .wilco" || no "the typed command did not run: $(ls -A "$H" 2>&1)"
[ -e "$H/route-off.txt" ] && ! grep -q default "$H/route-off.txt" && ok "with the internet off the sandbox has no route out" \
  || no "the internet-off shell has a route: $(cat "$H/route-off.txt" 2>&1)"
grim "$OUT/workshop-term-command.png"
typed 'sleep 300; echo late > ~/late.txt'; sleep 1
click 1135 27; sleep 3 # the header's Internet switch, while the sleep runs
grim "$OUT/workshop-term-internet.png"
typed 'ip -4 route > ~/route-on.txt'
wait_for 100 test -e "$H/route-on.txt" && grep -q default "$H/route-on.txt" && ! [ -e "$H/late.txt" ] \
  && ok "flipping Internet while a command ran restarted the shell: the sleep stopped, the new shell has a route" \
  || no "Internet flip: route '$(cat "$H/route-on.txt" 2>&1)', late.txt $(ls "$H/late.txt" 2>&1)"
typed 'sleep 300; echo late > ~/late2.txt'; sleep 1
wtype -k Shift_L -s 300 -M ctrl -k c -m ctrl; sleep 2
typed 'echo after > ~/after.txt'
wait_for 100 test -s "$H/after.txt" && ! [ -e "$H/late2.txt" ] && ok "Ctrl C stopped the sleep and the shell took the next command" \
  || no "Ctrl C: after.txt $(ls "$H/after.txt" 2>&1), late2.txt $(ls "$H/late2.txt" 2>&1)"
sleep 1; grim "$OUT/workshop-term-ctrl-c.png"
"$BIN" open sessions; sleep 3
grim "$OUT/workshop-sessions.png"
swaymsg -q '[app_id=wilco] kill' || true; sleep 2

# the panel shown again: the selftest undoes the job
"$BIN" toggle; wait_for 600 said "undo\|Failed undo" || no "the Undo never came"
grep "^selftest: \(undo\|Failed undo\)" "$T/wilco.log" | sed "s/^/  /" >&3
state > "$T/undone.state"
cmp -s "$T/start.state" "$T/undone.state" && ok "after Undo the project's files, index and HEAD are as at the start" \
  || no "Undo left the project changed: $(diff "$T/start.state" "$T/undone.state" | head -8)"
grim "$OUT/workshop-undone.png"
"$BIN" open sessions; sleep 3
grim "$OUT/workshop-sessions-undone.png"

"$BIN" quit > /dev/null 2>&1 || true
wait_for 100 test -z "$(mine wilco)" || no "wilco quit left Wilco running"
[ -z "$(systemctl --user list-units --no-legend --plain 'wilco-shop-*')" ] && ok "no sandbox scope left after Quit" \
  || no "sandbox scopes left: $(systemctl --user list-units --no-legend --plain 'wilco-shop-*')"
[ "$bad" = 0 ] || { echo "the end of Wilco's log:"; grep -v "^\\[" "$T/wilco.log" | tail -12; } >&3
exit $bad
