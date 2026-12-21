#!/usr/bin/env bash
# veraPDF over a directory of PDFs (just samples): PDF/UA-1 and PDF/A-3b on every file.
# The image is pinned by digest. Needs Docker. Any failure stops with the file and the rule.
set -euo pipefail
DIR=${1:-samples}
red=$'\e[31m' green=$'\e[32m' off=$'\e[0m'
fail() { printf '%s✗ %s%s\n' "$red" "$*" "$off" >&2; exit 1; }
ok()   { printf '%s✓%s %s\n' "$green" "$off" "$*"; }

VERAPDF=verapdf/cli@sha256:c2ac9448973a56acd833c81441e38d2dca58ea26a2ce1621e9a32e85d3d2728f # 1.30.4

# veraPDF: one run per flavour over every PDF; the text report says PASS or FAIL per file.
pdf_dir=$(cd "$DIR" && pwd)
shopt -s nullglob
pdfs=()
for file in "$pdf_dir"/*.pdf; do pdfs+=("/data/${file##*/}"); done
[ "${#pdfs[@]}" -gt 0 ] || fail "no PDFs in $DIR"
for flavour in ua1 3b; do
  report=$(docker run --rm -v "$pdf_dir:/data:ro" "$VERAPDF" --flavour "$flavour" --format text "${pdfs[@]}") || { echo "$report"; fail "veraPDF $flavour failed"; }
  echo "$report" | grep -q "^FAIL" && { echo "$report"; fail "veraPDF $flavour: a sample PDF does not conform"; }
  [ "$(echo "$report" | grep -c '^PASS')" -eq "${#pdfs[@]}" ] || { echo "$report"; fail "veraPDF $flavour: not every PDF was checked"; }
  label=PDF/A-3b; [ "$flavour" = ua1 ] && label=PDF/UA-1
  ok "veraPDF $label: ${#pdfs[@]} PDFs"
done
