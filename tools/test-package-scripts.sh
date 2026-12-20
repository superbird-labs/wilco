#!/bin/sh
# Runs the .deb's postinst and prerm against a fake root with fake apparmor_parser and bwrap.
# Needs only sh and coreutils. usage: tools/test-package-scripts.sh
set -eu
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
POST=$ROOT/packaging/deb/postinst
PRE=$ROOT/packaging/deb/prerm
PROFILE=$ROOT/packaging/apparmor/wilco-bwrap
PASTA_PROFILE=$ROOT/packaging/apparmor/wilco-pasta
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
fails=0
check() { if eval "$2"; then echo "ok: $1"; else echo "FAIL: $1"; fails=$((fails + 1)); fi; }

# a fresh machine under $T/m: $1 sysctl value ("" for none), $2 has apparmor_parser, $3 bwrap works (1/0/none),
# $4 pasta works (1/0/none, default 1; 2 only with the rule in Ubuntu's local file)
machine() {
  M=$T/m; rm -rf "$M"; mkdir -p "$M/bin" "$M/etc/apparmor.d" "$M/proc/sys/kernel" "$M/usr/share/wilco/apparmor"
  cp "$PROFILE" "$M/usr/share/wilco/apparmor/wilco-bwrap"; cp "$PASTA_PROFILE" "$M/usr/share/wilco/apparmor/wilco-pasta"
  [ -z "$1" ] || echo "$1" > "$M/proc/sys/kernel/apparmor_restrict_unprivileged_userns"
  for t in cp cat cmp rm grep sed head mkdir dirname basename; do ln -s "$(command -v $t)" "$M/bin/$t"; done
  [ "$2" = 0 ] || printf '#!/bin/sh\necho "$@" >> "%s/parser.log"\n' "$M" > "$M/bin/apparmor_parser"
  case "$3" in
    1) printf '#!/bin/sh\nexit 0\n' > "$M/bin/bwrap" ;;
    0) printf '#!/bin/sh\necho "bwrap: No permissions to create new namespace" >&2\nexit 1\n' > "$M/bin/bwrap" ;;
  esac
  case "${4:-1}" in
    1) printf '#!/bin/sh\nexit 0\n' > "$M/bin/pasta" ;;
    0) printf '#!/bin/sh\necho "Couldn'"'"'t write to /proc/self/uid_map: Operation not permitted" >&2\nexit 1\n' > "$M/bin/pasta" ;;
    # fails for another reason (offline, no route): AppArmor is not involved
    3) printf '#!/bin/sh\necho "pasta: no route to the network" >&2\nexit 1\n' > "$M/bin/pasta" ;;
    # Ubuntu's own profile: pasta starts only once its local file has the userns rule
    2) printf '#!/bin/sh\ngrep -qs "^userns," "%s/etc/apparmor.d/local/usr.bin.pasta" "%s/etc/apparmor.d/abstractions/passt.d/wilco-userns" && exit 0\necho "Couldn'"'"'t write to /proc/self/uid_map: Operation not permitted" >&2\nexit 1\n' "$M" "$M" > "$M/bin/pasta" ;;
  esac
  # stands in for setpriv: drops its options and runs bwrap or pasta
  printf '#!/bin/sh\nwhile [ "$1" != bwrap ] && [ "$1" != pasta ]; do shift; done\nexec "$@"\n' > "$M/bin/setpriv"
  chmod +x "$M"/bin/* 2>/dev/null || true
  LOG=$M/parser.log
}
run() { WILCO_ROOT=$M PATH=$M/bin /bin/sh "$@" 2>&1; }

machine 1 1 1
out=$(run "$POST" configure); rc=$?
check "postinst loads the profile when Ubuntu restricts userns" "cmp -s $M/etc/apparmor.d/wilco-bwrap $PROFILE && grep -q '^-r .*wilco-bwrap' $LOG"
check "the pasta profile lets pasta make its user namespace" "grep -q 'profile wilco-pasta' $M/etc/apparmor.d/wilco-pasta && grep -q userns $M/etc/apparmor.d/wilco-pasta"
check "postinst exits 0" "[ $rc = 0 ]"
check "a working sandbox prints one install line per profile" "[ \$(echo \"$out\" | wc -l) = 2 ] && echo \"$out\" | grep -q 'local/wilco-bwrap' && echo \"$out\" | grep -q 'local/wilco-pasta'"
check "the pasta profile is loaded too, from its own file" "cmp -s $M/etc/apparmor.d/wilco-pasta $PASTA_PROFILE && grep -q '^-r .*wilco-pasta' $LOG"

machine 0 1 1; run "$POST" configure >/dev/null
check "no profile when userns is not restricted" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine "" 1 1; run "$POST" configure >/dev/null
check "no profile when the sysctl is absent" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; run "$POST" configure >/dev/null
check "another bwrap profile is left alone, and pasta still gets ours" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ] && ! grep -q wilco-bwrap $LOG && cmp -s $M/etc/apparmor.d/wilco-pasta $PASTA_PROFILE"

machine 1 1 1; echo 'profile pasta /usr/bin/pasta {' > "$M/etc/apparmor.d/usr.bin.pasta"; run "$POST" configure >/dev/null
check "Debian's pasta profile is left alone, and bwrap still gets ours" "[ ! -e $M/etc/apparmor.d/wilco-pasta ] && ! grep -q wilco-pasta $LOG && cmp -s $M/etc/apparmor.d/wilco-bwrap $PROFILE"
# Ubuntu 24.04: passt's profile covers /usr/bin/passt only, so pasta's own path gets ours
machine 1 1 1; printf 'profile passt /usr/bin/passt{,.avx2} {\n  include <abstractions/passt>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"; run "$POST" configure >/dev/null
check "a profile for passt's own path does not stop ours for pasta" "cmp -s $M/etc/apparmor.d/wilco-pasta $PASTA_PROFILE && grep -q 'wilco-pasta' $PASTA_PROFILE && grep -q '/usr/bin/pasta' $PASTA_PROFILE"
passt_hooks() {
  machine 1 1 1 2; mkdir -p "$M/etc/apparmor.d/abstractions"
  printf 'profile passt /usr/bin/passt{,.avx2} {\n  include <abstractions/passt>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"
  printf '# passt\n' > "$M/etc/apparmor.d/abstractions/passt"
}
passt_hooks; mkdir -p "$M/etc/apparmor.d/abstractions/passt.d"; echo 'include if exists <abstractions/passt.d>' >> "$M/etc/apparmor.d/abstractions/passt"
out=$(run "$POST" configure); D=$M/etc/apparmor.d/abstractions/passt.d/wilco-userns
check "an abstraction's drop-in folder gets our own file, and the profile reloads" "grep -qx 'userns,' $D && grep -q '^-r .*usr.bin.passt' $LOG && echo \"$out\" | grep -q 'allowed user namespaces for pasta'"
check "and the distro's own files are not edited" "[ \$(wc -l < $M/etc/apparmor.d/abstractions/passt) = 2 ] && [ ! -e $M/etc/apparmor.d/local ]"
run "$PRE" remove >/dev/null
check "prerm deletes the drop-in file only" "[ ! -e $D ] && [ -d $M/etc/apparmor.d/abstractions/passt.d ] && [ -e $M/etc/apparmor.d/usr.bin.passt ]"
passt_hooks; mkdir -p "$M/etc/apparmor.d/abstractions/passt.d"; out=$(run "$POST" configure)
check "a drop-in folder the abstraction does not include is not used" "[ ! -e $M/etc/apparmor.d/abstractions/passt.d/wilco-userns ] && echo \"$out\" | grep -q 'pasta does not start for an ordinary user'"
passt_hooks; out=$(run "$POST" configure)
check "with no hook at all nothing of the distro's is touched, and the plain line shows" "[ ! -e $M/etc/apparmor.d/local ] && [ \$(wc -l < $M/etc/apparmor.d/abstractions/passt) = 1 ] && echo \"$out\" | grep -q 'pasta does not start for an ordinary user'"
machine 1 1 1 0; out=$(run "$POST" configure); rc=$?
check "a pasta that still fails says so and exits 0" "[ $rc = 0 ] && echo \"$out\" | grep -q 'pasta does not start for an ordinary user'"
machine 1 1 1 none; out=$(run "$POST" configure)
check "no pasta installed: no pasta complaint" "! echo \"$out\" | grep -q 'pasta does not start'"

machine 1 1 1; echo old > "$M/etc/apparmor.d/wilco-bwrap"; run "$POST" configure >/dev/null
check "an upgrade refreshes our own profile" "cmp -s $M/etc/apparmor.d/wilco-bwrap $PROFILE && [ -e $LOG ]"

machine 1 0 1; run "$POST" configure >/dev/null; rc=$?
check "no apparmor_parser: installs cleanly, nothing copied" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; rm -r "$M/etc/apparmor.d"; run "$POST" configure >/dev/null; rc=$?
check "no /etc/apparmor.d: installs cleanly" "[ $rc = 0 ]"

machine 1 1 0; out=$(run "$POST" configure); rc=$?
check "a sandbox that still fails says so and exits 0" "[ $rc = 0 ] && echo \"$out\" | grep -q 'bwrap does not start for an ordinary user'"

machine 1 1 0; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; out=$(run "$POST" configure); rc=$?
check "another profile that leaves the sandbox broken is named, exit 0" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ] && echo \"$out\" | grep -q 'left it alone'"

machine 1 1 1; : > "$M/etc/apparmor.d/bwrap-userns-restrict"; out=$(run "$POST" configure)
check "another bwrap profile with a working sandbox says nothing about bwrap" "! echo \"$out\" | grep -q bwrap"

machine 1 1 1; run "$POST" abort-upgrade >/dev/null
check "postinst does nothing but on configure" "[ ! -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; run "$POST" configure >/dev/null; rm -f "$LOG"; run "$PRE" remove >/dev/null; rc=$?
check "prerm remove unloads and removes both shipped profiles" "[ $rc = 0 ] && [ ! -e $M/etc/apparmor.d/wilco-bwrap ] && [ ! -e $M/etc/apparmor.d/wilco-pasta ] && grep -q '^-R .*wilco-bwrap' $LOG && grep -q '^-R .*wilco-pasta' $LOG"

machine 1 1 1; run "$POST" configure >/dev/null; echo '# mine' >> "$M/etc/apparmor.d/wilco-bwrap"; run "$PRE" remove >/dev/null
check "prerm keeps a profile the owner edited" "[ -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 1 1; run "$POST" configure >/dev/null; run "$PRE" upgrade >/dev/null
check "prerm leaves the profile on upgrade" "[ -e $M/etc/apparmor.d/wilco-bwrap ]"

machine 1 0 1; run "$POST" configure >/dev/null; : > "$M/etc/apparmor.d/wilco-bwrap"; run "$PRE" remove >/dev/null; rc=$?
check "prerm without apparmor_parser exits 0" "[ $rc = 0 ]"

# a distro's pasta profile with a local include and no drop-in hook: the distro's local file is
# never touched (not created, not appended to), whether pasta works or not
ubuntu_pasta() {
  machine 1 1 1 "$1"; mkdir -p "$M/etc/apparmor.d/local"
  printf 'profile pasta /usr/bin/pasta {\n  include if exists <local/usr.bin.pasta>\n}\n' > "$M/etc/apparmor.d/usr.bin.pasta"
  L=$M/etc/apparmor.d/local/usr.bin.pasta
}
ubuntu_pasta 2; printf '# mine\n' > "$L"; cp "$L" "$M/local.before"; out=$(run "$POST" configure); rc=$?
check "the distro's local file is left untouched, and the plain line shows" "[ $rc = 0 ] && cmp -s $L $M/local.before && echo \"$out\" | grep -q 'pasta does not start for an ordinary user'"
ubuntu_pasta 2; run "$POST" configure >/dev/null
check "a local file that was not there is not created" "[ ! -e $L ]"
ubuntu_pasta 2; printf '# mine\n' > "$L"; run "$POST" configure >/dev/null; cp "$L" "$M/local.before"; run "$PRE" remove >/dev/null
check "prerm leaves the distro's local file alone too" "cmp -s $L $M/local.before"
ubuntu_pasta 2; printf 'userns,  # added by wilco\n' > "$L"; run "$PRE" remove >/dev/null
check "even a line that looks like the old marked one is not removed" "grep -q 'added by wilco' $L"
ubuntu_pasta 1; run "$POST" configure >/dev/null
check "a pasta profile that already lets pasta start is not touched" "[ ! -e $L ]"
# the drop-in goes only into a passt or pasta abstraction, never a shared one (base, nameservice...)
machine 1 1 1 2; mkdir -p "$M/etc/apparmor.d/abstractions/base.d" "$M/etc/apparmor.d/abstractions/passt.d"
printf 'profile passt /usr/bin/passt {\n  include <abstractions/base>\n  include <abstractions/passt>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"
printf 'include if exists <abstractions/base.d>\n' > "$M/etc/apparmor.d/abstractions/base"
printf 'include if exists <abstractions/passt.d>\n' > "$M/etc/apparmor.d/abstractions/passt"
run "$POST" configure >/dev/null
check "base.d is never written to, passt.d is" "[ -z \"\$(ls $M/etc/apparmor.d/abstractions/base.d)\" ] && [ -e $M/etc/apparmor.d/abstractions/passt.d/wilco-userns ]"
machine 1 1 1 2; mkdir -p "$M/etc/apparmor.d/abstractions/base.d"
printf 'profile passt /usr/bin/passt {\n  include <abstractions/base>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"
printf 'include if exists <abstractions/base.d>\n' > "$M/etc/apparmor.d/abstractions/base"
run "$POST" configure >/dev/null
check "with only a shared abstraction to write to, nothing is written" "[ -z \"\$(ls $M/etc/apparmor.d/abstractions/base.d)\" ]"
machine 1 1 0 2; mkdir -p "$M/etc/apparmor.d/abstractions/passt.d"
printf 'profile passt /usr/bin/passt {\n  include <abstractions/passt>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"
printf 'include if exists <abstractions/passt.d>\n' > "$M/etc/apparmor.d/abstractions/passt"
run "$POST" configure >/dev/null
check "the drop-in is for a pasta that AppArmor refused (here: it did)" "[ -e $M/etc/apparmor.d/abstractions/passt.d/wilco-userns ]"

machine 1 1 1 3; out=$(run "$POST" configure)
check "a pasta that fails with no AppArmor text says it could not check" "echo \"$out\" | grep -q 'could not check pasta (no network?)' && ! echo \"$out\" | grep -q 'does not start'"
# only AppArmor's refusal is amended, not any failure (offline, a container with no route)
machine 1 1 1 3; mkdir -p "$M/etc/apparmor.d/abstractions/passt.d"
printf 'profile passt /usr/bin/passt {\n  include <abstractions/passt>\n}\n' > "$M/etc/apparmor.d/usr.bin.passt"
printf 'include if exists <abstractions/passt.d>\n' > "$M/etc/apparmor.d/abstractions/passt"
run "$POST" configure >/dev/null
check "a pasta that fails for another reason is not amended" "[ ! -e $M/etc/apparmor.d/abstractions/passt.d/wilco-userns ]"
# prerm deletes a drop-in only while it is what postinst wrote
passt_hooks; mkdir -p "$M/etc/apparmor.d/abstractions/passt.d"; echo 'include if exists <abstractions/passt.d>' >> "$M/etc/apparmor.d/abstractions/passt"
run "$POST" configure >/dev/null; echo '# edited' >> "$M/etc/apparmor.d/abstractions/passt.d/wilco-userns"; run "$PRE" remove >/dev/null
check "prerm keeps a drop-in that was edited" "[ -e $M/etc/apparmor.d/abstractions/passt.d/wilco-userns ]"
printf 'userns,\n' > "$M/etc/apparmor.d/abstractions/passt.d/wilco"; run "$PRE" remove >/dev/null
check "prerm leaves a file of someone else's called wilco alone" "[ -e $M/etc/apparmor.d/abstractions/passt.d/wilco ]"
# leftovers of the package manager are not profiles
machine 1 1 1; echo 'profile pasta /usr/bin/pasta {' > "$M/etc/apparmor.d/usr.bin.pasta.dpkg-old"; run "$POST" configure >/dev/null
check "a .dpkg-old file does not stop ours" "cmp -s $M/etc/apparmor.d/wilco-pasta $PASTA_PROFILE"

[ "$fails" = 0 ] && echo "PASS: postinst and prerm" || { echo "$fails failed"; exit 1; }
