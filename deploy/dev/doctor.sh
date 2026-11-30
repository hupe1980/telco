#!/usr/bin/env bash
# `just doctor` — what `just dev` and `just demo` need, and how to fix what is missing.
# `--quiet` prints only the problems. Bash 3.2 on purpose: it is the one macOS ships.
set -uo pipefail
quiet=false; [ "${1:-}" = --quiet ] && quiet=true
green=$'\e[32m' red=$'\e[31m' dim=$'\e[2m' off=$'\e[0m'
problems=0
ok()  { $quiet || printf '  %s✓%s %s\n' "$green" "$off" "$1"; }
bad() { printf '  %s✗%s %s %s— %s%s\n' "$red" "$off" "$1" "$dim" "$2" "$off"; problems=$((problems + 1)); }

$quiet || echo "telco doctor"
if command -v cargo >/dev/null; then ok "cargo $(cargo --version | cut -d' ' -f2)"; else bad "cargo" "install Rust: https://rustup.rs"; fi
if command -v node >/dev/null; then
  major=$(node -p 'process.versions.node.split(".")[0]')
  if [ "$major" -ge 22 ]; then ok "node $(node --version)"; else bad "node $(node --version)" "the Desk needs Node 22 or newer"; fi
else bad "node" "install Node 22+: https://nodejs.org (the Desk)"; fi
if command -v docker >/dev/null; then
  if docker info >/dev/null 2>&1; then ok "docker"; else bad "docker" "start Docker Desktop (or the docker daemon)"; fi
else bad "docker" "install Docker: https://docs.docker.com/get-docker/ (Postgres runs in it)"; fi
for port in 9401 9402 9403 9404 9405 9406 5179; do
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    bad "port $port is taken" "$(lsof -nP -iTCP:"$port" -sTCP:LISTEN | awk 'NR==2 {print $1" (pid "$2")"}') — stop it, or the earlier just dev"
  else ok "port $port free"; fi
done
pg_port=${TELCO_DEV_PG_PORT:-55432}
if lsof -nP -iTCP:"$pg_port" -sTCP:LISTEN >/dev/null 2>&1 && ! docker compose -f deploy/dev/compose.yaml ps -q postgres 2>/dev/null | grep -q .; then
  bad "port $pg_port is taken by something else" "set TELCO_DEV_PG_PORT to a free port"
else ok "port $pg_port for Postgres"; fi
[ "$problems" -eq 0 ] || { printf '%s%d to fix.%s\n' "$red" "$problems" "$off"; exit 1; }
$quiet || printf '%sReady.%s\n' "$green" "$off"
