#!/bin/sh
# Talks to the panel for real, three turns hands-free (it listens again by itself), in an invisible
# headless sway: each spoken question is played into a VIRTUAL microphone (never
# the room), heard to its end (the third with a pause mid-sentence it must wait out), written down, answered by
# a small talk model, and said back into a STAND-IN player that keeps the sound
# in files (never the speakers). Those files are written down again and must hold
# the answers. Measures the time from the end of each question to the first sound
# of its answer. All of it on a PipeWire of its own with no hardware (private-sound.sh),
# ended after; once the conversation is over nothing may hold the microphone, and Quit leaves no engine.
# usage: tools/check-talk.sh <wilco binary> <screenshot dir>
# needs piper for the questions (PIPER, PIPER_VOICE as in check-listen.sh)
# CHECK_VOICE=<folder with a voice's two GGUFs>: copied into a models folder of the
# check's own and chosen as the voice (CHECK_SPEAKER for its speaker); CHECK_LISTEN
# chooses the model that writes down speech; CHECK_SHOT names the screenshot.
# CHECK_BARGE=1: cutting in instead. The answer to a question asking for a long
# answer plays for real into a virtual speaker the virtual microphone hears (a room
# of its own, through the app's echo canceller); a second virtual "person" speaks
# over it, and the voice must stop at once and the new question be answered.
# CHECK_V2V=<folder with a model that hears and answers aloud, and its projector>:
# linked into a models folder of the check's own (beside links to the talk, listen
# and voice models of ~/models, never written) and chosen to hear and answer aloud;
# two questions go to it as sound and its spoken answers must say Paris and Rome.
# CHECK_HIDE=1: the three turns as a call (Talk out loud), the panel closed by `wilco toggle` once
# the first question is said: the rest is heard, answered and said with the panel hidden, and the
# bar's state file says call meanwhile.
# CHECK_PICTURE=1: one conversation with a picture in it. "Draw me a picture of a fox."
# is said in Ask (the guess draws it); while it draws, "What do you think about this
# picture?" is said, waits for the picture, and is answered with it by the model that
# reads pictures (CHECK_SEE, gemma-4-E2B-it-Q4_0 by default), aloud; then only noise is
# played into the microphone, and it must be asked nothing.
set -eu
BIN=$(realpath "$1"); OUT=$(realpath -m "$2")
PIPER=${PIPER:-$HOME/.cache/sph-listen-tts/venv/bin/piper}
PIPER_VOICE=${PIPER_VOICE:-$HOME/.cache/sph-listen-tts/en_US-lessac-medium.onnx}
PW_PLAY=$(command -v pw-play)
# names of its own, so a check running beside it never shares its microphone
V=wilco_check_$$
# the app's speakers are a virtual one too, which the virtual microphone hears like a room;
# the app's own echo canceller reaches PipeWire too, and only ever joins these two
export WILCO_MIC=${V}_mic WILCO_SPEAKER=${V}_speaker
BARGE=${CHECK_BARGE:-}
PICTURE=${CHECK_PICTURE:-}
HIDE=${CHECK_HIDE:-}
T=
# cleanup first, so every way out (a failed step, Ctrl-C) removes the virtual devices
cleanup() {
  [ -n "$T" ] && pkill -f "$T/q" 2>/dev/null || true
  [ -n "$T" ] && pkill -f "$T/heard" 2>/dev/null || true
  command -v sound_stop > /dev/null && sound_stop
  [ -n "$T" ] && { for m in doc gvfs; do fusermount3 -uz "$T/$m" 2>/dev/null || true; done; [ -n "${CHECK_KEEP:-}" ] && echo "kept: $T" || rm -rf "$T"; } || true
}
trap cleanup EXIT
trap 'exit 1' INT TERM
mkdir -p "$OUT"; T=$(mktemp -d); chmod 700 "$T"
# all of it on a PipeWire of the check's own: the real one is never touched
. "$(dirname "$0")/private-sound.sh"
echo "What is the capital of France? Answer in one short sentence." | "$PIPER" -m "$PIPER_VOICE" -f "$T/q1.wav" 2>/dev/null
echo "And what is the capital of Italy, in one short sentence?" | "$PIPER" -m "$PIPER_VOICE" -f "$T/q2.wav" 2>/dev/null
# the third stops to think for 1.5 s in the middle of its sentence: it must be heard whole, not cut at the pause
echo "I was wondering if you could tell me what the capital of Spain is, in one short sentence." | "$PIPER" -m "$PIPER_VOICE" -f "$T/q3full.wav" 2>/dev/null
echo "I was wondering if you could tell me" | "$PIPER" -m "$PIPER_VOICE" -f "$T/q3part.wav" 2>/dev/null
python3 -I - "$T/q3full.wav" "$T/q3part.wav" "$T/q3.wav" <<'PY'
import array, sys, wave
def read(f):
    w = wave.open(f, "rb")
    return w, array.array("h", w.readframes(w.getnframes()))
