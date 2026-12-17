# Sourced by a check after $T is made: a PipeWire of its own, with its pulse server
# and session manager, in $T/sound and with no hardware at all, so the check never
# loads anything into, records from or plays through the real one. Its own settings
# folders too, so the real ~/.config/pipewire and wireplumber state are never read
# or written. sound_stop ends it.
SND="$T/sound"
mkdir -p "$SND/config/wireplumber/wireplumber.conf.d" "$SND/state"
chmod 700 "$SND"
cat > "$SND/config/wireplumber/wireplumber.conf.d/no-hardware.conf" <<'EOF'
wireplumber.profiles = {
  main = {
    hardware.audio = disabled
    hardware.bluetooth = disabled
    hardware.video-capture = disabled
    support.reserve-device = disabled
    support.portal-permissionstore = disabled
    script.client.access-portal = disabled
    support.logind = disabled
  }
}
EOF
sound_run() {
  env -u PIPEWIRE_REMOTE -u PULSE_SERVER -u DBUS_SESSION_BUS_ADDRESS \
    XDG_RUNTIME_DIR="$SND" PIPEWIRE_RUNTIME_DIR="$SND" XDG_CONFIG_HOME="$SND/config" XDG_STATE_HOME="$SND/state" \
    setpriv --pdeathsig KILL "$@" &
  SND_PIDS="${SND_PIDS:-} $!"
}
# each dies with the shell that sourced this (a check, at its top level) even if it is SIGKILLed: --pdeathsig
sound_stop() { [ -n "${SND_PIDS:-}" ] && kill $SND_PIDS 2>/dev/null; SND_PIDS=; true; }
sound_run pipewire > "$SND/pipewire.log" 2>&1
for i in $(seq 50); do [ -S "$SND/pipewire-0" ] && break; sleep 0.1; done
sound_run wireplumber -p main > "$SND/wireplumber.log" 2>&1
sound_run pipewire-pulse > "$SND/pulse.log" 2>&1
for i in $(seq 50); do [ -S "$SND/pulse/native" ] && break; sleep 0.1; done
unset PIPEWIRE_REMOTE
export PIPEWIRE_RUNTIME_DIR="$SND" PULSE_SERVER="unix:$SND/pulse/native"
pactl info > /dev/null || { echo "FAIL: the private sound server did not start"; exit 1; }
# WirePlumber never links a stream pinned to the default device: these are the defaults, so a check's own never are
pactl load-module module-null-sink sink_name=private_default > /dev/null
pactl load-module module-remap-source master=private_default.monitor source_name=private_default_mic > /dev/null
pactl set-default-sink private_default; pactl set-default-source private_default_mic
# nothing real in it: no sound card, no Bluetooth
! pactl list short sinks | grep -q "alsa_\|bluez_" || { echo "FAIL: the private sound server sees real devices"; exit 1; }
