# 🖥️ The Desk

The operator's screens over contractd and billd. **It shows; the services decide**:
every figure is a service's answer, every change a service's operation.

| View | Route |
|---|---|
| Eingang — held bills with their fix, deliveries behind | `/` |
| Konten — search by name or `KD-…` (⌘K anywhere) | `/konten?q=` |
| Konto — customer, payment, contracts as a line, bills, one timeline; move, invoice email | `/konten/$account` |
| Rechnung — the bill page as served, its facts, PDF, e-invoice, „Stornieren" | `/rechnungen/$bill` |
| Zeitreise — both test clocks, contractd first | `/zeitreise` |
| Preisbuch — books, plans, golden tests, two versions compared | `/preisbuch`, `/preisbuch/$ref?gegen=` |

## Run

```sh
just dev    # repository root: contractd 9401, billd 9402 and the Desk on http://127.0.0.1:5179
just demo   # or all of it in Docker, the built Desk behind Caddy on http://localhost:9400
```

The page calls `/api/contractd/*` and `/api/billd/*` on its own origin. The edge — the
Vite server here, [Caddyfile](Caddyfile) in a deployment — forwards them and adds the
token from `TELCO_TOKEN`. `/inbox` and `/mcp` are never routed.

## Deploy

```sh
npm ci && npm run build
TELCO_TOKEN=… CONTRACTD_URL=http://contractd:9401 BILLD_URL=http://billd:9402 caddy run
```

Put your sign-in in front of Caddy.

## Check

```sh
npm run check   # fresh API types, tsc, Biome, Vitest, build, guards
```

`npm run guards` builds with a token in the environment and fails if it reaches the
bundle; checks that both edges state the same content security policy and the same
routes, that the dev edge listens on 127.0.0.1, and that the bundle stays under 300 KB
gzipped. `npm run gen:api` regenerates `src/api/*.gen.ts` from
`services/*/openapi.yaml`.

| Path | What |
|---|---|
| `src/api/` | The typed clients, the problem type, what the Desk reads |
| `src/ui/` | Shell (navigation, business date, search), bits, dialogs |
| `src/views/` | One file per view |
| `src/test/` | Vitest with Testing Library, against a stubbed edge |
