# Contributing

Thank you. telco is a toolkit — published crates and replaceable services — so a change
is welcome when it keeps both usable on their own.

## Start

```sh
just doctor   # what you need, and how to fix what is missing
just dev      # Postgres in Docker; contractd, billd and the Desk here, one log
just seed     # a year of bills to look at
just listen   # the events, as they happen
```

`just` with no arguments lists every recipe.

## Before you push

```sh
just ci        # format, clippy, purity, tests, docs, guards, sample books, site, licences
just test-db   # both services against PostgreSQL
just desk-check  # when you touched web/desk
```

CI runs the same, plus the demo in Docker.

## The rules the guards hold

- **The rating core is pure**: no clock, file, environment, network, hash order, `unsafe`
  or float in `crates/telco` (`just purity`).
- **Events are payload types.** Emit through `telco_events::Payload::of(&…)`; a new
  field is optional, a type is never renamed. Run `just schemas` and commit
  `schemas/` — a test fails when they are stale. No name, address, contact or
  amount in an event's data.
- **"Today" is the injected clock**, never the database's or the wall's
  (`check-sql-clock`); only `telco-service`'s `clock.rs` reads the wall clock.
- **Workflows pin actions to a commit SHA** (`check-actions`).
- **No planning ids in code** (`SR-…`, `FR-…`) and no pointers into local planning
  trees (`check-pointers`).
- **Every legal rule id is in the catalogue** with a primary source (`check-citations`).

## Features

A feature starts as a spec — user stories, requirements, a plan, tasks and a threat
model — built with Spec Kit and ThreatSpec. Small fixes need none of that — a test and a clear
commit message do.

## Licence

By contributing you agree that your contribution is dual-licensed under MIT and
Apache-2.0, as the project is.
