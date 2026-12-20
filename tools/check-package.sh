#!/bin/sh
# Builds the Arch package (where makepkg exists), the AppImage, the .deb and the .rpm from this
# checkout's last commit
# (uncommitted changes are not in them), then runs each wilco headless with
# its own home, settings and data: --version, models, key, quit, and the
# first-run sheet in an invisible sway when sway and grim are here. Nothing is
# installed, published or downloaded at run time; the AppImage build fetches
# Tauri's linuxdeploy tools into <out dir>/cache.
# Needs the Tauri CLI (cargo install tauri-cli, or TAURI=path); makepkg and bsdtar for Arch;
# dpkg-deb and rpm to check the .deb and .rpm (missing ones are named as skipped; CHECK_ALL=1,
# as CI sets it, makes a missing dpkg-deb or rpm a failure). Arch is built only where makepkg is..
# usage: tools/check-package.sh [out dir]   (default target/package)
set -eu
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
OUT=$(realpath -m "${1:-$ROOT/target/package}")
REV=$(git -C "$ROOT" rev-parse HEAD)
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/wilco/Cargo.toml" | head -1)
TAURI=${TAURI:-$(command -v cargo-tauri || echo "$HOME/.cache/sph-tools/tauri-cli/bin/cargo-tauri")}
mkdir -p "$OUT"
ARCH=$(uname -m)
case $ARCH in x86_64) DEB=amd64; AIMG=amd64 ;; aarch64) DEB=arm64; AIMG=aarch64 ;; *) echo "FAIL: no packages for $ARCH"; exit 1 ;; esac
DONE=""
# has <text> <name>: <name> is one whole package name in <text>, not part of another
has() { printf '%s\n' "$1" | grep -Eq "(^|[ ,|])$2([ ,(<>=]|\$)"; }
# have <tool> <what it checks>: true when the tool is here; else a failure under CHECK_ALL
have() {
  command -v "$1" >/dev/null && return 0
  [ -z "${CHECK_ALL:-}" ] || { echo "FAIL: $1 is needed to check $2"; exit 1; }
  echo "SKIP: no $1 here, so $2 is not checked"; return 1
}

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

if command -v makepkg >/dev/null; then
  echo "== Arch package from $REV"
  A="$OUT/arch"; rm -rf "$A"; mkdir -p "$A/root"
  cp "$ROOT/packaging/arch/PKGBUILD" "$ROOT/packaging/arch/wilco.install" "$A/"
  # the release builds from the tag on GitHub; this builds the local commit
  sed -i "s|^source=.*|source=(\"\$pkgname::git+file://$ROOT#commit=$REV\")|" "$A/PKGBUILD"
  # --nodeps: cargo may come from rustup rather than pacman; the libraries are checked below
  (cd "$A" && PKGDEST="$A" SRCDEST="$A/sources" BUILDDIR="$A/build" makepkg --cleanbuild --nodeps --noconfirm -f)
  PKG=$(ls "$A"/wilco-"$VER"-*-$ARCH.pkg.tar.* | grep -v debug)
  bsdtar -tf "$PKG" | grep -v '^\.' | sort
  bsdtar -xf "$PKG" -C "$A/root"
  missing=$(ldd "$A/root/usr/bin/wilco" | grep 'not found' || true)
  [ -z "$missing" ] || { echo "FAIL: libraries missing: $missing"; exit 1; }
  command -v namcap >/dev/null && namcap "$A/PKGBUILD" "$PKG"
  smoke "$A/root/usr/bin/wilco" arch
  ls -l "$PKG"
  DONE="$DONE the Arch package,"
fi

echo "== Bundles"
[ -x "$TAURI" ] || { echo "FAIL: no Tauri CLI at $TAURI (cargo install tauri-cli --version '^2' --locked)"; exit 1; }
S="$OUT/bundle-src"; rm -rf "$S"; git clone -q "$ROOT" "$S"; git -C "$S" checkout -q "$REV"
# tauri.linux.conf.json carries the packaging settings
(cd "$S/crates/wilco" && XDG_CACHE_HOME="$OUT/cache" CARGO_TARGET_DIR="$OUT/bundle-target" \
  "$TAURI" build --bundles appimage,deb,rpm)
B="$OUT/bundle-target/release/bundle"

