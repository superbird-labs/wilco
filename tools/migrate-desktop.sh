#!/bin/sh
# Moves an Omarchy desktop from Super Power Horse to Wilco, once:
#  - the bar widget superpowerhorse.horse is replaced by superbirdlabs.wilco,
#    in the same place on the bar;
#  - the autostart line in hypr/autostart.lua starts wilco instead of horse.
# Everything it changes or removes is copied first into
# $XDG_CONFIG_HOME/wilco-desktop-backup-<time>/. Run it again and it does nothing.
# usage: tools/migrate-desktop.sh [--dry-run]
set -eu
DRY=; [ "${1:-}" = --dry-run ] && DRY=1
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}
PLUGINS=$CONFIG/omarchy/plugins
SHELL_JSON=$CONFIG/omarchy/shell.json
AUTOSTART=$CONFIG/hypr/autostart.lua
OLD_ID=superpowerhorse.horse NEW_ID=superbirdlabs.wilco
# the packaged widget when installed, else this checkout's
SRC=/usr/share/wilco/omarchy/$NEW_ID
[ -d "$SRC" ] || SRC=$(cd "$(dirname "$0")/.." && pwd)/desktop/omarchy/$NEW_ID
BACKUP=$CONFIG/wilco-desktop-backup-$(date +%Y%m%d-%H%M%S)

do_() { echo "  $*"; [ -n "$DRY" ] || "$@"; }
backup() { [ -n "$DRY" ] || mkdir -p "$BACKUP"; do_ cp -a "$1" "$BACKUP/"; SAVED=1; }
SAVED=

# the autostart must start a wilco that is there, or the desktop would start nothing
WILCO=$(command -v wilco || true)
[ -n "$WILCO" ] || [ ! -x "$HOME/.local/bin/wilco" ] || WILCO=$HOME/.local/bin/wilco
[ -n "$WILCO" ] || { echo "Install wilco first (no wilco on PATH or in ~/.local/bin); nothing changed."; exit 1; }
[ -d "$SRC" ] || { echo "No $NEW_ID widget at $SRC; nothing changed."; exit 1; }
[ -n "$DRY" ] && echo "Dry run: nothing is changed."

if [ -e "$PLUGINS/$OLD_ID" ] || [ -L "$PLUGINS/$OLD_ID" ]; then
  echo "Old bar widget:"
  backup "$PLUGINS/$OLD_ID"
  do_ rm -rf "$PLUGINS/$OLD_ID"
fi
if [ ! -e "$PLUGINS/$NEW_ID" ]; then
  echo "New bar widget:"
  do_ mkdir -p "$PLUGINS"
  # a link to the package follows its updates; a checkout may move, so it is copied
  case "$SRC" in
    /usr/share/*) do_ ln -s "$SRC" "$PLUGINS/" ;;
    *) do_ cp -r "$SRC" "$PLUGINS/" ;;
  esac
fi
if [ -f "$SHELL_JSON" ] && grep -q "\"$OLD_ID\"" "$SHELL_JSON"; then
  echo "Bar layout ($SHELL_JSON): $OLD_ID becomes $NEW_ID in the same place"
  backup "$SHELL_JSON"
  do_ sed -i "s/\"$OLD_ID\"/\"$NEW_ID\"/g" "$SHELL_JSON"
elif [ -f "$SHELL_JSON" ] && ! grep -q "\"$NEW_ID\"" "$SHELL_JSON"; then
  echo "The old widget was not on the bar; to add the new one: omarchy plugin enable $NEW_ID"
fi
# o.launch_on_start("horse") or o.launch_on_start(os.getenv("HOME") .. "/.local/bin/horse")
LINE='launch_on_start(.*[/"]horse")'
if [ -f "$AUTOSTART" ] && grep -q "$LINE" "$AUTOSTART"; then
  echo "Autostart ($AUTOSTART): horse becomes wilco"
  backup "$AUTOSTART"
  do_ sed -i "\\%$LINE%s#\\([/\"]\\)horse\")#\\1wilco\")#" "$AUTOSTART"
  if grep -q '/.local/bin/wilco")' "$AUTOSTART" && [ ! -x "$HOME/.local/bin/wilco" ]; then
    echo "  note: the line starts ~/.local/bin/wilco, which is not there yet: install it there"
  fi
fi
if [ -n "$SAVED" ] && [ -z "$DRY" ]; then echo "Backed up in $BACKUP"; fi
echo "Done. Stop the old app with \`wilco quit\` and start \`wilco\`; the bar picks up the widget (log out and in if it does not)."
