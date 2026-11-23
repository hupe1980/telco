# contractd

The contract service. It keeps customers, billing accounts, contracts, subscriptions,
plan assignments and identifiers in its own PostgreSQL schema. Every change commits
with an append-only fact and its event; the passes send renewal notices, record
renewals and end contracts on an injected clock; the § 56 TKG renewal notice is served
as HTML and PDF.

Its events — `de.telco.customer.*`, `billing-account.*`, `contract.*`,
`subscription.*`, source `urn:telco:contractd` — are delivered in order to every
subscriber as CloudEvents signed per Standard Webhooks, and readable on `GET /events`.
billd is the first subscriber.

**Replace it with your CRM.** billd needs only those events and four reads
(`/customers/{id}`, `/billing-accounts/{id}` with the IBAN masked, `/contracts/{id}`,
`/subscriptions/{id}`). `just conformance contractd <url>` says whether yours fits.

```bash
just dev            # contractd on 9401 and billd on 9402, one test clock
just demo-signup    # a customer here, October sealed in billd
just test-db        # the integration tests, one fresh database each
```

See [the services](https://hupe1980.github.io/telco/docs/services/) for configuration,
the API, problems, events, delivery, MCP and passes.
