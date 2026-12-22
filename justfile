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
ci: fmt-check lint purity test draft-check doc guards books assurance-check samples-check site-check deny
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

# Exercise the optional reply drafter with a scripted provider and temporary journal.
draft-check:
    cargo build --locked -p agentd
    python3 -B services/agentd/check.py "${CARGO_TARGET_DIR:-target}/debug/agentd"

# 📚 Rustdoc, warnings are errors
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# 🛡️ Repository guards (pointers, actions, citations, SQL clock, cents) with their must-fail fixtures
guards:
    cargo run -q -p xtask -- check-pointers
    cargo run -q -p xtask -- check-actions
    cargo run -q -p xtask -- check-citations
    cargo run -q -p xtask -- check-sql-clock
    cargo run -q -p xtask -- check-cents
    cargo run -q -p xtask -- check-neutral
    cargo test -q -p xtask
    python3 -B scripts/test-recovery.py
    python3 -B scripts/check-design.py
    python3 -B scripts/test-design.py

# Verify a signed synthetic evidence pack and its refusal cases with GnuPG.
assurance-check:
    cargo build --locked -p telco --bin telco
    python3 -B scripts/test-assurance.py "${CARGO_TARGET_DIR:-target}/debug/telco"

# 🧾 The sample documents are byte for byte the published ones
samples-check:
    cargo run -q -p telco-render --example samples -- --check samples

# 📒 Check every sample price book and grade the explanation cases with the CLI
books:
    cargo run -q -p telco -- price check pricebooks/example-api
    cargo run -q -p telco -- price check pricebooks/example-business
    cargo run -q -p telco -- price check pricebooks/example-fibre
    cargo run -q -p telco -- price check pricebooks/example-mobile
    cargo run -q -p telco -- price explain samples/explain --book pricebooks/example-fibre

# 🎬 The whole estate in Docker, a year of bills played, the Desk on http://localhost:9400
demo:
    #!/usr/bin/env bash
    set -euo pipefail
    dim=$'\e[2m' off=$'\e[0m'
    echo "${dim}› building and starting Postgres, konto, contractd, billd, usaged, chargingd, portald and the Desk (the first build takes a few minutes)${off}"
    docker compose up --build -d --wait --quiet-pull postgres konto contractd billd usaged chargingd portald desk >/dev/null 2>&1 \
      || { docker compose ps; docker compose logs --tail 30; echo "✗ the estate did not come up"; exit 1; }
    echo "${dim}› playing a year through the APIs${off}"
    docker compose --progress quiet run --rm --no-deps seed
    python3 -B deploy/konto/invoices.py --edge "http://$(docker compose port desk 9400)"
    python3 -B deploy/konto/topup.py --edge "http://$(docker compose port desk 9400)"
    desk_address=$(docker compose port desk 9400)
    portal_address=$(docker compose port portald 9406)
    echo "🎬 http://localhost:${desk_address##*:}   Kunden-API http://127.0.0.1:${portal_address##*:}/api/v1/portal/openapi.yaml   ${dim}just listen · telco --edge http://localhost:${desk_address##*:} why <bill> · just demo-down${off}"

# 🎬 Stop the demo and forget its data
demo-down:
    docker compose down -v

# 🩺 What just dev and just demo need, and how to fix what is missing
doctor:
    deploy/dev/doctor.sh

# 🚀 Postgres in Docker; the services and the Desk here, one log, one test clock (Ctrl-C stops)
dev:
    deploy/dev/up.sh

# 🌱 Play a year of bills into the running dev estate (just dev)
seed:
    TELCO_TOKEN=${TELCO_TOKEN:-dev-token-0123456789} cargo run -q -p telco -- demo

# 🧾 Let konto issue the invoices of the played year and print where a customer reads them
invoices:
    python3 -B deploy/konto/invoices.py

# 💶 Top up a prepaid balance at the bank through konto, then have the bank return it as fraud
topup:
    python3 -B deploy/konto/topup.py

# 👂 Follow contract, billing and usage events: just listen bill contract.ended
listen *types:
    #!/usr/bin/env bash
    set -euo pipefail
    # With the demo running, reach its feeds through the Desk edge.
    if address=$(docker compose port desk 9400 2>/dev/null); then export TELCO_EDGE=http://localhost:${address##*:}; fi
    args=()
    [ -n "{{types}}" ] && args=(--types "$(echo {{types}} | tr ' ' ',')")
    TELCO_TOKEN=${TELCO_TOKEN:-dev-token-0123456789} cargo run -q -p telco -- listen ${args[@]+"${args[@]}"}

# 🧾 The sample letter, itemisation and their SHA-256 (samples/): just samples, or just samples --check
samples *flag:
    cargo run -q -p telco-render --example samples -- {{flag}} samples

