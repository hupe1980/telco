#!/usr/bin/env bash
# The validators the market uses, over the sample bills (just samples):
#   veraPDF  — PDF/UA-1 and PDF/A-3b on every PDF, also after the ZUGFeRD embed
#   KoSIT    — the XRechnung configuration over the UBL and the CII XML
#   Mustang  — the ZUGFeRD PDF as a whole (XML, PDF/A, the embedding)
# Each tool is pinned: the jars by SHA-256, checked before they run; veraPDF by image
# digest. Needs Java 17+ and Docker. Any failure stops with the file and the rule.
set -euo pipefail
pdf_only=false
if [ "${1:-}" = --pdf-only ]; then pdf_only=true; shift; fi
DIR=${1:-samples}
TOOLS=${TELCO_PROOF_TOOLS:-target/proof-tools}
mkdir -p "$TOOLS"
red=$'\e[31m' green=$'\e[32m' dim=$'\e[2m' off=$'\e[0m'
fail() { printf '%s✗ %s%s\n' "$red" "$*" "$off" >&2; exit 1; }
ok()   { printf '%s✓%s %s\n' "$green" "$off" "$*"; }

VERAPDF=verapdf/cli@sha256:c2ac9448973a56acd833c81441e38d2dca58ea26a2ce1621e9a32e85d3d2728f # 1.30.4
KOSIT_URL=https://github.com/itplr-kosit/validator/releases/download/v1.6.3/validator-1.6.3-standalone.jar
KOSIT_SHA=799e64befca97d4080e03608c80b85dd5a5ecc5f4ae4f35d1116ec2855b9a7c9
XR_URL=https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/download/v2026-08-31/xrechnung-3.0.2-validator-configuration-2026-08-31.zip
XR_SHA=2530cd107c414511c5d0462ec10f886910395abfca820db82e83d70bf01221a8
MUSTANG_URL=https://github.com/ZUGFeRD/mustangproject/releases/download/core-2.26.0/Mustang-CLI-2.26.0.jar
MUSTANG_SHA=42d7868cb68264874a7b8cab4c3587b03b23ccc7cd72373da917f66758bb9736

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
# Download once; verify every time, before anything runs.
fetch() {
  local url=$1 want=$2 file
  file="$TOOLS/${url##*/}"
  [ -s "$file" ] || curl -fsSL --retry 3 -o "$file" "$url" || fail "cannot download $url"
  local got; got=$(sha256 "$file")
  [ "$got" = "$want" ] || { rm -f "$file"; fail "$(basename "$file"): SHA-256 $got, expected $want — not run"; }
  echo "$file"
}

if ! "$pdf_only"; then
  [ -s "$DIR/SHA256SUMS" ] || fail "no sample bills in $DIR — just samples"
  kosit=$(fetch "$KOSIT_URL" "$KOSIT_SHA")
  xr_zip=$(fetch "$XR_URL" "$XR_SHA")
  mustang=$(fetch "$MUSTANG_URL" "$MUSTANG_SHA")
  ok "tools verified against their pinned SHA-256"
fi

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

if "$pdf_only"; then exit 0; fi

java -version >/dev/null 2>&1 || fail "Java 17+ is needed for KoSIT and Mustang"
xr="$TOOLS/xrechnung"; rm -rf "$xr"; mkdir -p "$xr"; unzip -q "$xr_zip" -d "$xr"
printf '%sveraPDF 1.30.4 · KoSIT 1.6.3 + XRechnung 3.0.2 (2026-08-31) · Mustang 2.26.0%s\n' "$dim" "$off"

# KoSIT: exit 0 means every file is acceptable; otherwise the number rejected.
out="$TOOLS/kosit-report"; rm -rf "$out"; mkdir -p "$out"
xmls=("$DIR"/*.xml)
[ "${#xmls[@]}" -gt 0 ] || fail "no e-invoices in $DIR"
java -jar "$kosit" -s "$xr/scenarios.xml" -r "$xr" -o "$out" -h "${xmls[@]}" >"$out/log.txt" 2>&1 \
  || { tail -30 "$out/log.txt"; fail "KoSIT rejected a sample e-invoice (reports in $out)"; }
ok "KoSIT XRechnung: ${#xmls[@]} e-invoices acceptable"

# Mustang: the ZUGFeRD PDF as a whole.
report=$(java -jar "$mustang" --action validate --no-notices --disable-file-logging --source "$DIR/zugferd.pdf" 2>&1) \
  || { echo "$report" | tail -30; fail "Mustang: zugferd.pdf is not valid"; }
echo "$report" | grep -q 'status="invalid"' && { echo "$report" | tail -30; fail "Mustang: zugferd.pdf is not valid"; }
ok "Mustang ZUGFeRD: zugferd.pdf valid"
