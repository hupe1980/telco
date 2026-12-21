#!/usr/bin/env bash
# Screenshots for the README and the docs: the Desk's views, each as a full image and a
# 640 px thumbnail in site/static/screenshots/.
#
# Needs the estate with a played year and the Desk's dev edge:
#   just db-reset && just dev        # the services and the Desk on a test clock
#   just seed                        # a year of closed months, handed to the account system
#   just screenshots
set -euo pipefail
DESK=${TELCO_DESK:-http://127.0.0.1:5179}
OUT=${TELCO_SCREENSHOTS:-site/static/screenshots}
case "$OUT" in /*) ;; *) OUT="$PWD/$OUT" ;; esac
# Published for good, so only from the demo: a real estate has no test clock.
curl -fsS -o /dev/null "$DESK/api/billd/clock" || { echo "no Desk edge at $DESK (just dev), or no test clock" >&2; exit 1; }
CHROME=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
command -v jq >/dev/null || { echo "screenshots need jq" >&2; exit 1; }
[ -x "$CHROME" ] || command -v "$CHROME" >/dev/null || { echo "set CHROME to a Chrome or Chromium binary" >&2; exit 1; }
mkdir -p "$OUT"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
api() { curl -fsS "$DESK/api/$1"; }

# shot NAME URL WIDTH HEIGHT [dark]
shot() {
  local flags=(--headless=new --hide-scrollbars --disable-gpu --no-first-run --no-default-browser-check
    --user-data-dir="$work/chrome" --virtual-time-budget=6000 --window-size="$3,$4"
    --screenshot="$OUT/$1.png")
  # Light unless asked: headless follows the system's theme otherwise.
  if [ "${5:-}" = dark ]; then flags+=(--force-dark-mode --blink-settings=preferredColorScheme=0)
  else flags+=(--blink-settings=preferredColorScheme=1); fi
  rm -f "$OUT/$1.png"
  # Chrome's exit code is unreliable in headless mode; the file is the proof.
  "$CHROME" "${flags[@]}" "$2" >/dev/null 2>&1 || true
  [ -s "$OUT/$1.png" ] || { echo "no screenshot of $2" >&2; exit 1; }
  thumb "$1"
}
# The thumbnail: the top of the image at 16:10, 640 px wide (Chrome crops it).
thumb() {
  local img="display:block;width:640px;height:400px;object-fit:cover;object-position:top"
  printf '<body style="margin:0;width:640px;height:400px;overflow:hidden;background:#d9dee3"><img src="%s" style="%s"></body>' \
    "file://$OUT/$1.png" "$img" > "$work/thumb.html"
  "$CHROME" --headless=new --hide-scrollbars --force-device-scale-factor=1 --user-data-dir="$work/chrome" \
    --allow-file-access-from-files --window-size=640,400 --screenshot="$OUT/$1.thumb.png" "file://$work/thumb.html" >/dev/null 2>&1 || true
  [ -s "$OUT/$1.thumb.png" ] || { echo "no thumbnail of $1" >&2; exit 1; }
}

# The account and bill to show: the first demo customer and their first month.
account=$(api "contractd/customers?q=Anna" | jq -r '.items[0].accounts[0].id')
[ "$account" != null ] || { echo "no demo customer: run just seed first" >&2; exit 1; }
bill=$(api "billd/billing-accounts/$account/bills" | jq -r '[.[] | select(.kind=="invoice")][0].id')
held=$(api "billd/holds" | jq -r '.items[0].billing_account // empty')
book=$(api "billd/price-books" | jq -r '[.[] | select(.id=="example-fibre")] | sort_by(.version) | last.reference')
older=$(api "billd/price-books" | jq -r '[.[] | select(.id=="example-fibre")] | sort_by(.version) | if length > 1 then .[-2].reference else empty end')

echo "the Desk …"
shot desk-eingang "$DESK/" 1280 800
shot desk-konto "$DESK/konten/$account" 1280 1500
shot desk-rechnung "$DESK/abrechnungen/$bill" 1280 1100
# The explanation view: the first line that carries a contract date, opened, by the page's
# own address, so the image needs no click.
line=$(api "billd/bills/$bill/explanation" | jq -r '[.lines[] | select(any(.claims[]?; .kind=="proration"))][0].line // 1')
shot desk-warum-light "$DESK/abrechnungen/$bill?warum=$line" 1440 900
shot desk-warum-dark "$DESK/abrechnungen/$bill?warum=$line" 1440 900 dark
shot desk-zeitreise "$DESK/zeitreise" 1280 640
shot desk-webhooks "$DESK/webhooks" 1280 900
shot desk-neukunde "$DESK/neukunde" 1280 1000
if [ -n "$older" ]; then
  shot desk-preisbuch "$DESK/preisbuch/$book?gegen=$older" 1280 1300
else
  shot desk-preisbuch "$DESK/preisbuch/$book" 1280 900
fi
[ -n "$held" ] || echo "note: nothing held, so Eingang shows the calm empty state"
ls -1 "$OUT"