# 🔬 The validators over the samples, as CI runs them (needs Docker): veraPDF
proof:
    ./scripts/proof.sh samples

# 🧩 The playground's WebAssembly module (site/static/playground/telco.wasm), checked against the native build
wasm:
    cargo build -q -p telco-wasm --profile wasm --target wasm32-unknown-unknown
    mkdir -p site/static/playground
    cp target/wasm32-unknown-unknown/wasm/telco_wasm.wasm site/static/playground/telco.wasm
    node scripts/wasm-parity.mjs site/static/playground/telco.wasm

# 🧾 Regenerate schemas/events/v1/*.json and schemas/asyncapi.json from the payload types
schemas:
    cargo run -q -p telco -- events schema --out schemas/events/v1
    UPDATE_SCHEMAS=1 cargo test -q -p contractd --test asyncapi

# 🔗 Refresh schemas/profiles from a sibling open-utility-stack checkout
profiles stack="../open-utility-stack/contracts":
    cp {{stack}}/profiles/appointment@1.schema.json {{stack}}/profiles/appointment@1.example.json {{stack}}/profiles/appointment@1.invalid.json schemas/profiles/
    cp {{stack}}/profiles/erasure@1.schema.json {{stack}}/profiles/erasure@1.example.json {{stack}}/profiles/erasure@1.invalid.json {{stack}}/profiles/erasure@1.confirmation.example.json {{stack}}/profiles/erasure@1.confirmation.invalid.json schemas/profiles/
    cp {{stack}}/profiles/order@1.schema.json {{stack}}/profiles/order@1.example.json {{stack}}/profiles/order@1.invalid.json {{stack}}/profiles/product-lifecycle@1.schema.json {{stack}}/profiles/product-lifecycle@1.example.json {{stack}}/profiles/product-lifecycle@1.invalid.json schemas/profiles/
    cp {{stack}}/profiles/rated-charge@1.*json {{stack}}/profiles/bill-section@1.*json {{stack}}/profiles/account-holder@1.*json {{stack}}/profiles/payment-outcome@1.*json schemas/profiles/
    cp {{stack}}/common/money.schema.json schemas/profiles/common-money@1.schema.json
    cp {{stack}}/common/time.schema.json schemas/profiles/common-time@1.schema.json
    cp {{stack}}/common/reference.schema.json schemas/profiles/common-reference@1.schema.json

# 🎨 Refresh the shared design files from a sibling open-utility-stack checkout
design stack="../open-utility-stack/design":
    cp {{stack}}/stack.css {{stack}}/Icon.tsx web/desk/src/design/
    cp {{stack}}/stack.css {{stack}}/tokens.css {{stack}}/icons.svg web/selfcare/public/
    python3 -B scripts/check-design.py --write

# 🐘 Start PostgreSQL for development and the database tests (127.0.0.1:55432)
db-up:
    docker compose -f deploy/dev/compose.yaml up -d --wait postgres

# 🐘 Stop PostgreSQL
db-down:
    docker compose -f deploy/dev/compose.yaml down

# 🧹 Drop and recreate the dev databases, telco's and konto's (there are no migrations: a schema change needs this)
db-reset: db-up
    docker compose -f deploy/dev/compose.yaml rm -sf konto
    docker compose -f deploy/dev/compose.yaml exec -T postgres psql -q -U telco_owner -d postgres -c "DROP DATABASE IF EXISTS telco WITH (FORCE)" -c "DROP DATABASE IF EXISTS konto WITH (FORCE)" -c "CREATE DATABASE telco OWNER telco_owner"
    cat deploy/postgres/init.sql deploy/konto/init.sql | docker compose -f deploy/dev/compose.yaml exec -T postgres psql -q -U telco_owner -d telco 2>&1 | grep -v 'already exists' || true

# Rehearse a quarantined restore. Arguments are RPO and RTO in seconds.
[positional-arguments]
recovery rpo_seconds rto_seconds *options:
    #!/usr/bin/env bash
    set -euo pipefail
    image=$(mktemp)
    trap 'rm -f -- "$image"' EXIT
    for helper in postgres:17 python:3.13-slim; do
      docker image inspect "$helper" >/dev/null 2>&1 || docker pull "$helper" >&2
    done
    docker build --iidfile "$image" -f deploy/Dockerfile . >&2
    python3 -B scripts/check-recovery.py --image "$(cat "$image")" --rpo-seconds "$1" --rto-seconds "$2" "${@:3}"

