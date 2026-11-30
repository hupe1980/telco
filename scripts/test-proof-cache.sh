#!/usr/bin/env bash
# A modified cached validator must be discarded before any validator starts.
set -euo pipefail
cd "$(dirname "$0")/.."
cache=$(mktemp -d)
trap 'rm -rf -- "$cache"' EXIT
url=$(sed -n 's/^KOSIT_URL=//p' scripts/proof.sh)
jar="$cache/${url##*/}"
printf 'modified test fixture\n' > "$jar"
if TELCO_PROOF_TOOLS="$cache" bash scripts/proof.sh samples >"$cache/result" 2>&1; then
  echo "Modified validator was accepted" >&2
  exit 1
fi
test ! -e "$jar"
grep -Fq "SHA-256" "$cache/result"
grep -Fq "not run" "$cache/result"
