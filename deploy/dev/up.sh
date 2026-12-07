#!/usr/bin/env bash
# `just dev` — the estate on this machine, for working on it.
#
# Postgres runs in Docker; the services and Desk run here, their logs in this
# terminal, one coloured prefix each. All services start on the same test date, the dev token,
# MCP on. Ctrl-C stops everything and keeps the database; `just db-reset` forgets it.
# Bash 3.2 on purpose: it is the one macOS ships.
set -euo pipefail
cd "$(dirname "$0")/../.."

bold=$'\e[1m' dim=$'\e[2m' off=$'\e[0m' red=$'\e[31m'
step() { printf '%s›%s %s\n' "$dim" "$off" "$*"; }
fail() { printf '%s✗ %s%s\n' "$red" "$*" "$off" >&2; exit 1; }

deploy/dev/doctor.sh --quiet || fail "fix the above, then run just dev again (just doctor re-checks)"

step "Postgres on 127.0.0.1:${TELCO_DEV_PG_PORT:-55432} (Docker)"
docker compose -f deploy/dev/compose.yaml up -d --wait postgres >/dev/null 2>&1 \
  || { docker compose -f deploy/dev/compose.yaml logs postgres | tail -20; fail "Postgres did not become healthy"; }

step "building the services and CLI"
cargo build -q -p portald -p usaged -p chargingd -p accountingd -p contractd -p billd -p telco
investigator_key=""
if [ -n "${AGENTD_MODEL:-}" ]; then
  cargo build -q -p agentd
  install -d -m 700 target/local-agentd
  export AGENTD_TOKEN="${AGENTD_TOKEN:-dev-investigator-desk-0123456789}"
  export AGENTD_BILLD_TOKEN="${AGENTD_BILLD_TOKEN:-dev-investigator-source-0123456789}"
  export AGENTD_JOURNAL="${AGENTD_JOURNAL:-target/local-agentd/runs.redb}"
  export TELCO_INVESTIGATION_BOOKS="${TELCO_INVESTIGATION_BOOKS:-example-fibre@2026-11}"
  investigator_key="; investigator investigator $AGENTD_BILLD_TOKEN"
fi
if [ ! -d web/desk/node_modules ]; then step "installing the Desk's packages"; (cd web/desk && npm ci --no-audit --no-fund >/dev/null); fi

# One prefix per process, in its colour, on every line.
prefix() { while IFS= read -r line; do printf '\e[%sm%-9s│\e[0m %s\n' "$2" "$1" "$line"; done; }

export TELCO_ENVIRONMENT=development \
  TELCO_API_KEYS="desk operator dev-token-0123456789; crm integration crm-token-0123456789 de.telco.contract.,de.telco.customer.; fieldlink field dev-fieldlink-token-0123456789" \
  TELCO_WEBHOOK_KEY=dev-webhook-key-0123456789-abcdef \
  TELCO_CLOCK=${TELCO_CLOCK:-test:2026-10-01} TELCO_OPERATOR=deploy/operator.example.toml TELCO_MCP=on \
  RUST_LOG=${RUST_LOG:-info,sqlx::postgres::notice=warn}
secret=dev-inbox-secret-0123456789-abcdef
database_url() { printf 'postgres://%s:%s@127.0.0.1:%s/telco' "$1" "$1" "${TELCO_DEV_PG_PORT:-55432}"; }

