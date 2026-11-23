# telco — task runner (https://just.systems)
#
# `just` with no arguments lists every recipe.

set shell := ["bash", "-uc"]

# MSRV — keep in sync with `rust-version` in Cargo.toml and rust-toolchain.toml.
msrv := "1.94"

# 📋 List all recipes
default:
    @just --list

# ✅ Everything CI runs, in CI order
ci: fmt-check lint purity test doc guards books samples-check site-check deny
    @echo "✅ all checks passed"

# 🎨 Format the workspace
fmt:
    cargo fmt --all

# 🎨 Check formatting
fmt-check:
    cargo fmt --all -- --check

# 📎 Clippy, pedantic, warnings are errors
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# 🧊 The rating core reads no clock, file, environment or network; no hash order, unsafe or float
purity:
    cargo run -q -p xtask -- check-purity

# 🧪 Tests, doctests and properties
test:
    cargo test --workspace

# 🧪 Release-mode properties and the performance budget
test-release:
    cargo test --workspace --release -- --include-ignored

# 📚 Rustdoc, warnings are errors
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# 🛡️ Repository guards (pointers, citations) with their must-fail fixtures
guards:
    cargo run -q -p xtask -- check-pointers
    cargo run -q -p xtask -- check-actions
    cargo run -q -p xtask -- check-citations
    cargo run -q -p xtask -- check-sql-clock
    cargo test -q -p xtask

# 🧾 The sample bills are byte for byte the published ones
samples-check:
    cargo run -q -p telco-render --example samples -- --check samples

# 📒 Check every sample price book with the CLI
books:
    cargo run -q -p telco-cli -- price check pricebooks/example-fibre
    cargo run -q -p telco-cli -- price check pricebooks/example-mobile

# 🎬 The whole estate in Docker, a year of bills played, the Desk on http://localhost:9400
demo:
    #!/usr/bin/env bash
    set -euo pipefail
    dim=$'\e[2m' off=$'\e[0m'
    echo "${dim}› building and starting Postgres, contractd, billd and the Desk (the first build takes a few minutes)${off}"
    docker compose up --build -d --wait --quiet-pull postgres contractd billd desk >/dev/null 2>&1 \
      || { docker compose ps; docker compose logs --tail 30; echo "✗ the estate did not come up"; exit 1; }
    echo "${dim}› playing a year through the APIs${off}"
    docker compose --progress quiet run --rm --no-deps seed
    echo "🎬 http://localhost:${TELCO_PORT:-9400}   ${dim}just listen · telco --edge http://localhost:${TELCO_PORT:-9400} why <bill> · just demo-down${off}"

# 🎬 Stop the demo and forget its data
demo-down:
    docker compose down -v

# 🩺 What just dev and just demo need, and how to fix what is missing
doctor:
    deploy/dev/doctor.sh

# 🚀 Postgres in Docker; contractd, billd and the Desk here, one log, one test clock (Ctrl-C stops)
dev:
    deploy/dev/up.sh

# 🌱 Play a year of bills into the running dev estate (just dev)
seed:
    TELCO_TOKEN=${TELCO_TOKEN:-dev-token-0123456789} cargo run -q -p telco-cli -- demo

# 👂 Follow both services' events as they happen: just listen bill contract.ended
listen *types:
    #!/usr/bin/env bash
    set -euo pipefail
    # With the demo running, reach its feeds through the edge (the only port it publishes).
    if docker compose ps -q desk 2>/dev/null | grep -q .; then export TELCO_EDGE=http://localhost:${TELCO_PORT:-9400}; fi
    args=()
    [ -n "{{types}}" ] && args=(--types "$(echo {{types}} | tr ' ' ',')")
    TELCO_TOKEN=${TELCO_TOKEN:-dev-token-0123456789} cargo run -q -p telco-cli -- listen ${args[@]+"${args[@]}"}