# 🧪 Service integration against PostgreSQL: their tests, the walk across them, the conformance kit
test-db: db-up
    TELCO_TEST_DATABASE_URL=postgres://telco_owner:telco_owner@127.0.0.1:${TELCO_DEV_PG_PORT:-55432}/telco RUST_TEST_THREADS=4 cargo test -p telco-service -p contractd -p billd -p chargingd -p usaged -p telco-cutover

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

# 🧾 Sign up a customer on contractd (`just dev`), advance the estate’s test clocks, save October's lines and their explanation from billd
demo-signup:
    ./deploy/demo-signup.sh

# 🌐 Refresh the downloadable guides and schemas used by preview and release
site-assets: wasm
    #!/usr/bin/env bash
    set -euo pipefail
    assets=$(mktemp -d)
    trap 'rm -rf -- "$assets"' EXIT
    cargo run -q -p xtask -- docs-md "$assets"
    mkdir -p site/static/docs site/static/schemas/events
    rsync -rc --delete "$assets/docs/" site/static/docs/
    rsync -c "$assets/llms.txt" site/static/
    mkdir -p site/static/examples/assurance
    status=0
    cargo run -q -p telco -- evidence prepare samples/assurance/review.json samples/assurance/tariffs.json --out "$assets/assurance" || status=$?
    if [[ $status != 1 ]]; then echo "Expected the sample review to identify its missing clock record." >&2; exit 1; fi
    rsync -c "$assets/assurance/report.html" site/static/examples/assurance/
    rsync -c samples/assurance/review.json samples/assurance/tariffs.json site/static/examples/assurance/
    for name in package register report control; do rsync -c "samples/migration/$name.json" "site/static/examples/migration-$name.json"; done
    rsync -c deploy/operator.example.toml site/static/examples/
    mkdir -p site/static/examples/complaints
    rsync -c samples/complaints/{registry,crm,portal}.json site/static/examples/complaints/
    mkdir -p site/static/examples/dispatch
    rsync -c samples/dispatch/{snapshot,sender}.json site/static/examples/dispatch/
    rsync -rc --delete schemas/events/ site/static/schemas/events/
    rsync -c schemas/asyncapi.json site/static/schemas/
    mkdir -p site/static/schemas/profiles
    rsync -rc --delete --exclude README.md schemas/profiles/ site/static/schemas/profiles/
    rsync -c services/billd/openapi.yaml site/static/schemas/bill.openapi.yaml
    rsync -c services/agentd/openapi.yaml site/static/schemas/agent.openapi.yaml
    rsync -c services/contractd/openapi.yaml site/static/schemas/contract.openapi.yaml
    rsync -c services/usaged/openapi.yaml site/static/schemas/usage.openapi.yaml
    rsync -c services/portald/openapi.yaml site/static/schemas/portal.openapi.yaml

# 🌐 Build and validate the release artifact
site: site-assets
    #!/usr/bin/env bash
    set -euo pipefail
    set --
    if [[ -n ${TELCO_SITE_BASE_URL:-} ]]; then set -- --base-url "$TELCO_SITE_BASE_URL"; fi
    zola --root site build "$@" --output-dir "{{justfile_directory()}}/target/site" --force
    python3 scripts/check-site.py

# 🌐 Verify the assembled Pages release and check source links
site-check: site
    zola --root site check --skip-external-links
    python3 scripts/test-site.py

# 🌐 Serve the docs site locally
site-serve: site-assets
    #!/usr/bin/env bash
    set -euo pipefail
    preview_dir=$(mktemp -d)
    trap 'rm -rf -- "$preview_dir"' EXIT
    zola --root site serve --force --store-html --port "${TELCO_SITE_PORT:-1111}" --output-dir "$preview_dir/site"

# 🛡️ Licences, sources and bans
deny:
    cargo deny check licenses bans sources

# 🛡️ Known vulnerabilities
audit:
    cargo deny check advisories

# 🦀 Build on the MSRV
msrv:
    cargo +{{msrv}} check --workspace --all-targets

# Serve the headless API for a selected development account.
portald:
    deploy/selfcare/start.sh portald

# Serve a selected demo account through the loopback customer portal.
selfcare: selfcare-wasm
    deploy/selfcare/start.sh portal

# Verify the portal integration, customer components and both sides of the identity boundary.
selfcare-check: selfcare-wasm
    cargo test --locked -p portald
    cd web/selfcare && npm ci && npm run check
    python3 deploy/selfcare/check-edge.py


# Build the isolated bill verifier and check it against native rating evidence.
selfcare-wasm:
    cargo build --locked -q -p telco-wasm --features verifier --profile verifier --target wasm32-unknown-unknown
    cp target/wasm32-unknown-unknown/verifier/telco_wasm.wasm deploy/selfcare/telco.wasm
    node scripts/verify-wasm-parity.mjs deploy/selfcare/telco.wasm
