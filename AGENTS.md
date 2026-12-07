# AGENTS.md

Instructions for coding agents working in this repository. People: see CONTRIBUTING.md.

## What this is

telco: telecom billing for operators in Germany, as a toolkit. Published crates:
`crates/telco-core` (pure rating and contract law), `crates/telco-events` (the event
catalogue and envelope), `crates/telco-render` (HTML, PDF, e-invoice), `crates/telco` (the
`telco` CLI) and `crates/telco-service` (the service shell; its example is
`examples/notice.rs`). Published crates name no external stack (`check-neutral`); the
role contracts live in `services/contractd`. Replaceable services on the shell:
`contractd` 9401, `billd` 9402, `usaged` 9403, `accountingd` 9404, `chargingd` 9405,
the stateless customer gateway `portald` 9406 and the optional billing investigator
`agentd` 9408 (all under `services/`). The Desk (`web/desk`, React) and the customer kit
(`web/selfcare`, native web components, via portald) use separate edges. The services
authorize reads and decide commands.

## Commands

| Goal | Command |
|---|---|
| Everything CI runs | `just ci` |
| Database tests | `just test-db` |
| Isolated recovery rehearsal | `just recovery 180 300 --verify` (example RPO/RTO in seconds) |
| The estate here, one log | `just dev` (then `just seed`, `just listen`) |
| The estate in Docker | `just demo` → http://localhost:9400 |
| Customer portal and edge checks | `just selfcare-check` |
| The Desk's gates | `just desk-check` |
| Event schemas and AsyncAPI after a payload change | `just schemas` |
| Shared profiles from a sibling open-utility-stack | `just profiles` |
| Docs site | `just site`, `just site-check` |

## Rules

- `crates/telco-core` stays pure: no I/O, clock, env, hash order, `unsafe` or float.
- Emit events only through `telco_events::Payload::of(&typed_payload)`. Data holds ids,
  states, dates and rule ids — never a name, address, contact or amount. After a payload
  change run `just schemas` and commit `schemas/`.
- A business date comes from the injected clock (`AppState::today()`), never `now()` in
  SQL or the wall clock.
- Each stateful service owns its PostgreSQL schema (`services/*/migrations/schema.sql`); there are
  no migrations — change the schema directly, then `just db-reset`.
- Every route is in the service's `ROUTES` and `openapi.yaml`; tests hold them equal, and
  the role table (`telco_service::auth::forbidden`) against them.
- Problems are RFC 9457 with a stable `code`; user-facing text is German, code and docs
  English.
- Workflows pin actions to a 40-character SHA.
- No planning ids (`FR-`, `SR-`, `SC-`, `T0…`) in code or comments.
- Update the README and `site/content/docs/` with a change that a user sees.
