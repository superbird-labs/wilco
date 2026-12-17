#!/bin/sh
# Choosing a model for a role, for real: the spoken turns of check-talk.sh, once
# with each voice chosen (Kokoro, Pocket TTS, ZONOS3 Mini, each copied from the
# voices tried on this computer into a models folder of the check's own, never
# ~/models) and once with another model writing down speech. Every turn is said by
# the voice running as a server and kept by a stand-in player, never the speakers;
# the questions go into a virtual microphone, never the room.
# usage: tools/check-choose.sh <wilco binary> <screenshot dir>
set -eu
BIN=$1 OUT=$2 HERE=$(dirname "$0")
TRIED=${TRIED:-$HOME/.cache/sph-voice-spike}
LOGS=$(mktemp -d)
trap 'rm -rf "$LOGS"' EXIT
run() {
  name=$1; shift
  echo "== $name"
  if env "$@" "$HERE/check-talk.sh" "$BIN" "$OUT" > "$LOGS/$name" 2>&1; then
    grep -E "^settings|voice servers|turn [12]|heard back|PASS" "$LOGS/$name" | cut -c1-300
  else
    tail -15 "$LOGS/$name"; echo "FAIL: $name"; exit 1
  fi
}
run kokoro CHECK_VOICE="$HOME/models/voices/Kokoro-82M-GGUF" CHECK_SHOT=choose-kokoro
run pocket-tts CHECK_VOICE="$TRIED/pocket-tts-without-voice-cloning" CHECK_SPEAKER=alba CHECK_SHOT=choose-pocket
run zonos3 CHECK_VOICE="$TRIED/ZONOS3-Mini-GGUF" CHECK_SHOT=choose-zonos3
# Gemma 4 E2B hears speech too: it writes the questions down instead of Cohere Transcribe
if [ -d "$HOME/models/gemma-4-E2B-it-GGUF" ]; then
  run listen-gemma CHECK_VOICE="$TRIED/pocket-tts-without-voice-cloning" CHECK_MODEL="$HOME/models/gemma-4-E2B-it-GGUF" CHECK_LISTEN=gemma-4-E2B-it-Q4_0 CHECK_SHOT=choose-listen
fi
for f in "$LOGS"/*; do
  for turn in 1 2; do
    echo "$(basename "$f") turn $turn: $(grep "turn $turn:" "$f" | sed 's/.*: //')"
  done
done
echo "PASS: every role chosen was used for real"