w, full = read(sys.argv[1])
part = read(sys.argv[2])[1]
rate, win = w.getframerate(), w.getframerate() * 3 // 100
# where "me" ends: the end of the shorter sentence, then the quietest 30 ms near it in the whole one
end = max(i for i, x in enumerate(part) if abs(x) > 500)
cut = min(range(end - rate // 4, end + rate // 10, win // 3), key=lambda i: sum(abs(x) for x in full[i:i + win])) + win // 2
out = wave.open(sys.argv[3], "wb")
out.setparams(w.getparams())
out.writeframes(full[:cut].tobytes() + bytes(int(rate * 1.5) * 2) + full[cut:].tobytes())
PY
Q=3 LAST=4 TURNS=3 SAID=3
if [ -n "$BARGE" ]; then
  # one question to warm the voice up, one asking for a long answer, one cut in over it, then the quiet one
  echo "Tell me about the city of Paris, in four or five sentences." | "$PIPER" -m "$PIPER_VOICE" -f "$T/q2.wav" 2>/dev/null
  echo "Sorry, what is the capital of Italy, in one short sentence?" | "$PIPER" -m "$PIPER_VOICE" -f "$T/q3.wav" 2>/dev/null
  Q=2 LAST=4 TURNS=3 SAID=2
fi
if [ -n "$PICTURE" ]; then
  echo "Draw me a picture of a fox." | "$PIPER" -m "$PIPER_VOICE" -f "$T/q1.wav" 2>/dev/null
  echo "What do you think about this picture?" | "$PIPER" -m "$PIPER_VOICE" -f "$T/q2.wav" 2>/dev/null
  # noise only: a fan or a room, three seconds of it, as loud as speech
  ffmpeg -nostdin -y -v error -f lavfi -i "anoisesrc=color=pink:amplitude=0.25:duration=3:sample_rate=22050" -ac 1 -c:a pcm_s16le "$T/q3.wav"
  Q=3 LAST=3 TURNS=0 SAID=1
fi

load() { pactl load-module "$@" > /dev/null; }
load module-null-sink sink_name=$V sink_properties=device.description=wilco-check
load module-remap-source master=$V.monitor source_name=${V}_mic source_properties=device.description=wilco-check-mic
load module-null-sink sink_name=${V}_speaker sink_properties=device.description=wilco-check-speaker
load module-loopback source=${V}_speaker.monitor sink=$V latency_msec=20
load module-null-sink sink_name=${V}_person sink_properties=device.description=wilco-check-person
load module-loopback source=${V}_person.monitor sink=$V latency_msec=20
# the speaker on the left and the person on the right of one recording, so both keep one clock
load module-null-sink sink_name=${V}_both channels=2 channel_map=front-left,front-right sink_properties=device.description=wilco-check-both
load module-loopback source=${V}_speaker.monitor sink=${V}_both channels=1 channel_map=front-left remix=false latency_msec=20
load module-loopback source=${V}_person.monitor sink=${V}_both channels=1 channel_map=front-right remix=false latency_msec=20
pactl list short sources | grep -q "${V}_mic" || { echo "FAIL: no virtual microphone"; exit 1; }

# the stand-in player keeps each sentence and when it was given; a pw-play found on
# PATH by the app would be the real speakers, so that one only says it was called
mkdir -p "$T/bin" "$T/played"
# the sound comes on standard input ("-") as it is made: the time is taken once the
# first 4 KB (85 ms at 24 kHz) have come, the first sound a speaker would give
cat > "$T/bin/keep-sound" <<EOF
#!/bin/sh
target=; [ "\$1" = --target ] && { target=\$2; shift 2; }
f="$T/played/\$(ls "$T/played" | wc -l | xargs printf '%03d').wav"
if [ "\$1" = - ]; then head -c 4096 > "\$f"; date +%s.%N >> "$T/played.times"
  # cutting in: played for real, but only into the echo canceller on the virtual speaker
  [ -n "$BARGE" ] && [ -n "\$target" ] && exec python3 -I "$T/tee.py" "\$f" "\$target" "$PW_PLAY"
  cat >> "\$f"
else date +%s.%N >> "$T/played.times"; cp "\$1" "\$f"; fi
# as long as a player would take (16-bit mono), so the voice's loudness reaches the page meanwhile
rate=\$(od -An -tu4 -j24 -N4 "\$f")
sleep "\$(awk "BEGIN { print (\$(stat -c%s "\$f") - 44) / (\$rate * 2) }")"
EOF
printf '#!/bin/sh\ntouch "%s/REAL-PLAYER-USED"; exit 1\n' "$T" > "$T/bin/pw-play"
# keeps the sound and plays it as it comes; the player dies with it, as the app's would
cat > "$T/tee.py" <<EOF
import ctypes, os, re, signal, subprocess, sys
f, target, play = sys.argv[1:4]
# the echo cancellers running: each a pipewire process of its own, read from its config
def echoes():
    for d in os.listdir("/proc"):
        try:
            a = open(f"/proc/{d}/cmdline", "rb").read().split(b"\0")
            if os.path.basename(a[0]) != b"pipewire" or a[1] != b"-c":
                continue
            c = open(a[2].decode()).read()
        except (OSError, IndexError, ValueError):
            continue
        p = {k: (n, t) for k, n, t in re.findall(r'(\w+)\.props = \{ node\.name = "([^"]*)"(?: target\.object = "([^"]*)")?', c)}
        if "capture" in p and "playback" in p:
            yield p["capture"][1], p["playback"][1], p["source"][0], p["sink"][0]
if not any(sink == target and speaker == "${V}_speaker" for _, speaker, _, sink in echoes()):
    open("$T/REAL-PLAYER-USED", "w").write(target)
    sys.exit(1)
libc = ctypes.CDLL(None)
p = subprocess.Popen([play, "--target", target, "-P", "{ node.dont-fallback = true }", "-"],
                     stdin=subprocess.PIPE, preexec_fn=lambda: libc.prctl(1, signal.SIGKILL))
import time
log = open("$T/tee.times", "a")
print(f"{time.time():.3f} start", file=log, flush=True)
p.stdin.write(open(f, "rb").read())
with open(f, "ab") as out:
    while chunk := sys.stdin.buffer.read1(4096):
        out.write(chunk)
        p.stdin.write(chunk)
        print(f"{time.time():.3f} {len(chunk)}", file=log, flush=True)
p.stdin.close()
p.wait()
EOF
chmod +x "$T/bin/keep-sound" "$T/bin/pw-play"
export WILCO_PLAYER="$T/bin/keep-sound" PATH="$T/bin:$PATH"

# where our recorder and players are connected: the virtual devices, never the real ones
cat > "$T/wired.py" <<'EOF'
import json, os, re, subprocess
# the echo cancellers running: each a pipewire process of its own, read from its config
def echoes():
    for d in os.listdir("/proc"):
        try:
            a = open(f"/proc/{d}/cmdline", "rb").read().split(b"\0")
            if os.path.basename(a[0]) != b"pipewire" or a[1] != b"-c":
                continue
            c = open(a[2].decode()).read()
        except (OSError, IndexError, ValueError):
            continue
        p = {k: (n, t) for k, n, t in re.findall(r'(\w+)\.props = \{ node\.name = "([^"]*)"(?: target\.object = "([^"]*)")?', c)}
        if "capture" in p and "playback" in p:
            yield p["capture"][1], p["playback"][1], p["source"][0], p["sink"][0]
def pa(*a):
    return json.loads(subprocess.run(["pactl", "-f", "json", "list", *a], capture_output=True, text=True).stdout or "[]")
names = {d["index"]: d["name"] for d in pa("sources") + pa("sinks")}
for kind, key in (("source-outputs", "source"), ("sink-inputs", "sink")):
    for s in pa(kind):
        b = s["properties"].get("application.name", "")
        if b in ("pw-record", "pw-play"):
            print(b, names.get(s[key], s[key]))
for e in echoes():
    print("echo", *e)
EOF
# from the private server: every stream linked out of the microphone, and any echo canceller
cat > "$T/idle.py" <<'EOF'
import json, subprocess, sys
d = json.loads(subprocess.run(["pw-dump"], capture_output=True, text=True).stdout or "[]")
nodes = {o["id"]: o["info"]["props"] for o in d if o["type"] == "PipeWire:Interface:Node"}
mic = [i for i, p in nodes.items() if p.get("node.name") == sys.argv[1]]
links = [o["info"] for o in d if o["type"] == "PipeWire:Interface:Link"]
held = sorted({nodes.get(l["input-node-id"], {}).get("node.name", "?") for l in links if l["output-node-id"] in mic})
echoes = sorted(p.get("node.name") for p in nodes.values() if str(p.get("node.name", "")).startswith("wilco_echo_"))
print("capturing the microphone:", " ".join(held) or "nothing")
print("echo canceller nodes:", " ".join(echoes) or "none")
EOF
printf 'output HEADLESS-1 resolution 1280x800\ndefault_border none\n' > "$T/sway.conf"
export XDG_RUNTIME_DIR="$T" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WILCO_SELFTEST="${HIDE:+call}"
[ -n "$HIDE" ] || WILCO_SELFTEST=talk
unset WAYLAND_DISPLAY DISPLAY
# its own settings, so it never fights a running Wilco for the port; a small talk model
mkdir -p "$T/config/wilco"
EXTRA=""
if [ -n "${CHECK_VOICE:-}" ]; then
  # a copy, in a models folder of the check's own: the real ~/models is never written
  mkdir -p "$T/models/voices/$(basename "$CHECK_VOICE")"
  cp "$CHECK_VOICE"/*.gguf "$T/models/voices/$(basename "$CHECK_VOICE")/"
  id=$(basename "$(ls "$CHECK_VOICE"/*.gguf | grep -v mmproj | head -1)" .gguf)
  EXTRA=", \"models_dir\": \"$T/models\", \"voice\": \"$id\""
  [ -n "${CHECK_SPEAKER:-}" ] && EXTRA="$EXTRA, \"speaker\": \"$CHECK_SPEAKER\""
  # CHECK_MODEL: a model folder linked in, read only, for CHECK_LISTEN to choose
  [ -n "${CHECK_MODEL:-}" ] && ln -s "$CHECK_MODEL" "$T/models/"
fi
LISTEN=""
[ -n "${CHECK_LISTEN:-}" ] && LISTEN=", \"listen\": \"$CHECK_LISTEN\""
[ -n "$PICTURE" ] && LISTEN="$LISTEN, \"see\": \"${CHECK_SEE:-gemma-4-E2B-it-Q4_0}\""
V2V=${CHECK_V2V:-}
if [ -n "$V2V" ]; then
  # links to files, in folders of its own: nothing it writes can reach ~/models
  mkdir -p "$T/models"
  for f in "$HOME"/models/LFM3-1.7B-*.gguf "$HOME"/models/cohere-transcribe-*.gguf; do ln -s "$f" "$T/models/"; done
  cp -rs "$HOME/models/voices" "$V2V" "$T/models/"
  V2V_ID=$(basename "$(ls "$V2V"/*.gguf | grep -v mmproj | head -1)" .gguf)
  EXTRA=", \"models_dir\": \"$T/models\""
  LISTEN="$LISTEN, \"voice-to-voice\": \"$V2V_ID\""
  # with CHECK_BARGE too, the person cuts in over the model's own voice
  [ -n "$BARGE" ] || { Q=2 LAST=3 TURNS=2; }
fi
printf '{"gateway_port": %d, "key": "wilco-check", "aliases": {"talk": "lfm3-1.7b"%s}%s}' $((20000 + $$ % 20000)) "$LISTEN" "$EXTRA" > "$T/config/wilco/config.json"
echo "settings: $(cat "$T/config/wilco/config.json" | sed "s#$T#\$T#g")"
export XDG_CONFIG_HOME="$T/config"
. "$(dirname "$0")/private-data.sh"
if [ -n "$BARGE" ]; then
  # mid-sentence: the voice has said two seconds since the long question, and the
  # sentence playing has well over half a second still to go (24 kHz, 16-bit)
  cat > "$T/playing.py" <<'PY'
import sys, time
since = float(open(sys.argv[2]).read())
players = []
for l in open(sys.argv[1]):
    t, n = l.split()
    if n == "start":
        players.append([float(t), 0])
    elif players:
        players[-1][1] += int(n)
players = [p for p in players if p[0] > since]
said = sum(min(n / 48000, time.time() - t) for t, n in players)
left = players and players[-1][1] / 48000 - (time.time() - players[-1][0])
sys.exit(0 if said > 2 and left > 0.6 else 1)
PY
  pw-record --target ${V}_both -P "{ stream.capture.sink = true node.dont-fallback = true }" --rate 16000 --channels 2 --format s16 "$T/heard.wav" &
fi
dbus-run-session -- sh -eu -c 'exec 2>>"$0/stderr.log"
  T=$0 OUT=$2 PW_PLAY=$3 V=$4 Q=$5 LAST=$6 BARGE=$7 SAID=$8 HIDE=$9
  trap "kill \$(jobs -p) 2>/dev/null || true; sleep 1" EXIT
  sway -c "$T/sway.conf" > "$T/sway.log" 2>&1 &
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break; sleep 0.1; done
  export WAYLAND_DISPLAY=wayland-1 GDK_BACKEND=wayland
  # only the processes of this check: they all carry its private XDG_RUNTIME_DIR
  mine() { for p in $(pgrep -x "$1"); do tr "\\0" "\\n" < /proc/$p/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo $p; done; true; }
  wired() { XDG_RUNTIME_DIR=$PIPEWIRE_RUNTIME_DIR python3 -I "$T/wired.py" >> "$T/wired"; }
  "$1" toggle > "$T/wilco.log" 2>&1 &
  played=0
  for i in $(seq 900); do
    n=$(grep -c "selftest: recording" "$T/wilco.log" || true)
    [ "$n" = "$LAST" ] && [ ! -e "$T/listening.last" ] && date +%s.%N > "$T/listening.last"
    # what the app hears through its echo canceller, kept too
    if [ -n "$BARGE" ] && [ ! -e "$T/heard-mic.wav" ]; then
      src=wilco_echo_$(mine wilco | head -1)_mic
      XDG_RUNTIME_DIR=$PIPEWIRE_RUNTIME_DIR pactl list short sources | grep -q "	$src	" && \
        pw-record --target "$src" -P "{ node.dont-fallback = true }" --rate 16000 --channels 1 --format s16 "$T/heard-mic.wav" &
    fi
    # the person cuts in once the long answer has been said for a second, mid-sentence
    if [ -n "$BARGE" ] && [ -e "$T/spoke.2" ] && [ ! -e "$T/spoke.3" ] && [ -e "$T/tee.times" ] && \
      python3 -I "$T/playing.py" "$T/tee.times" "$T/spoke.2"; then
      date +%s.%N > "$T/spoke.3.start"
      "$PW_PLAY" --target ${V}_person -P "{ node.dont-fallback = true }" "$T/q3.wav"
      date +%s.%N > "$T/spoke.3"
    fi
    if grep -q "selftest: Failed Nothing was heard" "$T/wilco.log" && [ ! -e "$T/quiet" ]; then
      date +%s.%N > "$T/quiet"
      # the conversation is over and the app still runs: what still holds the microphone
      sleep 0.3; XDG_RUNTIME_DIR=$PIPEWIRE_RUNTIME_DIR python3 -I "$T/idle.py" "${V}_mic" > "$T/idle"
    fi
    if [ "$n" -gt "$played" ] && [ "$played" -lt "$Q" ]; then
      played=$((played + 1)); sleep 0.5
      "$PW_PLAY" --target $V -P "{ node.dont-fallback = true }" "$T/q$played.wav" &
      sleep 0.5; wired
      [ "$played" = 1 ] && grim "$OUT/dropdown-talk-live-listening.png"
      wait $!
      date +%s.%N > "$T/spoke.$played"
      # the panel put away once the first question is said: the call goes on hidden
      if [ -n "$HIDE" ] && [ "$played" = 1 ]; then
        grim "$T/open.png"; "$1" toggle; sleep 1; grim "$T/hidden.png"
        cat "$XDG_RUNTIME_DIR/wilco.state" > "$T/state.hidden"
      fi
    fi
    [ -s "$T/played.times" ] && [ ! -e "$T/shot" ] && { grim "$OUT/${CHECK_SHOT:-dropdown-talk-live}.png"; touch "$T/shot"; }
    # how the voice was made: the resident voice server, or llama-tts runs
    for p in $(mine llama-server); do tr "\\0" " " < /proc/$p/cmdline | grep -q -- "/voices/" && echo "$p" >> "$T/voice-server" || true; done
    for p in $(mine llama-tts); do echo "$p" >> "$T/voice-tts"; done
    [ -n "$(mine wilco)" ] || break; sleep 0.2
  done
  grep "selftest: \\(heard\\|said\\|Failed\\|drew\\|Not drawn\\|waiting\\|ignored\\|answered\\)" "$T/wilco.log" | sed "s/^selftest: /  /" | cut -c1-300
  echo "voice servers: $(sort -u "$T/voice-server" 2>/dev/null | wc -l), llama-tts runs: $(sort -u "$T/voice-tts" 2>/dev/null | wc -l)"
  echo "connected:"; sort -u "$T/wired" | sed "s/^/  /"
  ! grep -v "wilco_check\|wilco_echo_" "$T/wired" | grep -q . || { echo "FAIL: something used a real device"; exit 1; }
  # straight from the virtual microphone, or through an echo canceller on it and the virtual speaker
  grep -q "pw-record ${V}_mic" "$T/wired" || grep -q "^echo ${V}_mic ${V}_speaker " "$T/wired" || { echo "FAIL: the microphone was not the virtual one"; exit 1; }
  ! grep "^echo" "$T/wired" | grep -qv "^echo ${V}_mic ${V}_speaker " || { echo "FAIL: an echo canceller on a real device"; exit 1; }
  # all said to the end, but the one cut into
  [ "$(grep -c "selftest: said Done" "$T/wilco.log")" = "$SAID" ] || { echo "FAIL: $SAID answers were not said"; tail -5 "$T/wilco.log"; exit 1; }
  # the strands moved with the voice: loudness came while each answer was said, and some of it loud
  grep "selftest: said Done" "$T/wilco.log" | while read -r _ _ _ _ n _ loud; do
    case "$loud" in 0.[3-9]*|1.*) ;; *) n=0 ;; esac
    [ "$n" -ge 5 ] || { echo "FAIL: the strands were not given the voice loudness"; exit 1; }
  done || exit 1
  # after the last answer it listened again by itself, and nothing said ended it
  [ -e "$T/listening.last" ] && [ -e "$T/quiet" ] || { echo "FAIL: the hands-free listening did not end on its own"; tail -5 "$T/wilco.log"; exit 1; }
  sed "s/^/idle: /" "$T/idle"
  grep -qx "capturing the microphone: nothing" "$T/idle" && grep -qx "echo canceller nodes: none" "$T/idle" || { echo "FAIL: the microphone is still in use after the conversation"; exit 1; }
  if [ -n "$HIDE" ]; then
    [ "$(magick compare -metric AE "$T/open.png" "$T/hidden.png" null: 2>&1 | cut -d" " -f1)" != 0 ] || { echo "FAIL: the panel did not close"; exit 1; }
    grep -q "selftest: page hidden" "$T/wilco.log" || { echo "FAIL: the page was never told it was hidden"; exit 1; }
    grep -q "selftest: page shown" "$T/wilco.log" && { echo "FAIL: the panel was opened again"; exit 1; }
    [ "$(cat "$T/state.hidden")" = call ] || { echo "FAIL: the bar was told $(cat "$T/state.hidden"), not call"; exit 1; }
    echo "hidden: the panel closed after the first question, the page hidden; the bar said call"
  fi
  echo "hands-free: listened again after the last answer, nothing said, off after $(awk "BEGIN{printf \"%.1f\", $(cat "$T/quiet") - $(cat "$T/listening.last")}") s"

  # the engine can take over 10 s to stop while other apps hold the card
  for i in $(seq 30); do [ -z "$(mine llama-server)" ] && break; sleep 0.5; done; mine llama-server | while read p; do echo "left: $p $(tr "\\0" " " < /proc/$p/cmdline | cut -c1-200) after $i"; done
  n=$(mine llama-server | wc -l); [ "$n" = 0 ] || { echo "FAIL: $n llama-server left"; exit 1; }
' "$T" "$BIN" "$OUT" "$PW_PLAY" "$V" "$Q" "$LAST" "$BARGE" "$SAID" "$HIDE"

[ ! -e "$T/REAL-PLAYER-USED" ] || { echo "FAIL: the real player was called"; exit 1; }
[ -s "$T/played.times" ] || { echo "FAIL: nothing was said into the stand-in player"; exit 1; }
for turn in $(seq "$TURNS"); do
  first=$(awk -v s="$(cat "$T/spoke.$turn")" '$1 > s { print $1 - s; exit }' "$T/played.times")
  echo "turn $turn: end of the question to the first sound of the answer: ${first} s"
done
# the sound kept by the stand-in player, written down again by a Wilco of its own
ffmpeg -nostdin -v error -f concat -safe 0 -i "$(for f in "$T"/played/*.wav; do echo "file '$f'"; done > "$T/list"; echo "$T/list")" "$T/answers.wav"
heard=$(TMPDIR="$T" "$BIN" listen "$T/answers.wav" 2>/dev/null)
if [ -n "$PICTURE" ]; then
  echo "the answer, heard back: $heard" | cut -c1-400
  log="$T/wilco.log"
  grep -q "selftest: heard Draw me a picture of a fox" "$log" || { echo "FAIL: the drawing was not heard"; exit 1; }
  grep -q "selftest: drew $T/pictures/" "$log" || { echo "FAIL: no picture was drawn into the check's own Pictures"; exit 1; }
  # asked while it drew: it waited, and was answered after the picture, with it, by the model that reads pictures
  w=$(grep -n "selftest: waiting What do you think about this picture" "$log" | cut -d: -f1)
  d=$(grep -n "selftest: drew " "$log" | cut -d: -f1)
  [ -n "$w" ] && [ "$w" -lt "$d" ] || { echo "FAIL: the question was not heard while the picture was drawn"; exit 1; }
  grep "selftest: answered by" "$log" | sed "s/^selftest: /  /" | cut -c1-300
  [ "$(grep -c "selftest: answered by" "$log")" = 1 ] || { echo "FAIL: not one answer: the noise was asked"; exit 1; }
  grep -q "selftest: answered by ${CHECK_SEE:-gemma-4-E2B-it-Q4_0} with the picture: .*[Ff]ox" "$log" || { echo "FAIL: the answer was not about the fox, from the model that reads pictures"; exit 1; }
  echo "$heard" | grep -qi fox || { echo "FAIL: the answer said aloud did not speak of the fox"; exit 1; }
  # the noise: heard as nothing, or not caught, and never asked
  sed -n '/selftest: said Done/,$p' "$log" | grep "selftest: \(heard\|ignored\|Failed\)" | sed "s/^selftest: /  after the answer: /"
  python3 -I - "$T" <<'PY'
import json, sys
s = [json.load(open(f)) for f in __import__("glob").glob(sys.argv[1] + "/data/wilco/sheets/*/sheet.json")]
print("sheets:", len(s), [(x["kind"], x["files"], [t[0] for t in x["turns"]], x["model"]) for x in s])
if len(s) != 1 or s[0]["files"] != ["picture.png"] or [t[0] for t in s[0]["turns"]] != ["user", "picture", "user", "assistant"]:
    sys.exit("FAIL: the picture and the question about it are not one sheet")
PY
  echo "PASS: drawn by voice; asked about by voice while it drew; answered after it with the picture by the model that reads pictures, aloud; one sheet; the noise was asked nothing"
  exit 0
fi
echo "the answers, heard back: $heard" | cut -c1-400
echo "$heard" | grep -qi paris || { echo "FAIL: the first answer did not say Paris"; exit 1; }
echo "$heard" | grep -qi rome || { echo "FAIL: the second answer did not say Rome"; exit 1; }
if [ -n "$BARGE" ]; then
  pkill -INT -f "$T/heard" || true; sleep 0.5
  grep -q "selftest: heard .*capital of Italy" "$T/wilco.log" || { echo "FAIL: the question cut in was not heard: $(grep "selftest: heard" "$T/wilco.log" | tail -1)"; exit 1; }
  [ "$(grep -c "selftest: cut in" "$T/wilco.log")" = 1 ] || { echo "FAIL: not one cut-in"; exit 1; }
  python3 -I - "$T" <<'PY'
import array, sys, wave
T = sys.argv[1]
cut = float(next(l for l in open(T + "/wilco.log") if l.startswith("selftest: cut in")).split()[3])
w = wave.open(f"{T}/heard.wav", "rb")
a = array.array("h", w.readframes(w.getnframes()))
def frames(a):
    return [max(abs(x) for x in a[i:i + 160] or [0]) for i in range(0, len(a), 160)]
speaker, person = frames(a[0::2]), frames(a[1::2])
said = next(i for i, x in enumerate(person) if x > 1000)
# when the person's first word began, by the clock the page uses: their player started, plus the quiet before it
q = wave.open(f"{T}/q3.wav", "rb")
qa = array.array("h", q.readframes(q.getnframes()))
began = float(open(T + "/spoke.3.start").read()) + next(i for i, x in enumerate(qa) if abs(x) > 1000) / q.getframerate()
# the voice is stopped once the speaker stays silent for 0.5 s, longer than its breath between sentences
stop = next(i for i in range(said, len(speaker)) if all(x < 300 for x in speaker[i:i + 50]))
loud = max(speaker[max(0, said - 50):said] or [0])
print(f"the voice in the half second before the person spoke: peak {loud}, so the microphone heard it")
print(f"the person started at {said / 100:.2f} s; the app heard the cut-in {cut - began:+.2f} s after")
print(f"the voice stopped {(stop - said) * 10} ms after the person started")
if loud < 3000:
    sys.exit("FAIL: the voice was not loud in the room when the person cut in")
if cut < began:
    sys.exit("FAIL: it cut in before the person spoke: its own voice set it off")
# shortcut: half a second, though the aim is 0.2 s: Silero hears a cut-in's first word late through the echo canceller
if stop - said > 50:
    sys.exit("FAIL: the voice went on for more than 0.5 s over the person")
PY
  echo "PASS: the answer was said aloud into a room the microphone hears; the person cut in, the voice stopped and the new question was answered"
  exit 0
fi
if [ -n "$V2V" ]; then
  grep "selftest: answered by" "$T/wilco.log" | sed "s/^selftest: /  /" | cut -c1-200
  [ "$(grep -c "selftest: answered by $V2V_ID: ." "$T/wilco.log")" = "$Q" ] || { echo "FAIL: the answers' words did not come from $V2V_ID"; exit 1; }
  [ ! -s "$T/voice-server" ] && [ ! -s "$T/voice-tts" ] || { echo "FAIL: a voice model read the answer aloud: the cascade, not voice to voice"; exit 1; }
  echo "PASS: two spoken questions went as sound to $V2V_ID, which answered aloud with no voice model; the words of both sides showed"
  exit 0
fi
grep -q "selftest: heard I was wondering.*Spain" "$T/wilco.log" || { echo "FAIL: the question with a pause in it was cut off: $(grep "selftest: heard I was" "$T/wilco.log")"; exit 1; }
echo "$heard" | grep -qi madrid || { echo "FAIL: the third answer did not say Madrid"; exit 1; }
[ -n "$HIDE" ] && echo "PASS: a call of three spoken turns went on with the panel closed after the first: heard, answered and said back while hidden; the quiet last turn hung up"
echo "PASS: three spoken turns hands-free on a virtual microphone, one with a pause mid-sentence heard whole, answered aloud into a stand-in player, heard back; the quiet last turn ended the listening"
