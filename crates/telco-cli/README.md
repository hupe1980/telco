# telco CLI

The `telco` command, for two kinds of people.

**Tariff authors** — the price book on its own, no services:

```bash
telco price check  pricebooks/example-fibre                # compile, run the golden tests
telco price rate   pricebooks/example-fibre --plan glasfaser-1000 --start 2026-10-01 --period 2026-11
telco price diff   old/example-fibre new/example-fibre     # who pays more, who less, by how much
telco price schema > pricebooks/schema.json                # completion and hover in the editor
```

**Integrators and operators** — the running services (`just dev`, or `just demo` with
`--edge http://localhost:9400`); the token comes from `TELCO_TOKEN` and is never printed:

```bash
telco demo                      # play a year through the APIs and prove every cent adds up
telco why <bill-id> [line]      # a sealed bill's lines with their „Warum?"
telco listen [--types bill]     # every event as it happens; --webhook to rehearse an endpoint
telco events list|schema        # the event contract and each type's JSON Schema
```

```bash
cargo install --path crates/telco-cli
```

Exit codes: `0` success, `1` a check failed, `2` the input was refused. `NO_COLOR` turns
colour off. See the [CLI documentation](https://hupe1980.github.io/telco/docs/cli/).
