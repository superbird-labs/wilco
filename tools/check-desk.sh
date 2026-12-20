#!/bin/sh
# Checks what Use this computer stands on, in an invisible headless sway of its
# own (never the real desktop): the desk offers a virtual pointer and keyboard,
# a pointer click lands on a button, wtype types into a field, AT-SPI sees a
# focused password field, grim takes the whole desk, Wilco's desk code looks at
# it and starts a private desk, a nested sway comes up inside it and can be shot too,
# and Wilco's own click, type and keys act there: a click lands, a click by a control's
# number lands, typing works, the
# password field is refused, a stopped step acts no more, typing stops where a
# character does not arrive, and a click or a key (but a paste) empties the clipboard first.
# usage: tools/check-desk.sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
if [ "${1:-}" != inside ]; then
  # build before the desk is up, so the tests below only run
  cargo test -q --manifest-path "$ROOT/Cargo.toml" -p wilco-core --test desk --no-run 2>&1 | tail -3
  T=$(mktemp -d); chmod 700 "$T"
  # anything still running with this desk's runtime folder, or naming a file in it, is a
  # leftover of this check: sway hides its environment (it has a file capability)
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'sweep; for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  printf 'default_border none\n' > "$T/nested.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data" XDG_CACHE_HOME="$T/cache"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK
  dbus-run-session -- sh "$0" inside "$T" "$ROOT" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; ROOT=$3; bad=0
# first, before anything starts: "inside" can also be run by hand, straight from the real desktop
[ -n "$T" ] && [ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in"; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in"; exit 1; }
exec 2>> "$T/stderr.log" # the buses and sway talk a lot; only verdicts go to the screen
ok() { echo "PASS: $*"; }
no() { echo "FAIL: $*"; bad=1; }
wait_for() { for _ in $(seq 100); do "$@" && return 0; sleep 0.1; done; return 1; }
desk_test() { cargo test -q --manifest-path "$ROOT/Cargo.toml" -p wilco-core --test desk -- --ignored --exact "$1" > "$T/$1.log" 2>&1; }
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT

sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
wait_for test -S "$T/wayland-1" || { echo "FAIL: the desk never came up"; tail -5 "$T/sway.log"; exit 1; }
export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
SWAYSOCK=$(ls "$T"/sway-ipc.*.sock); export SWAYSOCK
# not on PATH everywhere: look there first, then where distributions keep them
atspi() { command -v "$1" || for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core /usr/lib/at-spi2; do
  [ -x "$d/$1" ] && echo "$d/$1" && return; done; echo "$1"; }
"$(atspi at-spi-bus-launcher)" --launch-immediately > "$T/atspi.log" 2>&1 &
# the accessibility bus would start the registry through systemd, which this session has not got
wait_for dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus org.a11y.Bus.GetAddress > /dev/null 2>&1
"$(atspi at-spi2-registryd)" > "$T/registry.log" 2>&1 &
sleep 0.5
python3 -I "$ROOT/tools/desk-test-app.py" > "$T/app.out" 2> "$T/app.err" &
wait_for grep -q ready "$T/app.out" || { echo "FAIL: the test app never came up"; cat "$T/app.err"; exit 1; }
sleep 1

if desk_test desk_offers_pointer_and_keyboard; then ok "the desk offers a virtual pointer and keyboard"
else no "no virtual pointer or keyboard"; tail -5 "$T/desk_offers_pointer_and_keyboard.log"; fi

swaymsg -q '[title="Fields"] focus'
# a new virtual keyboard loses its first key unless it waits a moment; and the
# desk has no keyboard but wtype's, so windows lose the focus when it ends: it stays 5 s
wtype -s 200 hello -s 5000 & held=$!
if wait_for grep -qx "typed hello" "$T/app.out"; then ok "wtype typed hello into the text field"
else no "wtype: no 'typed hello'"; cat "$T/app.out"; fi
wait_for grep -qx "focus password" "$T/app.out" || no "the password field never got the focus"
if desk_test focused_password_field_is_seen; then ok "AT-SPI sees the focused password field"
else no "AT-SPI did not report a focused password text"; sed -n "/panicked/,/^note/p" "$T/focused_password_field_is_seen.log"; fi
wait $held || true

