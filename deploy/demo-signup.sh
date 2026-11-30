#!/usr/bin/env bash
# Signs up a fibre customer on contractd (`just dev`), advances the test clocks — contractd
# first, which delivers the contract facts to billd — and saves October's bill from billd
# as HTML and PDF (to $TELCO_DEMO_OUT, default the current directory).
set -euo pipefail
CONTRACTS=${TELCO_CONTRACTD:-http://127.0.0.1:9401}
BILLS=${TELCO_BILLD:-http://127.0.0.1:9402}
BOOKS=${TELCO_ACCOUNTING_URL:-http://127.0.0.1:9404}
USAGE=${TELCO_USAGED_URL:-http://127.0.0.1:9403}
QUOTA=${TELCO_CHARGING_URL:-http://127.0.0.1:9405}
AUTH="Authorization: Bearer ${TELCO_TOKEN:-dev-token-0123456789}"
post() { curl -fsS -X POST "$CONTRACTS$1" -H "$AUTH" -H 'content-type: application/json' -d "$2"; }
clock() { curl -fsS -X PUT "$1/clock" -H "$AUTH" -H 'content-type: application/json' -d "{\"today\":\"$2\"}"; }
# The first UUID-shaped "id" of an answer: the object itself, or the first list item.
id() { grep -o '"id":"[0-9a-f-]\{36\}"' | head -1 | cut -d'"' -f4; }

customer=$(post /customers '{"name":"Erika Mustermann","street":"Hauptstr. 1","postcode":"12345","city":"Musterstadt","consumer":true,"salutation":"sie"}' | id)
account=$(post /billing-accounts "{\"customer\":\"$customer\"}" | id)
contract=$(post /contracts "{\"customer\":\"$customer\",\"billing_account\":\"$account\",\"start\":\"2026-10-01\",\"initial_months\":24,\"notice_months\":1,\"renews\":true,\"summary_before_conclusion\":false}" | id)
post "/contracts/$contract/approval" '{"approved_on":"2026-10-03"}' >/dev/null
subscription=$(post "/contracts/$contract/subscriptions" '{"product":"Glasfaser 1000","plan":"glasfaser-1000","book_version":"example-fibre@2026-11"}' | id)
post "/subscriptions/$subscription/activation" '{"on":"2026-10-05"}' >/dev/null
curl -fsS "$CONTRACTS/contracts/$contract" -H "$AUTH"; echo
echo "contractd: $(clock "$CONTRACTS" 2026-10-05)"
clock "$BOOKS" 2026-10-05 >/dev/null
clock "$QUOTA" 2026-10-05 >/dev/null
clock "$BILLS" 2026-10-05 >/dev/null
clock "$USAGE" 2026-10-05 >/dev/null
bills=$(curl -fsS "$BILLS/billing-accounts/$account/bills" -H "$AUTH")
bill=$(echo "$bills" | id)
number=$(echo "$bills" | grep -o '"number":"[^"]*"' | head -1 | cut -d'"' -f4)
out=${TELCO_DEMO_OUT:-.}
curl -fsS "$BILLS/bills/$bill/html" -H "$AUTH" -o "$out/$number.html"
curl -fsS "$BILLS/bills/$bill/pdf" -H "$AUTH" -o "$out/$number.pdf"
echo "$number → $out/$number.html and $out/$number.pdf"