# 🧾 The sample bills and their SHA-256 (samples/): just samples, or just samples --check
samples *flag:
    cargo run -q -p telco-render --example samples -- {{flag}} samples

# 🔬 The validators over the samples, as CI runs them (needs Java and Docker): veraPDF, KoSIT, Mustang
proof:
    ./scripts/proof.sh samples

# 🧩 The playground's WebAssembly module (site/static/playground/telco.wasm), checked against the native build
wasm:
    cargo build -q -p telco-wasm --profile wasm --target wasm32-unknown-unknown
    mkdir -p site/static/playground
    cp target/wasm32-unknown-unknown/wasm/telco_wasm.wasm site/static/playground/telco.wasm
    node scripts/wasm-parity.mjs site/static/playground/telco.wasm

# 🧾 Regenerate schemas/events/*.json and schemas/asyncapi.json from the payload types
schemas:
    cargo run -q -p telco-cli -- events schema --out schemas/events
    cargo run -q -p telco-cli -- events asyncapi > schemas/asyncapi.json

# 🐘 Start PostgreSQL for development and the database tests (127.0.0.1:55432)
db-up:
    docker compose -f deploy/dev/compose.yaml up -d --wait postgres

# 🐘 Stop PostgreSQL
db-down:
    docker compose -f deploy/dev/compose.yaml down

# 🧹 Drop and recreate the dev database (there are no migrations: a schema change needs this)
db-reset: db-up
    docker compose -f deploy/dev/compose.yaml exec -T postgres psql -q -U telco_owner -d postgres -c "DROP DATABASE IF EXISTS telco WITH (FORCE)" -c "CREATE DATABASE telco OWNER telco_owner"
    docker compose -f deploy/dev/compose.yaml exec -T postgres psql -q -U telco_owner -d telco < deploy/postgres/init.sql 2>&1 | grep -v 'already exists' || true

# 🧪 Both services against PostgreSQL: their tests, the walk across them, the conformance kit
test-db: db-up
    TELCO_TEST_DATABASE_URL=postgres://telco_owner:telco_owner@127.0.0.1:55432/telco RUST_TEST_THREADS=4 cargo test -p contractd -p billd

# 🖥️ The Desk alone on http://127.0.0.1:5179, its edge adding the dev token (just dev runs it too)
desk:
    cd web/desk && (test -d node_modules || npm ci) && TELCO_TOKEN=${TELCO_TOKEN:-dev-token-0123456789} npm run dev

# 🖥️ The Desk's gates: fresh API types, typecheck, lint, tests, build, bundle and edge guards
desk-check:
    cd web/desk && (test -d node_modules || npm ci) && npm run check

# 📸 The screenshots for the README and the docs (needs just dev and just seed)
screenshots:
    ./scripts/screenshots.sh

# ✅ Hold a running service to the boundary: just conformance contractd http://127.0.0.1:9401
conformance service url *args:
    cargo run -q -p telco-conformance -- {{service}} {{url}} --token ${TELCO_TOKEN:-dev-token-0123456789} {{args}}

# 🧾 Sign up a customer on contractd (`just dev`), move both clocks, save the bill from billd
demo-signup:
    ./deploy/demo-signup.sh

# 🌐 Build the docs site, its Markdown twins and llms.txt
site: wasm
    zola --root site build
    cargo run -q -p xtask -- docs-md
    mkdir -p site/public/schemas && cp -R schemas/events schemas/asyncapi.json site/public/schemas/

# 🌐 Check the docs site (links, templates)
site-check: wasm
    zola --root site check --skip-external-links

# 🌐 Serve the docs site locally
site-serve: wasm
    zola --root site serve

# 🛡️ Licences, sources and bans
deny:
    cargo deny check licenses bans sources

# 🛡️ Known vulnerabilities
audit:
    cargo deny check advisories

# 🦀 Build on the MSRV
msrv:
    cargo +{{msrv}} check --workspace --all-targets