WILCO_DESK_TARGET=$(swaymsg -t get_tree | python3 -I -c '
import json, sys
def walk(n):
    if n.get("name") == "Send" and n.get("pid"):
        r = n["rect"]; print("%d,%d" % (r["x"] + r["width"] // 2, r["y"] + r["height"] // 2)); sys.exit()
    for c in n.get("nodes", []) + n.get("floating_nodes", []): walk(c)
walk(json.load(sys.stdin))')
export WILCO_DESK_TARGET
if desk_test pointer_click_lands && wait_for grep -qx clicked "$T/app.out"; then ok "a pointer click at $WILCO_DESK_TARGET pressed Send"
else no "the click at '$WILCO_DESK_TARGET' did not press Send"; tail -5 "$T/pointer_click_lands.log"; fi

if grim "$T/shot.png" && file "$T/shot.png" | grep -q "PNG image data, 1280 x 800"; then ok "grim took the 1280x800 desk"
else no "grim: $(file "$T/shot.png" 2>&1)"; fi

if desk_test look_works_on_the_desk; then ok "Wilco's desk looked (grid picture, windows, a closer look) and started and stopped a private desk"
else no "looking on the desk"; sed -n "/panicked/,/^note/p" "$T/look_works_on_the_desk.log"; fi

# Wilco's acting tools on this desk: each test is one step, the app says what arrived
clicks() { grep -cx clicked "$T/app.out"; }
before=$(clicks)
if desk_test click_lands && wait_for sh -c '[ "$(grep -cx clicked "$0")" -gt "$1" ]' "$T/app.out" "$before"; then ok "Wilco's click (after a look, with its approval picture) pressed Send"
else no "Wilco's click did not press Send"; sed -n "/panicked/,/^note/p" "$T/click_lands.log"; fi
before=$(clicks)
if desk_test a_numbered_control_is_clicked && wait_for sh -c '[ "$(grep -cx clicked "$0")" -gt "$1" ]' "$T/app.out" "$before"; then ok "a look numbered the window's controls (the password field nameless) and a click by number pressed Send"
else no "the click by number did not press Send"; sed -n "/panicked/,/^note/p" "$T/a_numbered_control_is_clicked.log"; fi
before=$(clicks)
if desk_test stop_mid_job_acts_no_more && sleep 1 && [ "$(clicks)" = "$before" ]; then ok "a stopped step acts no more"
else no "a stopped step still acted"; sed -n "/panicked/,/^note/p" "$T/stop_mid_job_acts_no_more.log"; fi
if desk_test typing_works && wait_for grep -qx "notes linia" "$T/app.out"; then ok "Wilco typed linia into Notes, AT-SPI saw a text field"
else no "Wilco's typing"; sed -n "/panicked/,/^note/p" "$T/typing_works.log"; fi
FULL=$(printf '0123456789%.0s' 1 2 3 4 5 6 7 8 9)
if desk_test stop_mid_typing_types_no_more && sleep 1 && grep -q "^notes linia0" "$T/app.out" && ! grep -qx "notes linia$FULL" "$T/app.out"; then
  ok "Stop mid-typing typed no more ($(sed -n 's/^notes linia//p' "$T/app.out" | tail -1 | awk '{print length}') of 90 characters)"
else no "Stop mid-typing"; sed -n "/panicked/,/^note/p" "$T/stop_mid_typing_types_no_more.log"; grep "^notes" "$T/app.out" | tail -2 || true; fi
if desk_test password_field_is_refused && sleep 1 && ! grep -q "password typed" "$T/app.out"; then ok "Wilco refused to type, press keys, paste or middle-click into the password field"
else no "the password field was not refused"; sed -n "/panicked/,/^note/p" "$T/password_field_is_refused.log"; grep "password typed" "$T/app.out" || true; fi
if desk_test typing_stops_where_the_focus_moves && sleep 1 && grep -qx "form hello" "$T/app.out" && ! grep -q "password typed" "$T/app.out"; then ok "typing stopped when the app moved the focus to its password field"
else no "typing went on after the focus moved"; sed -n "/panicked/,/^note/p" "$T/typing_stops_where_the_focus_moves.log"; grep "^form\|password typed" "$T/app.out" | tail -3 || true; fi
if desk_test typing_stops_when_a_character_does_not_arrive && sleep 1 && grep -qx "short abc" "$T/app.out"; then ok "typing stopped where a character did not show up in the field"
else no "typing went on past a character that never arrived"; sed -n "/panicked/,/^note/p" "$T/typing_stops_when_a_character_does_not_arrive.log"; grep "^short" "$T/app.out" | tail -2 || true; fi
if desk_test menu_paste_after_a_click_pastes_nothing && sleep 1 && grep -qx "paste abc" "$T/app.out" && ! grep -q "xyz" "$T/app.out"; then ok "Paste from the right-click menu pasted nothing: the click emptied the clipboard"
else no "the menu pasted after a click"; sed -n "/panicked/,/^note/p" "$T/menu_paste_after_a_click_pastes_nothing.log"; grep "^paste" "$T/app.out" | tail -2 || true; fi
if desk_test an_app_opened_from_its_entry_shows_on_the_desk; then ok "an app opened from its desktop entry showed on the desk"
else no "Open an app"; sed -n "/panicked/,/^note/p" "$T/an_app_opened_from_its_entry_shows_on_the_desk.log"; fi
if desk_test keys_empty_the_clipboard_first; then ok "every key but a paste emptied the clipboard first"
else no "a key left the clipboard full"; sed -n "/panicked/,/^note/p" "$T/keys_empty_the_clipboard_first.log"; fi

# the private desk: a sway inside this one, with its own runtime folder
N="$T/nested"; mkdir -m 700 "$N"
( XDG_RUNTIME_DIR="$N" WAYLAND_DISPLAY="$T/wayland-1" WLR_BACKENDS=wayland exec env -u SWAYSOCK sway -c "$T/nested.conf" > "$T/nested.log" 2>&1 ) &
if wait_for sh -c 'ls "$0"/wayland-* 2>/dev/null | grep -qv lock' "$N"; then
  inner=$(basename "$(ls "$N"/wayland-* | grep -v lock | head -1)"); sleep 1
  if XDG_RUNTIME_DIR="$N" WAYLAND_DISPLAY="$inner" grim "$T/nested.png" && file "$T/nested.png" | grep -q "PNG image data"; then
    ok "a nested sway came up and grim shot it ($(file -b "$T/nested.png" | cut -d, -f2 | tr -d ' '))"
  else no "grim on the nested sway: $(file "$T/nested.png" 2>&1)"; fi
else no "the nested sway never came up"; tail -5 "$T/nested.log"; fi

exit $bad
