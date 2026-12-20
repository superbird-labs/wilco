#!/bin/sh
# Browse end to end, with no model, no network and never on the real desktop: the whole run is
# inside bwrap --unshare-net (loopback only), Wilco runs in an invisible headless sway of its own
# with its own data, settings, sound and home (so its own Downloads), and a scripted stand-in engine
# (tools/fake-engine.py, FAKE_PLAY=browse) in place of llama-server. Two fixture sites,
# linia.test and other.test, are served on loopback and reach the crew's browser only through
# the fence's test name map (WILCO_BROWSE_TEST_NAMES, read only by a debug build).
# The panel switches Browse to Ask for risky and runs /browse: Invoices is clicked unasked, Search
# is typed into, Send gets the always card (Enter must not answer it; a click does), the link to
# other.test gets its card and a no, the download gets a yes and lands in Downloads/Wilco, the card
# field is refused (a password field would make the page a sign-in wall, which pauses the job),
# and Stop ends the slow answer. Then an outside app, through `wilco browse … --as Check`: its open
# is let go, its click on @1 is answered no. Last, Wilco is killed outright (SIGKILL): the desk,
# the crew's Chromium and its profile folder must all go.
# usage: [SHOTS=<folder>] tools/check-browse-app.sh <wilco binary, a debug build>
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1:-}" != inside ]; then
  BIN=$(realpath "$1")
  [ -n "${SHOTS:-}" ] && { mkdir -p "$SHOTS"; SHOTS=$(realpath "$SHOTS"); export SHOTS; }
  T=$(mktemp -d); chmod 700 "$T"
  sweep() { for p in $(pgrep -u "$(id -u)"); do
    { grep -qzE "^XDG_RUNTIME_DIR=$T(/|\$)" /proc/$p/environ 2>/dev/null || grep -qzF "$T/" /proc/$p/cmdline 2>/dev/null; } \
      && kill "$p" 2>/dev/null; done; true; }
  trap 'command -v sound_stop > /dev/null && sound_stop; sweep; for m in doc gvfs wilco/desk/doc wilco/desk/gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; [ -z "${KEEP:-}" ] && rm -rf "$T" || echo "logs in $T"' EXIT
  trap 'exit 1' INT TERM
  . "$ROOT/tools/private-sound.sh"
  mkdir -p "$T/config/wilco" "$T/files" "$T/models"
  : > "$T/files/qwen.gguf"; : > "$T/files/mmproj.gguf"
  printf '[qwen3.6-35b-a3b]\nmodel = %s\nmmproj = %s\n' "$T/files/qwen.gguf" "$T/files/mmproj.gguf" > "$T/models.ini"
  PORT=$((20000 + $$ % 20000))
  printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": "%s", "aliases": {"work": "qwen3.6-35b-a3b"}}' \
    "$PORT" "$T/models" "$T/models.ini" > "$T/config/wilco/config.json"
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
  # the two sites; the Search box tells its server what was typed, Send posts the message
  S="$T/sites"; mkdir -p "$S/linia.test" "$S/other.test"
  printf '<!doctype html><meta charset="utf-8"><title>Linia</title><h1>Linia</h1><p><a href="/invoices.html">Invoices</a></p>\n' > "$S/linia.test/index.html"
  printf '<!doctype html><meta charset="utf-8"><title>Invoices</title><h1>Invoices</h1>
<input type="search" aria-label="Search" oninput="fetch(\047/search?q=\047 + encodeURIComponent(this.value))">
<p><a href="/messages.html">Messages</a></p>\n' > "$S/linia.test/invoices.html"
  tail='<p><a href="http://other.test/">Other site</a></p><p><a href="/invoice.txt" download="invoice-2026-11.txt">Invoice file</a></p>
<label>Card number <input name="card" autocomplete="cc-number"></label>'
  printf '<!doctype html><meta charset="utf-8"><title>Messages</title><h1>Ana</h1>
<form method="post" action="/send"><label>Message <textarea name="message">Friday at 10 works for me.</textarea></label><button>Send</button></form>
%s\n' "$tail" > "$S/linia.test/messages.html"
  printf '<!doctype html><meta charset="utf-8"><title>Sent</title><h1>Sent</h1>\n%s\n' "$tail" > "$S/linia.test/sent.html"
  printf 'November: 42 EUR\n' > "$S/linia.test/invoice.txt"
  printf '<!doctype html><meta charset="utf-8"><title>Other</title><h1>Other</h1>\n' > "$S/other.test/index.html"
  cat > "$T/serve.py" <<'PY'
