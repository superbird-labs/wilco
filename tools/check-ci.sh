#!/bin/sh
# Lints the CI workflows with actionlint, when it is installed.
cd "$(dirname "$0")/.." || exit 1
command -v actionlint >/dev/null 2>&1 || { echo "skipped: no actionlint"; exit 0; }
actionlint .github/workflows/*.yml && echo ok
