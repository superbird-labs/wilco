#!/bin/sh
# Builds the Arch package and the AppImage from this checkout's last commit
# (uncommitted changes are not in them), then runs each wilco headless with
# its own home, settings and data: --version, models, key, quit, and the
# first-run sheet in an invisible sway when sway and grim are here. Nothing is
# installed, published or downloaded at run time; the AppImage build fetches
# Tauri's linuxdeploy tools into <out dir>/cache.
# Needs makepkg, bsdtar and the Tauri CLI (cargo install tauri-cli, or TAURI=path).
# usage: tools/check-package.sh [out dir]   (default target/package)
set -eu
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
OUT=$(realpath -m "${1:-$ROOT/target/package}")
REV=$(git -C "$ROOT" rev-parse HEAD)
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/wilco/Cargo.toml" | head -1)
TAURI=${TAURI:-$(command -v cargo-tauri || echo "$HOME/.cache/sph-tools/tauri-cli/bin/cargo-tauri")}
mkdir -p "$OUT"

# runs wilco ($1) as a stranger would: an empty home, no session, no desktop
smoke() {
  H=$(mktemp -d); chmod 700 "$H"; mkdir -p "$H/run"
  run() { env -i ${APPIMAGE_EXTRACT_AND_RUN:+APPIMAGE_EXTRACT_AND_RUN=1} HOME="$H" PATH=/usr/bin:/bin XDG_RUNTIME_DIR="$H/run" LANG=C.UTF-8 "$@"; }
  v=$(run "$1" --version)
  [ "$v" = "wilco $VER" ] || { echo "FAIL: --version said \"$v\", not \"wilco $VER\""; exit 1; }
  echo "$v"
  run "$1" models
  [ -n "$(run "$1" key)" ] || { echo "FAIL: no key"; exit 1; }
  run "$1" quit
  [ -s "$H/.config/wilco/config.json" ] || { echo "FAIL: no settings written"; exit 1; }
  [ ! -e "$H/.local/share/wilco/engines" ] || { echo "FAIL: an engine was fetched"; exit 1; }
  rm -rf "$H"
  # the first-run sheet in an invisible sway, when there is one
  if command -v sway >/dev/null && command -v grim >/dev/null; then
    "$ROOT/tools/check-first-run.sh" "$1" "$OUT/shots/$2"
  fi
}

echo "== Arch package from $REV"
A="$OUT/arch"; rm -rf "$A"; mkdir -p "$A/root"
cp "$ROOT/packaging/arch/PKGBUILD" "$ROOT/packaging/arch/wilco.install" "$A/"
# the release builds from the tag on GitHub; this builds the local commit
sed -i "s|^source=.*|source=(\"\$pkgname::git+file://$ROOT#commit=$REV\")|" "$A/PKGBUILD"
# --nodeps: cargo may come from rustup rather than pacman; the libraries are checked below
(cd "$A" && PKGDEST="$A" SRCDEST="$A/sources" BUILDDIR="$A/build" makepkg --cleanbuild --nodeps --noconfirm -f)
PKG=$(ls "$A"/wilco-"$VER"-*-x86_64.pkg.tar.* | grep -v debug)
bsdtar -tf "$PKG" | grep -v '^\.' | sort
bsdtar -xf "$PKG" -C "$A/root"
missing=$(ldd "$A/root/usr/bin/wilco" | grep 'not found' || true)
[ -z "$missing" ] || { echo "FAIL: libraries missing: $missing"; exit 1; }
command -v namcap >/dev/null && namcap "$A/PKGBUILD" "$PKG"
smoke "$A/root/usr/bin/wilco" arch
ls -l "$PKG"

echo "== AppImage"
[ -x "$TAURI" ] || { echo "FAIL: no Tauri CLI at $TAURI (cargo install tauri-cli --version '^2' --locked)"; exit 1; }
S="$OUT/appimage-src"; rm -rf "$S"; git clone -q "$ROOT" "$S"; git -C "$S" checkout -q "$REV"
(cd "$S/crates/wilco" && XDG_CACHE_HOME="$OUT/cache" CARGO_TARGET_DIR="$OUT/appimage-target" \
  "$TAURI" build --bundles appimage \
  --config '{"bundle":{"active":true,"icon":["icons/icon.png","../../packaging/wilco.png"],"category":"Utility"}}')
IMG=$(ls "$OUT"/appimage-target/release/bundle/appimage/*_"$VER"_amd64.AppImage)
# FUSE 2 is often missing; the AppImage then unpacks itself to run
export APPIMAGE_EXTRACT_AND_RUN=1
smoke "$IMG" appimage
ls -l "$IMG"
echo "PASS: the Arch package and the AppImage both build, and wilco $VER runs from each with nothing of yours"
