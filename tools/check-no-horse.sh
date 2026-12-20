#!/bin/sh
# The horse is gone from the product. Fail if "horse" appears in a tracked file outside the places that must name it
# (docs, the changelog, CI and contributing notes that run this check, packaging aliases, the code and tests that migrate a Super Power Horse install and its pictures,
# and the approved art prompts in ui/dropdown/look/art/set/, the horse faces in look/set.js, tools/faces and look.spec).
# Also catches a split spelling such as "[Hh]orse" in a regex. `--selftest` checks the pattern itself.
PAT='horse|\]orse'
if [ "$1" = --selftest ]; then
  for s in horse Horse 'x[Hh]orse' 'a [Hh]orse'; do echo "$s" | grep -q -i -E "$PAT" || { echo "selftest: missed $s"; exit 1; }; done
  echo "x fox" | grep -q -i -E "$PAT" && { echo "selftest: false hit"; exit 1; }
  exit 0
fi
cd "$(dirname "$0")/.." || exit 2
bad=$(git ls-files -z | xargs -0 grep -I -i -l -E "$PAT" 2>/dev/null | grep -v -E \
  '^(docs/|\.github/|CONTRIBUTING\.md$|CHANGELOG\.md$|README\.md$|packaging/arch/|tools/migrate-desktop\.sh$|tools/check-no-horse\.sh$|tools/private-data\.sh$|tools/check-app\.sh$|tools/check-connect\.sh$|crates/wilco-core/src/folders\.rs$|crates/wilco/src/pictures\.rs$|crates/wilco/src/app\.rs$|crates/wilco/src/workshop\.rs$|crates/wilco/src/connect\.rs$|crates/wilco/src/settings\.rs$|ui/test/app\.spec\.mjs$|ui/dropdown/look/art/set/|ui/dropdown/look/set\.js$|tools/faces/|ui/test/look\.spec\.mjs$|crates/wilco/tests/cli\.rs$)')
# README may name it only in the migration paragraph
grep -i -E "$PAT" README.md | grep -v -i -E 'Super Power Horse|superpowerhorse\.horse|check-no-horse' | grep -q . && bad="$bad
README.md"
[ -z "$(echo "$bad" | tr -d '\n')" ] && exit 0
echo "horse left in:"; echo "$bad"; exit 1
