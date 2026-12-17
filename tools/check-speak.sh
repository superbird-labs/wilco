#!/bin/sh
# Has `wilco speak` say known words, then has `wilco listen` write them down:
# the words must come back. Never plays a sound in the room: `-o` writes a WAV,
# and the spoken path plays into a stand-in pw-play that keeps what it is given.
# usage: tools/check-speak.sh <wilco binary>
# Its own settings and data, so `wilco listen` starts its own engine and never uses
# a running Wilco; any sound goes to a PipeWire of its own with no hardware.
set -eu
BIN=$(realpath "$1")
T=$(mktemp -d); chmod 700 "$T"
trap 'command -v sound_stop > /dev/null && sound_stop; rm -rf "$T"' EXIT
trap 'exit 1' INT TERM
mkdir -p "$T/config/wilco"
printf '{"gateway_port": %d, "key": "wilco-check"}' $((20000 + $$ % 20000)) > "$T/config/wilco/config.json"
export XDG_CONFIG_HOME="$T/config"
. "$(dirname "$0")/private-data.sh"
. "$(dirname "$0")/private-sound.sh"
words() { tr 'A-Z' 'a-z' | tr -cd 'a-z \n' | tr -s ' '; }
SAID="The weather in the mountains changed quickly this afternoon. We packed our bags and walked back down before the rain began."

start=$(date +%s.%N)
"$BIN" speak -o "$T/said.wav" "$SAID" 2> "$T/progress" || { echo "FAIL: wilco speak -o failed"; cat "$T/progress"; exit 1; }
took=$(awk "BEGIN{printf \"%.1f\", $(date +%s.%N) - $start}")
head -c 4 "$T/said.wav" | grep -q RIFF || { echo "FAIL: not a WAV file"; exit 1; }
echo "spoken into a WAV in ${took} s"

if "$BIN" speak -o "$T/said.wav" "other words" 2> "$T/err"; then echo "FAIL: replaced a file"; exit 1; fi
grep -q "already there" "$T/err" || { echo "FAIL: no plain reason for keeping the file"; cat "$T/err"; exit 1; }

heard=$("$BIN" listen "$T/said.wav" 2>/dev/null)
echo "heard back: $heard"
[ "$(echo "$SAID" | words)" = "$(echo "$heard" | words)" ] || { echo "FAIL: the words did not come back"; exit 1; }

# out loud, but into a stand-in player: one file per sentence, in order
mkdir -p "$T/bin" "$T/played"
# the sound comes on standard input ("-") as it is made, after a --target if one is given
cat > "$T/bin/pw-play" <<EOF
#!/bin/sh
[ "\$1" = --target ] && shift 2
f="$T/played/\$(ls "$T/played" | wc -l).wav"
if [ "\$1" = - ]; then cat > "\$f"; else cp "\$1" "\$f"; fi
EOF
chmod +x "$T/bin/pw-play"
PATH="$T/bin:$PATH" "$BIN" speak "$SAID" 2> "$T/progress" || { echo "FAIL: wilco speak failed"; cat "$T/progress"; exit 1; }
[ "$(ls "$T/played" | wc -l)" -eq 2 ] || { echo "FAIL: expected 2 sentences played, got $(ls "$T/played")"; exit 1; }
second=$("$BIN" listen "$T/played/1.wav" 2>/dev/null)
echo "second sentence played: $second"
echo "$second" | words | grep -q "packed our bags" || { echo "FAIL: the sentences were not played in order"; exit 1; }
echo "PASS: spoken, heard back word for word, played sentence by sentence"