# One fixture site on loopback: files from its folder, POST /send answered with sent.html;
# every request written to its log.
import sys
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
root, port, log = sys.argv[1], int(sys.argv[2]), open(sys.argv[3], "a", buffering=1)
class Site(SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=root, **k)
    def log_message(self, *a):
        pass
    def do_GET(self):
        log.write("GET %s\n" % self.path)
        if self.path.startswith("/search"):
            self.send_response(204)
            self.end_headers()
            return
        super().do_GET()
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
        log.write("POST %s %s\n" % (self.path, body))
        self.send_response(303)
        self.send_header("Location", "/sent.html")
        self.send_header("Content-Length", "0")
        self.end_headers()
ThreadingHTTPServer(("127.0.0.1", port), Site).serve_forever()
PY
  printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
  export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
  export XDG_CACHE_HOME="$T/cache" FAKE_PLAY=browse WILCO_BROWSE_TEST_NAMES="$T/names"
  export WILCO_SELFTEST="browse:Find the November invoice on linia.test"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK CHROMIUM_USER_FLAGS
  # after private-data.sh and private-sound.sh, which find the real engines and sound through HOME
  export HOME="$T/home"; mkdir -m 700 "$HOME"
  # loopback only for everything below; verdicts on fd 3
  bwrap --dev-bind / / --unshare-net --die-with-parent -- \
    dbus-run-session -- sh "$0" inside "$T" "$BIN" "$PORT" 3>&1 >> "$T/stdout.log" 2>> "$T/stderr.log"
  exit $?
fi

T=$2; BIN=$3; PORT=$4; bad=0
[ -n "$T" ] && [ "${XDG_RUNTIME_DIR:-}" = "$T" ] || { echo "FAIL: the real runtime folder leaked in" >&3; exit 1; }
[ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}${WAYLAND_DISPLAY:-}${SWAYSOCK:-}" ] || { echo "FAIL: the real desktop leaked in" >&3; exit 1; }
[ "$HOME" = "$T/home" ] || { echo "FAIL: the real home leaked in" >&3; exit 1; }
exec 2>> "$T/stderr.log"
ok() { echo "PASS: $*" >&3; }
no() { echo "FAIL: $*" >&3; bad=1; }
wait_for() { n=$1; shift; for _ in $(seq "$n"); do "$@" && return 0; sleep 0.02; done; return 1; }
said() { grep -q "^selftest: $1" "$T/wilco.log"; }
mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
trap 'kill $(jobs -p) 2>/dev/null || true; sleep 0.5' EXIT
# no way out but loopback
python3 -I -c 'import socket; socket.create_connection(("1.1.1.1", 80), 2)' 2>/dev/null \
  && no "the network is reachable from inside the check" || ok "only loopback inside the check"

python3 -I "$T/serve.py" "$T/sites/linia.test" $((PORT + 1)) "$T/linia.log" &
python3 -I "$T/serve.py" "$T/sites/other.test" $((PORT + 2)) "$T/other.log" &
printf 'linia.test 127.0.0.1:%d\nother.test 127.0.0.1:%d\n' $((PORT + 1)) $((PORT + 2)) > "$T/names"
sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
wait_for 250 test -S "$T/wayland-1" || { echo "FAIL: the desk never came up" >&3; exit 1; }
export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
"$BIN" toggle > "$T/wilco.log" 2>&1 &
# pictures of the moments that need the person, from the check's own sway, when SHOTS names a folder
shot() { wait_for 9000 said "$1" && sleep "$3" && grim "$SHOTS/$2.png"; }
if [ -n "${SHOTS:-}" ]; then
  shot "Enter left the always card asking: This sends" always-card 0.1 &
  shot "no The page wants to go to other.test" new-site-card 0 &
  shot "approve Save invoice" download-card 0 &
  shot "outside card in sight" outside-card 0.3 &
fi

wait_for 3000 said "mode Ask for risky" && ok "the tray's switch is on Ask for risky" \
  || { no "the switch never went to Ask for risky"; grep "selftest:\|rror" "$T/wilco.log" | tail -5 >&3; exit 1; }
wait_for 9000 said stop || no "the job never got to Stop"
t0=$(date +%s%N)
wait_for 250 said ended || true
t1=$(date +%s%N)
ms=$(( (t1 - t0) / 1000000 ))
grep "^selftest: \(approve\|no \|failed\|stop\|ended\|Enter\)" "$T/wilco.log" | sed "s/^/  /" >&3

