# Contributing

## Start

```sh
just doctor   # what you need, and how to fix what is missing
just dev       # Postgres and konto in Docker; the services and the Desk here, one log
just seed      # a year of bills to look at
just invoices  # konto issues that year's invoices
just listen    # the events, as they happen
```

If another project occupies port 55432, first `export TELCO_DEV_PG_PORT=55433`. `just` with no arguments lists every recipe.

## Before you push

```sh
just ci          # format, clippy, purity, tests, docs, guards, sample books, site, licences
just test-db     # service integration and cutover against PostgreSQL
just desk-check  # when you touched web/desk
just selfcare-check  # when you touched portald, web/selfcare or a customer journey
```

CI also runs the packaged services in Docker.

| When you change | Also run |
|---|---|
| Billing assurance (needs Python 3.11+ and GnuPG) | `just assurance-check` |
| Recovery | `just recovery 180 300 --verify` — [Recovery runbook](site/content/docs/recovery.md) |
| A private customer projection or portal operation | `cd web/desk && npm run gen:api` (source: `services/portald/contract.yaml`), then `just selfcare-check`; `just selfcare` shows the site with a seeded demo account |
| Switch call intake | `python3 scripts/check-usage-estate.py` (its own Compose project: month, itemisation, purge, replay) |
| The look of a screen | Component changes show up in the gallery (`/dev/gallery` under `just dev`); `just design` refreshes the shared design files from a sibling open-utility-stack checkout |
| A page a service serves itself | `UPDATE_PAGES=1 cargo test -p <service> --lib we_serve`, then `just selfcare-check`: its browser suite checks the page |
| An event payload | `just schemas`, then commit `schemas/` |

## The rules the guards hold

- **The rating core is pure**: no clock, file, environment, network, hash order, `unsafe`
  or float in `crates/telco-core` (`just purity`).
- **Events are payload types.** Emit through `telco_events::Payload::of(&…)`; a new
  field is optional, a type is never renamed. Run `just schemas` and commit
  `schemas/` — a test fails when they are stale. No name, address, contact or
  amount in an event's data.
- **"Today" is the injected clock**, never the database's or the wall's
  (`check-sql-clock`); only `telco-service`'s `clock.rs` reads the wall clock.
- **Cents come from `telco_core::money::minor_units`**, never `amount × 100` and a cast,
  which truncates a fraction of a cent (`check-cents`).
- **Screens take their look from the shared design**: the copies of `stack.css`, `Icon.tsx`
  and `icons.svg` are never edited; no raw colour, duration or font size in a component,
  and accessible names come from `web/desk/src/ui/names.ts` (`check-design`).
- **Workflows pin actions to a commit SHA** (`check-actions`).
- **Every legal rule id is in the catalogue** with a primary source (`check-citations`).

## Documentation

Edit the Zola sources in `site/content/`. Site recipes need Zola, rsync and Python 3.11+.

- `just site-serve` previews HTML live from a temporary directory; set `TELCO_SITE_PORT` for a second preview. `just site-assets` refreshes Markdown and schema downloads meanwhile.
- `just site-check` is the release check: it builds `target/site/` and verifies source links, canonical URLs, search, Markdown downloads, event schemas and the playground module. `python3 scripts/check-site.py` rechecks a built directory.
- The tariff playground: with a preview running and the Desk's npm dependencies installed, `cargo build -p telco`, then `node scripts/test-playground.mjs [URL]` checks every browser download against the native CLI, including a one-cent failure, keyboard and accessibility. Set `CHROME_PATH` for a system browser.
- To deploy, `TELCO_SITE_BASE_URL=https://docs.example.org/telco just site` and serve `target/site/` there (default origin `https://hupe1980.github.io/telco`).

## Licence

By opening a pull request, you license your contribution under the [Platform Contributor License Agreement](CLA.md).
