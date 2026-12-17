#!/bin/sh
# Starts a `wilco serve` of its own and talks to it the Anthropic way:
# a plain answer, a streamed one, and both again through the official
# anthropic Python package when it can be installed into a throwaway venv.
# usage: tools/check-connect.sh <wilco binary>
# needs ~/models/LFM3-1.7B-Q8_0.gguf (the small model keeps the card light), curl, uv for the SDK part, jq
set -eu
BIN=$(realpath "$1")
MODEL=${MODEL:-$HOME/models/LFM3-1.7B-Q8_0.gguf}
T=$(mktemp -d); chmod 700 "$T"
PID=
trap '[ -n "$PID" ] && kill $PID 2>/dev/null && wait $PID 2>/dev/null; rm -rf "$T"' EXIT INT TERM
# its own settings, models and engine files: never the running app's or the user's llama presets
PORT=$((20000 + $$ % 20000)); KEY=wilco-check-$$
mkdir -p "$T/config/wilco" "$T/data/wilco" "$T/models" "$T/tmp"
printf '[lfm3-1.7b]\nmodel = %s\nc = 8192\n' "$MODEL" > "$T/models.ini"
printf '{"gateway_port": %d, "key": "%s", "preset": "%s", "models_dir": "%s"}' \
  $PORT $KEY "$T/models.ini" "$T/models" > "$T/config/wilco/config.json"
E=$HOME/.local/share/wilco/engines; [ -d "$E" ] || E=$HOME/.local/share/super-power-horse/engines # not moved yet
ln -s "$E" "$T/data/wilco/engines"
export XDG_CONFIG_HOME="$T/config" XDG_DATA_HOME="$T/data"
URL=http://127.0.0.1:$PORT

"$BIN" connect claude | grep -qx "export ANTHROPIC_BASE_URL=$URL" || { echo "FAIL: connect does not show this address"; exit 1; }
"$BIN" connect claude | grep -qx "export ANTHROPIC_AUTH_TOKEN=$KEY" || { echo "FAIL: connect does not show this key"; exit 1; }

: > "$T/serve.log"
TMPDIR="$T/tmp" "$BIN" serve > "$T/serve.log" 2>&1 &
PID=$!
i=0; until grep -q "Ready at" "$T/serve.log"; do
  kill -0 $PID 2>/dev/null || { echo "FAIL: wilco serve ended"; cat "$T/serve.log"; exit 1; }
  i=$((i+1)); [ $i -lt 240 ] || { echo "FAIL: wilco serve not ready after 2 minutes"; exit 1; }
  sleep 0.5
done
echo "serving at $URL"

ASK='{"model":"quick","max_tokens":60,"system":"Answer in one short sentence.","messages":[{"role":"user","content":"What colour is the sky on a clear day?"}]}'
echo "> POST /v1/messages $ASK"
curl -sS -o "$T/plain" -w "%{http_code} in %{time_total} s\n" "$URL/v1/messages" \
  -H "x-api-key: $KEY" -H "anthropic-version: 2023-06-01" -H "content-type: application/json" -d "$ASK" > "$T/took"
echo "< $(cat "$T/took"): $(cat "$T/plain")"
grep -q '^200 ' "$T/took" || { echo "FAIL: not 200"; exit 1; }
grep -q '"type":"message"' "$T/plain" && grep -qi 'blue' "$T/plain" || { echo "FAIL: no Anthropic message about a blue sky"; exit 1; }

STREAM=$(echo "$ASK" | sed 's/"max_tokens"/"stream":true,"max_tokens"/')
echo "> POST /v1/messages (stream)"
curl -sSN -o "$T/stream" -w "%{http_code}, first byte %{time_starttransfer} s, done %{time_total} s\n" "$URL/v1/messages" \
  -H "Authorization: Bearer $KEY" -H "content-type: application/json" -d "$STREAM" > "$T/took"
echo "< $(cat "$T/took")"
grep '^event:' "$T/stream" | uniq -c
echo "  words: $(grep '^data:' "$T/stream" | sed 's/^data: //' | jq -j 'select(.delta.type == "text_delta") | .delta.text' | tr -d '\n')"
for e in message_start content_block_start content_block_delta content_block_stop message_delta message_stop; do
  grep -q "^event: $e" "$T/stream" || { echo "FAIL: no $e event"; exit 1; }
done

if command -v uv > /dev/null && uv venv -q "$T/venv" 2>/dev/null && uv pip install -q --python "$T/venv/bin/python" anthropic 2>/dev/null; then
  echo "> the official anthropic SDK $("$T/venv/bin/python" -I -c 'import anthropic; print(anthropic.__version__)')"
  start=$(date +%s.%N)
  URL=$URL KEY=$KEY "$T/venv/bin/python" -I - <<'EOF' || { echo "FAIL: the SDK could not use the address"; exit 1; }
import os, anthropic
c = anthropic.Anthropic(base_url=os.environ["URL"], api_key=os.environ["KEY"])
ask = dict(model="quick", max_tokens=60, system="Answer in one short sentence.",
           messages=[{"role": "user", "content": "Name a fruit that is yellow."}])
m = c.messages.create(**ask)
print("< create:", m.stop_reason, m.usage.input_tokens, "in,", m.usage.output_tokens, "out:", m.content[0].text)
assert m.type == "message" and m.content[0].text.strip()
with c.messages.stream(**ask) as s:
    words = "".join(s.text_stream)
    final = s.get_final_message()
print("< stream:", final.stop_reason, final.usage.output_tokens, "out:", words)
assert words.strip() and final.stop_reason in ("end_turn", "max_tokens")
EOF
  echo "  SDK part took $(awk "BEGIN{printf \"%.1f\", $(date +%s.%N) - $start}") s"
else
  echo "SKIP: the anthropic package could not be installed here"
fi
# only engines of this check: they carry its private TMPDIR
kill $PID; wait $PID 2>/dev/null || true; PID=
sleep 1
for p in $(pgrep -x llama-server); do
  tr "\0" "\n" < /proc/$p/environ 2>/dev/null | grep -qx "TMPDIR=$T/tmp" && { echo "FAIL: an engine was left running"; exit 1; }
done
echo "PASS: Anthropic-style tools can use the address"
