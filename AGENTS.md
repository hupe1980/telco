# AGENTS.md

Instructions for coding agents working in this repository. People: see CONTRIBUTING.md.

## What this is

telco: telecom billing for operators in Germany, as a toolkit. Published crates
(`crates/telco` — pure rating and contract law; `crates/telco-events` — the event
contract; `crates/telco-render` — HTML, PDF, e-invoice) and replaceable services
(`services/contractd` on 9401, `services/billd` on 9402) built on an unpublished scaffold
(`crates/telco-service`). The Desk (`web/desk`, React) shows; the services decide.

## Commands

| Goal | Command |
|---|---|
| Everything CI runs | `just ci` |
| Database tests | `just test-db` |
| The estate here, one log | `just dev` (then `just seed`, `just listen`) |
| The estate in Docker | `just demo` → http://localhost:9400 |
| The Desk's gates | `just desk-check` |
| Event schemas and AsyncAPI after a payload change | `just schemas` |
| Docs site | `just site`, `just site-check` |

## Rules

- `crates/telco` stays pure: no I/O, clock, env, hash order, `unsafe` or float.
- Emit events only through `telco_events::Payload::of(&typed_payload)`. Data holds ids,
  states, dates and rule ids — never a name, address, contact or amount. After a payload
  change run `just schemas` and commit `schemas/`.
- A business date comes from the injected clock (`AppState::today()`), never `now()` in
  SQL or the wall clock.
- Each service owns its PostgreSQL schema (`services/*/migrations/schema.sql`); there are
  no migrations before 0.1 — change the schema directly, then `just db-reset`.
- Every route is in the service's `ROUTES` and `openapi.yaml`; tests hold them equal, and
  the role table (`telco_service::auth::forbidden`) against them.
- Problems are RFC 9457 with a stable `code`; user-facing text is German, code and docs
  English.
- Workflows pin actions to a 40-character SHA.
- No planning ids (`FR-`, `SR-`, `SC-`) in code or comments.
- Update the README and `site/content/docs/` with a change that a user sees.
