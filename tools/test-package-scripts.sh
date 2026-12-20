#!/bin/sh
# Runs the .deb's postinst and prerm against a fake root with fake apparmor_parser and bwrap.
# Needs only sh and coreutils. usage: tools/test-package-scripts.sh
set -eu
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
POST=$ROOT/packaging/deb/postinst
PRE=$ROOT/packaging/deb/prerm
PROFILE=$ROOT/packaging/apparmor/wilco-bwrap
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
fails=0
check() { if eval "$2"; then echo "ok: $1"; else echo "FAIL: $1"; fails=$((fails + 1)); fi; }

# a fresh machine under $T/m: $1 sysctl value ("" for none), $2 has apparmor_parser, $3 bwrap works (1/0/none)
machine() {
  M=$T/m; rm -rf "$M"; mkdir -p "$M/bin" "$M/etc/apparmor.d" "$M/proc/sys/kernel" "$M/usr/share/wilco/apparmor"
  cp "$PROFILE" "$M/usr/share/wilco/apparmor/wilco-bwrap"
  [ -z "$1" ] || echo "$1" > "$M/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
  for t in cp cat cmp rm; do ln -s "$(command -v $t)" "$M/bin/$t"; done
  [ "$2" = 0 ] || printf '#!/bin/sh\necho "$@" >> "%s/parser.log"\n' "$M" > "$M/bin/apparmor_parser"
  case "$3" in
    1) printf '#!/bin/sh\nexit 0\n' > "$M/bin/bwrap" ;;
    0) printf '#!/bin/sh\nexit 1\n' > "$M/bin/bwrap" ;;
  esac
  # stands in for setpriv: drops its options and runs bwrap
  printf '#!/bin/sh\nwhile [ "$1" != bwrap ]; do shift; done\nexec "$@"\n' > "$M/bin/setpriv"
  chmod +x "$M"/bin/* 2>/dev/null || true
  LOG=$M/parser.log
}
run() { WILCO_ROOT=$M PATH=$M/bin /bin/sh "$@" 2>&1; }

machine 1 1 1
out=$(run "$POST" configure); rc=$?
check "postinst loads the profile when Ubuntu restricts userns" "cmp -s $M/etc/apparmor.d/wilco-bwrap $PROFILE && grep -q '^-r .*wilco-bwrap' $LOG"
check "the loaded profile also lets pasta make its user namespace" "grep -q 'profile wilco-pasta' $M/etc/apparmor.d/wilco-bwrap && grep -q userns $M/etc/apparmor.d/wilco-bwrap"
check "postinst exits 0" "[ $rc = 0 ]"
check "a working sandbox prints one line, the install note" "[ \$(echo \"$out\" | wc -l) = 1 ] && echo \"$out\" | grep -q 'local/wilco-bwrap'"

machine 0 1 1; run "$POST" configure >/dev/null
check "no profile when userns is not restricted" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine "" 1 1; run "$POST" configure >/dev/null
check "no profile when the sysctl is absent" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; run "$POST" configure >/dev/null
check "another bwrap profile is left alone" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ] && [ ! -e $LOG ]"

machine 1 1 1; echo old > "$M/etc/apparmor.d/wilco-bwrap"; run "$POST" configure >/dev/null
check "an upgrade refreshes our own profile" "cmp -s $M/etc/apparmor.d/wilco-bwrap $PROFILE && [ -e $LOG ]"

machine 1 0 1; run "$POST" configure >/dev/null; rc=$?
check "no apparmor_parser: installs cleanly, nothing copied" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; rm -r "$M/etc/apparmor.d"; run "$POST" configure >/dev/null; rc=$?
check "no /etc/apparmor.d: installs cleanly" "[ $rc = 0 ]"

machine 1 1 0; out=$(run "$POST" configure); rc=$?
check "a sandbox that still fails says so and exits 0" "[ $rc = 0 ] && echo \"$out\" | grep -q 'does not start for an ordinary user'"

machine 1 1 0; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; out=$(run "$POST" configure); rc=$?
check "another profile that leaves the sandbox broken is named, exit 0" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ] && echo \"$out\" | grep -q 'left it alone'"

machine 1 1 1; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; out=$(run "$POST" configure)
check "another profile with a working sandbox prints nothing" "[ -z \"$out\" ]"

machine 1 1 1; run "$POST" abort-upgrade >/dev/null
check "postinst does nothing but on configure" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; run "$POST" configure >/dev/null; rm -f "$LOG"; run "$PRE" remove >/dev/null; rc=$?
check "prerm remove unloads and removes the shipped profile" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ] && grep -q '^-R .*wilco-bwrap' $LOG"

machine 1 1 1; run "$POST" configure >/dev/null; echo '# mine' >> "$M/etc/apparmor.d/wilco-bwrap"; run "$PRE" remove >/dev/null
check "prerm keeps a profile the owner edited" "[ -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; run "$POST" configure >/dev/null; run "$PRE" upgrade >/dev/null
check "prerm leaves the profile on upgrade" "[ -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 0 1; run "$POST" configure >/dev/null; : > "$M/etc/apparmor.d/wilco-bwrap"; run "$PRE" remove >/dev/null; rc=$?
check "prerm without apparmor_parser exits 0" "[ $rc = 0 ]"

[ "$fails" = 0 ] && echo "PASS: postinst and prerm" || { echo "$fails failed"; exit 1; }
