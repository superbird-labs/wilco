#!/bin/sh
# Speaks a minute of known English with piper, puts it in a video, and has
# `wilco listen` write it down: the words must come back, in several pieces,
# with no pieces left on disk and no engine left running.
# usage: tools/check-listen.sh <wilco binary>
# needs ffmpeg and piper (PIPER, PIPER_VOICE: the piper program and an .onnx voice)
set -eu
BIN=$(realpath "$1")
PIPER=${PIPER:-$HOME/.cache/sph-listen-tts/venv/bin/piper}
PIPER_VOICE=${PIPER_VOICE:-$HOME/.cache/sph-listen-tts/en_US-lessac-medium.onnx}
T=$(mktemp -d); chmod 700 "$T"; trap 'rm -rf "$T"' EXIT
# its own settings, so it starts its own engine and never uses a running Wilco
mkdir -p "$T/config/wilco" "$T/tmp"
printf '{"gateway_port": %d, "key": "wilco-check"}' $((20000 + $$ % 20000)) > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config"

cat > "$T/speech.txt" <<'EOF'
Wilco is a small app that lives in the top bar of your computer. It can talk, draw, listen and speak, and it does all of this without the internet.
This recording is a test of listening. It is longer than one minute, so the app has to cut it into pieces. It looks for the quiet moments between sentences and cuts there, so that no word is split in half.
The lighthouse keeper climbed the stairs every evening at dusk. He counted one hundred and twelve steps, lit the lamp, and watched the ships pass far out at sea. In winter the wind was so strong that the windows shook.
On Saturday morning the market opens at eight. There are apples, pears, fresh bread and honey from the hills. A man with a blue hat sells old maps of the city, and children gather around a juggler near the fountain.
To make a good cup of tea, boil fresh water, warm the pot, and let the leaves steep for four minutes. Add milk if you like it, but never before the tea.
That is the end of the test. Thank you for listening.
EOF
"$PIPER" -m "$PIPER_VOICE" --sentence-silence 0.5 -i "$T/speech.txt" -f "$T/speech.wav" 2>/dev/null
ffmpeg -nostdin -v error -f lavfi -i color=c=white:s=320x240:r=5 -i "$T/speech.wav" -shortest -c:v libx264 -c:a aac "$T/speech.mp4"
long=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$T/speech.mp4")
# only engines of this check: they carry its private TMPDIR
mine() { for p in $(pgrep -x llama-server); do tr "\0" "\n" < /proc/$p/environ 2>/dev/null | grep -qx "TMPDIR=$T/tmp" && echo $p; done; true; }

start=$(date +%s.%N)
TMPDIR="$T/tmp" "$BIN" listen "$T/speech.mp4" > "$T/words" 2> "$T/progress" || { echo "FAIL: wilco listen failed"; cat "$T/progress"; exit 1; }
took=$(awk "BEGIN{printf \"%.1f\", $(date +%s.%N) - $start}")

cat "$T/progress"
echo "recording: ${long} s of speech in a video, written down in ${took} s"
echo "words: $(cat "$T/words")"
grep -q "piece 3 of" "$T/progress" || { echo "FAIL: a minute of speech should come in 3 or more pieces"; exit 1; }
for w in lighthouse "hundred and twelve|112" market juggler "cup of tea" "thank you for listening"; do
  grep -qiE "$w" "$T/words" || { echo "FAIL: \"$w\" was said but not written down"; exit 1; }
done
[ -z "$(ls -A "$T/tmp")" ] || { echo "FAIL: pieces left behind:"; ls -lA "$T/tmp"; exit 1; }
sleep 1
[ -z "$(mine)" ] || { echo "FAIL: an engine was left running"; exit 1; }
echo "PASS: every sentence came back, in pieces, nothing left behind"
