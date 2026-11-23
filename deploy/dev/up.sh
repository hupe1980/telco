#!/usr/bin/env bash
# `just dev` — the estate on this machine, for working on it.
#
# Postgres runs in Docker; contractd, billd and the Desk run here, their logs in this
# terminal, one coloured prefix each. Both services on one test clock, the dev token,
# MCP on. Ctrl-C stops everything and keeps the database; `just db-reset` forgets it.
# Bash 3.2 on purpose: it is the one macOS ships.
set -euo pipefail
cd "$(dirname "$0")/../.."

bold=$'\e[1m' dim=$'\e[2m' off=$'\e[0m' red=$'\e[31m'
step() { printf '%s›%s %s\n' "$dim" "$off" "$*"; }
fail() { printf '%s✗ %s%s\n' "$red" "$*" "$off" >&2; exit 1; }

deploy/dev/doctor.sh --quiet || fail "fix the above, then run just dev again (just doctor re-checks)"

step "Postgres on 127.0.0.1:55432 (Docker)"
docker compose -f deploy/dev/compose.yaml up -d --wait postgres >/dev/null 2>&1 \
  || { docker compose -f deploy/dev/compose.yaml logs postgres | tail -20; fail "Postgres did not become healthy"; }

step "building contractd, billd and telco"
cargo build -q -p contractd -p billd -p telco-cli
if [ ! -d web/desk/node_modules ]; then step "installing the Desk's packages"; (cd web/desk && npm ci --no-audit --no-fund >/dev/null); fi

# One prefix per process, in its colour, on every line.
prefix() { while IFS= read -r line; do printf '\e[%sm%-9s│\e[0m %s\n' "$2" "$1" "$line"; done; }

export TELCO_ENVIRONMENT=development \
  TELCO_API_KEYS="desk operator dev-token-0123456789; crm integration crm-token-0123456789 contract,customer" \
  TELCO_WEBHOOK_KEY=dev-webhook-key-0123456789-abcdef \
  TELCO_CLOCK=${TELCO_CLOCK:-test:2026-10-01} TELCO_OPERATOR=deploy/operator.example.toml TELCO_MCP=on \
  TELCO_LOG=${TELCO_LOG:-info,sqlx::postgres::notice=warn}
secret=dev-inbox-secret-0123456789-abcdef
pg=postgres://%s:%s@127.0.0.1:55432/telco

pids=()
stop() {
  trap - EXIT INT TERM
  printf '\n%s› stopping%s\n' "$dim" "$off"
  [ ${#pids[@]} -gt 0 ] && kill "${pids[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
  exit 0
}
trap stop EXIT INT TERM

TELCO_LISTEN=127.0.0.1:9401 \
TELCO_DATABASE_URL=$(printf "$pg" contractd_app contractd_app) \
TELCO_MIGRATION_URL=$(printf "$pg" contractd_owner contractd_owner) \
TELCO_SUBSCRIBERS=billd=http://127.0.0.1:9402/inbox TELCO_SUBSCRIBER_BILLD_SECRET=$secret \
  target/debug/contractd > >(prefix contractd 36) 2>&1 &
pids+=($!)
TELCO_LISTEN=127.0.0.1:9402 \
TELCO_DATABASE_URL=$(printf "$pg" billd_app billd_app) \
TELCO_MIGRATION_URL=$(printf "$pg" billd_owner billd_owner) \
TELCO_PRICEBOOKS=pricebooks TELCO_SOURCE_URL=http://127.0.0.1:9401 \
TELCO_SOURCE_TOKEN=dev-token-0123456789 TELCO_INBOX_SECRETS=$secret \
  target/debug/billd > >(prefix billd 33) 2>&1 &
pids+=($!)
(cd web/desk && TELCO_TOKEN=dev-token-0123456789 exec node_modules/.bin/vite --clearScreen false) > >(prefix desk 35) 2>&1 &
pids+=($!)

for url in http://127.0.0.1:9401/health/ready http://127.0.0.1:9402/health/ready http://127.0.0.1:5179/; do
  for _ in $(seq 120); do curl -fsS -o /dev/null "$url" 2>/dev/null && break; sleep 0.25; done
  curl -fsS -o /dev/null "$url" 2>/dev/null || fail "$url did not come up — see the lines above"
done

cat <<BANNER

  ${bold}telco runs.${off}  Desk ${bold}http://127.0.0.1:5179${off}   contractd :9401   billd :9402   token dev-token-0123456789

  ${dim}a year of bills      ${off}just seed
  ${dim}watch the events     ${off}just listen
  ${dim}move the clock       ${off}the Desk's Zeitreise, or PUT /clock on contractd, then billd
  ${dim}stop                 ${off}Ctrl-C (the database stays; just db-reset forgets it)

BANNER
wait
