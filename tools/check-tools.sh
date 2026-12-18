#!/bin/sh
# Slow, run by hand: which installed models can use tools through Wilco's own engine.
# Starts `wilco serve` in a private setup (its own runtime, config, data and port, one model
# at a time) with a read-only copy of the owner's llama.cpp models.ini, then runs the tool
# check on every model it lists and prints `model | uses tools | seconds`. Writes nothing
# outside its temp folder; stops when the computer's free memory drops under 4 GB.
# The engine holds one model at a time, so each check puts the one before it away.
# usage: tools/check-tools.sh <wilco binary> <tool-check binary (cargo build --example tool-check)>
set -eu
BIN=$(realpath "$1"); CHECK=$(realpath "$2")
PRESET=${XDG_CONFIG_HOME:-$HOME/.config}/llama/models.ini
[ -f "$PRESET" ] || { echo "FAIL: no $PRESET to read the models from"; exit 1; }
T=$(mktemp -d); chmod 700 "$T"
trap '[ -n "${SERVE:-}" ] && kill -INT "$SERVE" 2>/dev/null && sleep 3; rm -rf "$T"' EXIT
trap 'exit 1' INT TERM
cp "$PRESET" "$T/models.ini"; chmod 400 "$T/models.ini"
mkdir -p "$T/config/wilco"
PORT=$((20000 + $$ % 20000))
printf '{"gateway_port": %d, "key": "wilco-check", "models_dir": "%s", "preset": "%s", "models_at_once": 1}' \
  "$PORT" "$HOME/models" "$T/models.ini" > "$T/config/wilco/config.json"
export XDG_RUNTIME_DIR="$T" XDG_CONFIG_HOME="$T/config"
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE
. "$(dirname "$0")/private-data.sh"
"$BIN" serve > "$T/serve.log" 2>&1 &
SERVE=$!
for i in $(seq 120); do grep -q '^Ready at' "$T/serve.log" && break; kill -0 "$SERVE" 2>/dev/null || break; sleep 1; done
grep -q '^Ready at' "$T/serve.log" || { echo "FAIL: the engine did not start"; tail -5 "$T/serve.log"; exit 1; }
echo "model | uses tools | seconds"
echo "--- | --- | ---"
"$CHECK" "$PORT" wilco-check
