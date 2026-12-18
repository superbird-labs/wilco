# Sourced by the checks after $T and XDG_CONFIG_HOME="$T/config" are set: the app gets data and pictures folders of its own in $T,
# so sheets and logs from a check never land in the real one. Engines already
# downloaded are linked in, read only in effect, so nothing is fetched again.
REAL_DATA=${XDG_DATA_HOME:-$HOME/.local/share}/wilco
[ -d "$REAL_DATA" ] || REAL_DATA=${XDG_DATA_HOME:-$HOME/.local/share}/super-power-horse # not moved yet
mkdir -p "$T/data/wilco/engines"
for e in "$REAL_DATA"/engines/*/; do
  [ -d "$e" ] && ln -s "$e" "$T/data/wilco/engines/$(basename "$e")"
done
export XDG_DATA_HOME="$T/data"
# marks this data folder as a check's own: only here may the computer check approve its steps
: > "$T/data/wilco/private-check"
# pictures drawn by a check go to $T/pictures, never the real Pictures folder:
# the app finds Pictures through $XDG_CONFIG_HOME/user-dirs.dirs, which the checks keep in $T
case "${XDG_CONFIG_HOME:-}" in
  "$T"/*) mkdir -p "$T/pictures" "$XDG_CONFIG_HOME"
          printf 'XDG_PICTURES_DIR="%s"\n' "$T/pictures" > "$XDG_CONFIG_HOME/user-dirs.dirs" ;;
  *) echo "private-data.sh: XDG_CONFIG_HOME must be inside \$T before it is sourced" >&2; exit 1 ;;
esac
