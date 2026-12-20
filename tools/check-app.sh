#!/bin/sh
# Makes one sheet of each kind for real from the panel (a picture, a recording's
# words, words said, an answer) in an invisible headless sway, then opens the
# full app with `wilco open`, walks it with keys typed into that sway only,
# deletes a sheet, and takes screenshots. Its own home, data and settings, so
# the real ones are never touched: engines already downloaded are linked in
# and only read, models and their llama.cpp settings are read where they are.
# This real check is exempt from the network-free rule of the unit tests: it runs real
# engines on real models, and the Add a model page searches Hugging Face (read only,
# nothing is added or downloaded; offline, that page shows an error line).
# usage: tools/check-app.sh <wilco binary> <screenshot dir> [model id for Ask]
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2"); TALK=${3:-lfm3-1.7b}; export TALK
REAL_DATA=${XDG_DATA_HOME:-$HOME/.local/share}/wilco; MODELS=$HOME/models
[ -d "$REAL_DATA" ] || REAL_DATA=${XDG_DATA_HOME:-$HOME/.local/share}/super-power-horse # not moved yet
# the models and their settings as the app finds them, read only
PRESET=${XDG_CONFIG_HOME:-$HOME/.config}/llama/models.ini; [ -f "$PRESET" ] && PRESET="\"$PRESET\"" || PRESET=null
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
trap 'command -v sound_stop > /dev/null && sound_stop; for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; rm -rf "$T"' EXIT
trap 'exit 1' INT TERM
# any sound goes to a PipeWire of the check's own with no hardware: the real one is never touched
. "$(dirname "$0")/private-sound.sh"
printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
mkdir -p "$T/config/wilco" "$T/data/wilco/engines" "$T/home" "$T/bin"
printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": %s, "aliases": {"talk": "%s"}, "looks": {"%s": {"name": "Marshal Dee"}}}' \
  $((20000 + $$ % 20000)) "$MODELS" "$PRESET" "$TALK" "$TALK" > "$T/config/wilco/config.json"
for e in "$REAL_DATA"/engines/*/; do [ -d "$e" ] && ln -s "$e" "$T/data/wilco/engines/$(basename "$e")"; done
# words said out loud go into a stand-in player, never into the room
printf '#!/bin/sh\nexit 0\n' > "$T/bin/pw-play"; chmod +x "$T/bin/pw-play"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data" HOME="$T/home" PATH="$T/bin:$PATH"
unset WAYLAND_DISPLAY DISPLAY
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$0/sway.conf" > "$0/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock)
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  fail() { echo "FAIL: $1"; grep -v "^\\[" "$0/wilco.log" | tail -8; exit 1; }
  sheets="$XDG_DATA_HOME/wilco/sheets"
  # one selftest run: the panel does it, reports, and quits
  run() {
    WILCO_SELFTEST="$1" "$2" toggle > "$0/wilco.log" 2>&1 &
    for i in $(seq 900); do [ -n "$(mine wilco)" ] || break; sleep 1; done
    grep -q "selftest: sheet" "$0/wilco.log" || fail "no sheet kept for $1"
    echo "kept: $(echo "$1" | cut -c1-50)"
  }
  "$1" speak -o "$0/said.wav" "We agreed to ship on Friday. Anna takes the notes." 2>/dev/null || fail "no recording to listen to"
  run "draw:a lighthouse on a cliff at dusk, ink and watercolour" "$1"
  run "listen:$0/said.wav" "$1"
  run "speak:Good morning, the kettle is on." "$1"
  run "ask:Give three short tips for sleeping well, as a list." "$1"
  [ "$(ls "$sheets" | wc -l)" = 4 ] || fail "expected 4 sheets, found $(ls "$sheets")"
  for d in "$sheets"/*/; do
    if grep -q "\"kind\": \"listen\"" "$d/sheet.json"; then
      [ "$(ls "$d")" = sheet.json ] || fail "a listen sheet holds more than its words: $(ls "$d")"
    fi
    if grep -q "\"kind\": \"draw\"" "$d/sheet.json"; then
      [ -s "$d/picture.png" ] || fail "the drawn sheet has no picture"
    fi
  done
  ls "$HOME/Pictures/Wilco/"*.png > /dev/null || fail "the picture is not in Pictures too"
  # the full app, opened from the command line while the app runs
  "$1" > "$0/wilco.log" 2>&1 &
  sleep 3
  "$1" open sessions # the full app opens on Today; the walk below starts in the sessions list
  sleep 4
  swaymsg -t get_tree | grep -q "\"app_id\": \"wilco\"\\|\"name\": \"Wilco\"" || fail "no full-app window"
  grim "$2/app-live-ask.png"
  # keys typed into this sway only; the full app starts with the keys in the stack.
  # A new virtual keyboard loses its first key, so each call starts with a spare Shift.
  key() { a="-k Shift_L -s 300"; for k; do a="$a -k $k -s 300"; done; wtype $a; }
  key End; sleep 1
  grim "$2/app-live-picture.png"
  key Tab Tab Tab Tab Return; sleep 1 # the picture: Open, Show in folder, Draw again, Delete
  grim "$2/app-live-delete.png"
  wtype -k Shift_L -s 300 -M shift -k Tab -m shift -s 300 -k Return; sleep 2
  [ "$(ls "$sheets" | wc -l)" = 3 ] || fail "Delete did not delete: $(ls "$sheets")"
  ! grep -lq "\"kind\": \"draw\"" "$sheets"/*/sheet.json || fail "the deleted sheet is still there"
  key Tab Return; sleep 2
  grim "$2/app-live-computer.png"
  # the Library and Add a model, read only: nothing is downloaded or added
  "$1" open models; sleep 3
  grim "$2/app-live-library.png"
  # a blank Library must not pass: a card shows the name this check gave a model (read off the shot)
  if command -v tesseract > /dev/null; then
    tesseract "$2/app-live-library.png" - 2> /dev/null | grep -q "Marshal" || fail "the Library shows no card for the model named Marshal Dee"
  else
    "$1" models | grep -q "$TALK" || fail "the Library has no card for $TALK"
  fi
  "$1" open models/add; sleep 3
  grim "$2/app-live-library-add.png"
  swaymsg -q "[app_id=wilco] kill"; sleep 2
  [ -n "$(mine wilco)" ] || fail "closing the full app stopped Wilco"
  "$1" quit; sleep 3
  [ -z "$(mine wilco)" ] || fail "wilco quit left Wilco running"
  n=$(mine llama-server | wc -l); [ "$n" = 0 ] || fail "$n engines left after Quit"
  echo "PASS: four sheets kept from the panel, listen kept words only, wilco open showed them, Delete deleted, Quit left no engine"
' "$T" "$BIN" "$OUT"