pids=()
stop() {
  trap - EXIT INT TERM
  printf '\n%s› stopping%s\n' "$dim" "$off"
  [ ${#pids[@]} -gt 0 ] && kill "${pids[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
  exit 0
}
trap stop EXIT INT TERM

TELCO_API_KEYS="$TELCO_API_KEYS; billd booking dev-posting-token-0123456789; bill-source billing-source dev-billing-source-0123456789; demo-support operator dev-support-operator-0123456789; fault-desk fault-desk dev-fault-desk-0123456789; ${TELCO_CUSTOMER_KEY:-}" \
TELCO_ACCOUNTINGD_URL=http://127.0.0.1:9404 TELCO_ACCOUNTINGD_TOKEN=dev-outage-receipt-0123456789 \
TELCO_LISTEN=127.0.0.1:9401 \
TELCO_DATABASE_URL=$(database_url contractd_app) \
TELCO_MIGRATION_URL=$(database_url contractd_owner) \
TELCO_SUBSCRIBERS=billd=http://127.0.0.1:9402/inbox TELCO_SUBSCRIBER_BILLD_SECRET=$secret \
  target/debug/contractd > >(prefix contractd 36) 2>&1 &
pids+=($!)
TELCO_LISTEN=127.0.0.1:9404 \
TELCO_API_KEYS="$TELCO_API_KEYS; billd booking dev-posting-token-0123456789; contractd outage-receipt dev-outage-receipt-0123456789; chargingd charging dev-charging-token-0123456789" \
TELCO_DATABASE_URL=$(database_url accountingd_app) \
TELCO_MIGRATION_URL=$(database_url accountingd_owner) \
  target/debug/accountingd > >(prefix accountingd 34) 2>&1 &
pids+=($!)
TELCO_ACCOUNTING_URL=http://127.0.0.1:9404 TELCO_BOOKING_TOKEN=dev-posting-token-0123456789 \
TELCO_API_KEYS="$TELCO_API_KEYS; dev-reviewer reviewer dev-reviewer-token-0123456789; usaged mediation dev-mediation-token-0123456789; courier reply-delivery dev-courier-token-0123456789; chargingd charging dev-charging-token-0123456789${investigator_key}; ${TELCO_CUSTOMER_KEY:-}" \
TELCO_LISTEN=127.0.0.1:9402 \
TELCO_DATABASE_URL=$(database_url billd_app) \
TELCO_MIGRATION_URL=$(database_url billd_owner) \
TELCO_SELFCARE_ORIGIN=http://127.0.0.1:9407 TELCO_PUBLIC_REPLAY_BOOKS=example-fibre@2026-11 TELCO_PRICEBOOKS=pricebooks TELCO_SOURCE_URL=http://127.0.0.1:9401 \
TELCO_SOURCE_TOKEN=dev-billing-source-0123456789 TELCO_INBOX_SECRETS=$secret \
  target/debug/billd > >(prefix billd 33) 2>&1 &
pids+=($!)
TELCO_LISTEN=127.0.0.1:9403 \
TELCO_API_KEYS="$TELCO_API_KEYS; exchange switch dev-switch-token-0123456789; ${TELCO_CUSTOMER_KEY:-}" \
TELCO_DATABASE_URL=$(database_url usaged_app) TELCO_MIGRATION_URL=$(database_url usaged_owner) \
TELCO_BILLD_URL=http://127.0.0.1:9402 TELCO_MEDIATION_TOKEN=dev-mediation-token-0123456789 \
TELCO_VOICE_PLAN=${TELCO_VOICE_PLAN:-samples/voice/numbering.toml} \
  target/debug/usaged > >(prefix usaged 35) 2>&1 &
pids+=($!)
TELCO_LISTEN=127.0.0.1:9405 \
TELCO_API_KEYS="$TELCO_API_KEYS; network charging-client dev-network-token-0123456789" \
TELCO_DATABASE_URL=$(database_url chargingd_app) \
TELCO_MIGRATION_URL=$(database_url chargingd_owner) \
TELCO_ACCOUNTING_URL=http://127.0.0.1:9404 TELCO_BILLD_URL=http://127.0.0.1:9402 \
TELCO_PRICEBOOKS=pricebooks TELCO_CHARGING_TOKEN=dev-charging-token-0123456789 \
  target/debug/chargingd > >(prefix chargingd 32) 2>&1 &
pids+=($!)
TELCO_LISTEN=127.0.0.1:9406 \
TELCO_BILLD_URL=http://127.0.0.1:9402 TELCO_CONTRACTD_URL=http://127.0.0.1:9401 \
  target/debug/portald > >(prefix portald 36) 2>&1 &
pids+=($!)
if [ -n "$investigator_key" ]; then
  target/debug/agentd > >(prefix agentd 34) 2>&1 &
  pids+=($!)
fi
(cd web/desk && TELCO_TOKEN=dev-token-0123456789 TELCO_DESK_REVIEWER_TOKEN=dev-reviewer-token-0123456789 TELCO_DESK_OPERATOR_TOKEN=dev-support-operator-0123456789 exec node_modules/.bin/vite --clearScreen false) > >(prefix desk 35) 2>&1 &
pids+=($!)

# Readiness is on each service's operations listener: the public port + 100.
for url in http://127.0.0.1:9503/readyz http://127.0.0.1:9504/readyz http://127.0.0.1:9501/readyz http://127.0.0.1:9502/readyz http://127.0.0.1:9505/readyz http://127.0.0.1:9506/readyz http://127.0.0.1:5179/; do
  for _ in $(seq 120); do curl -fsS -o /dev/null "$url" 2>/dev/null && break; sleep 0.25; done
  curl -fsS -o /dev/null "$url" 2>/dev/null || fail "$url did not come up — see the lines above"
done

cat <<BANNER

  ${bold}telco runs.${off}  Desk ${bold}http://127.0.0.1:5179${off}   contractd :9401   billd :9402   usaged :9403   accountingd :9404   chargingd :9405   portald :9406   token dev-token-0123456789
  ${dim}probes and metrics   ${off}:9501–:9506 /livez /readyz /metrics

  ${dim}a year of bills      ${off}just seed
  ${dim}watch the events     ${off}just listen
  ${dim}move the clock       ${off}the Desk's Zeitreise, or PUT /clock on contractd, accountingd, chargingd, then billd
  ${dim}stop                 ${off}Ctrl-C (the database stays; just db-reset forgets it)

BANNER
wait