grep -q "^GET /invoices.html" "$T/linia.log" && ! grep -q "^selftest: approve.*Invoices" "$T/wilco.log" \
  && ok "Invoices was clicked unasked in Ask for risky" || no "Invoices was not clicked unasked"
grep -q "^GET /search?q=november" "$T/linia.log" && ok "november was typed into Search" || no "Search did not get the words"
grep -q "^selftest: Enter left the always card asking" "$T/wilco.log" && ok "Enter did not answer the always card" \
  || no "Enter answered the always card, or it never came"
grep -q "^POST /send message=Friday" "$T/linia.log" && ok "Send went with its click (the always card's own yes)" \
  || no "the message was not sent"
grep -q "^selftest: no .*other\.test" "$T/wilco.log" && [ ! -s "$T/other.log" ] \
  && ok "the link to other.test asked, was answered no, and other.test heard nothing" \
  || no "other.test: no card, or it was reached ($(head -1 "$T/other.log" 2>/dev/null))"
# into the job's own folder under Downloads/Wilco, in the check's own home
got=$(cat "$HOME/Downloads/Wilco/"*" Find the November invoice on linia.test/invoice-2026-11.txt" 2>/dev/null || true)
[ "$got" = "November: 42 EUR" ] && grep -q "^selftest: approve Save invoice-2026-11.txt" "$T/wilco.log" \
  && ok "the download asked, and landed in the job's folder in Downloads/Wilco" || no "the download did not land ($(find "$HOME/Downloads" 2>/dev/null | tr '\n' ' '))"
grep -q "^selftest: failed Sign-in fields are yours" "$T/wilco.log" && ok "typing into the card field was refused" \
  || no "the card field was not refused"
said ended && [ "$ms" -le 1000 ] && ok "Stop ended the job in $ms ms" || no "Stop did not end the job within 1 s ($ms ms)"

# an outside app through the gateway: its open is let go by the panel, its click answered no
cli() { "$BIN" browse "$@" --as Check > "$T/cli.out" 2> "$T/cli.err"; }
cli open http://linia.test/ && said "outside card in sight" && ok "wilco browse open --as Check: its card was in sight and the panel let it go" \
  || no "open --as Check: $(cat "$T/cli.err")"
cli snapshot && grep -q 'link "Invoices" \[ref=' "$T/cli.out" \
  && ok "wilco browse snapshot --as Check read the page" || no "snapshot --as Check: $(cat "$T/cli.out" "$T/cli.err" | head -3)"
if cli click @1; then no "click @1 --as Check went through"; else
  grep -q "^selftest: no Check wants to click" "$T/wilco.log" && grep -qx "The person said no." "$T/cli.err" \
    && ok "click @1 --as Check: the card said Check wants to click, and the no reached the caller" \
    || no "click @1 --as Check: $(cat "$T/cli.err"); $(grep "^selftest: .*Check" "$T/wilco.log" | tail -2)"
fi
grep "^selftest: .*Check" "$T/wilco.log" | sed "s/^/  /" >&3

# killed outright, as a crash would: the desk, Chromium and its profile go with it
D="$T/wilco/desk"
profile=$(ls -d "$D"/browse-* 2>/dev/null | head -1)
on_desk() { for p in $(pgrep -u "$(id -u)"); do { grep -qzE "^XDG_RUNTIME_DIR=$D\$" /proc/$p/environ 2>/dev/null \
  || grep -qzF "$D/" /proc/$p/cmdline 2>/dev/null; } && echo "$p"; done; true; }
[ -n "$profile" ] && [ -n "$(on_desk)" ] || no "no crew's browser profile ($profile) or desk before the kill"
kill -9 $(mine wilco) 2>/dev/null || true
for _ in $(seq 40); do [ -z "$(on_desk)" ] && [ ! -e "$profile" ] && break; sleep 0.25; done
left=$(for p in $(on_desk); do cat /proc/$p/comm 2>/dev/null; done; true)
[ -z "$(mine wilco)" ] && [ -z "$left" ] && ok "killed outright, Wilco took the desk and the crew's Chromium with it" \
  || no "still running after Wilco was killed: $(echo $left)"
[ -n "$profile" ] && [ ! -e "$profile" ] && ok "the browser's profile folder is gone" || no "the profile folder stayed: $profile"
[ "$bad" = 0 ] || { echo "the end of Wilco's log:"; grep -v "^\\[" "$T/wilco.log" | tail -12; } >&3
exit $bad
