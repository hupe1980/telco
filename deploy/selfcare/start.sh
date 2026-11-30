#!/usr/bin/env bash
# Start the selected customer integration against a local development billing account.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${TELCO_SELFCARE_ACCOUNT:?Set the UUID of a development billing account}"
: "${TELCO_SELFCARE_TOKEN:?Set a private local customer credential}"

service=${1:?Choose portald or portal}
files=(-f compose.yaml)
case "$service" in
  portald) ;;
  portal)
    : "${TELCO_SELFCARE_PASSWORD:?Set a local sign-in password}"
    files+=(-f deploy/selfcare/compose.yaml)
    ;;
  *) exit 2 ;;
esac

# Applying a new customer key recreates the owners. Preserve the day reached by
# the demo seeder so that the restarted services calculate today's bill at the same date.
if [[ -z ${TELCO_CLOCK:-} ]] && [[ -n $(docker compose ps --status running -q desk) ]]; then
  desk_address=$(docker compose port desk 9400)
  today=$(curl -fsS --max-time 5 "http://127.0.0.1:${desk_address##*:}/api/contractd/clock" |
    python3 -c 'import datetime, json, sys; print(datetime.date.fromisoformat(json.load(sys.stdin)["today"]))')
  export TELCO_CLOCK="test:$today"
fi
export TELCO_CUSTOMER_KEY="portal customer:${TELCO_SELFCARE_ACCOUNT} ${TELCO_SELFCARE_TOKEN}"
docker compose "${files[@]}" up -d --wait --build "$service"
address=$(docker compose port portald 9406)
echo "OpenAPI: http://127.0.0.1:${address##*:}/api/v1/portal/openapi.yaml"
if [[ "$service" == portal ]]; then
  address=$(docker compose "${files[@]}" port portal 8090)
  echo "Kundenportal: http://127.0.0.1:${address##*:}"
fi