IMG=$(ls "$B"/appimage/*_"$VER"_"$AIMG".AppImage)
# FUSE 2 is often missing; the AppImage then unpacks itself to run
export APPIMAGE_EXTRACT_AND_RUN=1
smoke "$IMG" appimage
ls -l "$IMG"
DONE="$DONE the AppImage,"

CONF="$ROOT/crates/wilco/tauri.linux.conf.json"
want() { # <kind: deb|rpm> <key: depends|recommends>
  python3 -c 'import json,sys; c=json.load(open(sys.argv[1]))["bundle"]["linux"][sys.argv[2]][sys.argv[3]]; print("\n".join(c))' "$CONF" "$1" "$2"
}
expect_files="usr/bin/wilco usr/share/applications/[Ww]ilco.desktop usr/share/wilco/omarchy/superbirdlabs.wilco/manifest.json usr/share/doc/wilco/LICENSE usr/share/doc/wilco/THIRD-PARTY-NOTICES.md usr/share/doc/wilco/LICENSE-ego-lite.txt usr/share/doc/wilco/README.md usr/share/doc/wilco/CHANGELOG.md"

if have dpkg-deb "the .deb"; then
  echo "== .deb"
  D=$(ls $B/deb/[Ww]ilco_${VER}_${DEB}.deb)
  dpkg-deb -I "$D"
  info=$(dpkg-deb -f "$D" Depends Recommends)
  for n in $(want deb depends) $(want deb recommends) libwebkit2gtk-4.1-0; do
    has "$info" "$n" || { echo "FAIL: the .deb does not list $n"; exit 1; }
  done
  list=$(dpkg-deb -c "$D"); echo "$list"
  for f in $expect_files usr/share/wilco/apparmor/wilco-bwrap usr/share/wilco/apparmor/wilco-pasta usr/share/icons; do
    # dpkg-deb prints "./usr/..." or "usr/..." depending on its version
    echo "$list" | grep -Eq " (\./|/)?$f( |/|\$)" || { echo "FAIL: the .deb has no $f"; exit 1; }
  done
  X="$OUT/deb-root"; rm -rf "$X"; mkdir -p "$X"; dpkg-deb -x "$D" "$X"
  missing=$(ldd "$X/usr/bin/wilco" | grep 'not found' || true)
  [ -z "$missing" ] || { echo "FAIL: libraries missing: $missing"; exit 1; }
  rm -rf "$OUT/deb-ctl"; dpkg-deb -e "$D" "$OUT/deb-ctl"
  for m in postinst prerm; do [ -x "$OUT/deb-ctl/$m" ] || { echo "FAIL: the .deb has no $m"; exit 1; }; done
  smoke "$X/usr/bin/wilco" deb
  DONE="$DONE the .deb,"
fi

if have rpm "the .rpm"; then
  echo "== .rpm"
  RPM=$(ls $B/rpm/[Ww]ilco-$VER-*.$ARCH.rpm)
  info=$(rpm -qip "$RPM"); echo "$info"
  echo "$info" | grep -q '^Name *: wilco$' || { echo "FAIL: the .rpm is not named wilco"; exit 1; }
  echo "$info" | grep -q "^Version *: $VER$" || { echo "FAIL: the .rpm is not version $VER"; exit 1; }
  echo "$info" | grep -q "^Architecture *: $ARCH$" || { echo "FAIL: the .rpm is not $ARCH"; exit 1; }
  req=$(rpm -qpR "$RPM"); echo "$req"
  for n in $(want rpm depends) $(want rpm recommends); do
    # recommends show as "(weak)" lines in newer rpm and are listed by --recommends
    has "$req
$(rpm -qp --recommends "$RPM")" "$n" || { echo "FAIL: the .rpm does not list $n"; exit 1; }
  done
  list=$(rpm -qpl "$RPM"); echo "$list"
  for f in $expect_files; do
    echo "$list" | grep -q "/$f" || { echo "FAIL: the .rpm has no $f"; exit 1; }
  done
  echo "$list" | grep -q apparmor && { echo "FAIL: the .rpm carries the AppArmor profile (Ubuntu only)"; exit 1; }
  DONE="$DONE the .rpm,"
fi
echo "PASS:${DONE%,} built; wilco $VER runs from the ones that can run here with nothing of yours"
