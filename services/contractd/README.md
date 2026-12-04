# contractd

The contract service on port 9401. It keeps customers, billing accounts, contracts, subscriptions, plan assignments and identifiers in its own PostgreSQL schema. Every change commits with an append-only fact and its event. Passes on an injected clock send renewal notices, record renewals and end contracts; the § 56 TKG renewal notice is served as HTML and PDF.

Its events (`de.telco.customer.*`, `billing-account.*`, `contract.*`, `subscription.*`, source `urn:telco:contractd`, or `<TELCO_SOURCE>/contractd`) reach every subscriber in order as CloudEvents signed per Standard Webhooks, and are readable on `GET /events`. billd is the first subscriber. contractd also emits the open-utility-stack role contracts `order@1`, `product-lifecycle@1` and `erasure@1`, and takes other systems' signed events on `POST /inbox`.

**Replace it with your CRM.** billd needs only those events and four reads (`/customers/{id}`, `/billing-accounts/{id}` with the IBAN masked, `/contracts/{id}`, `/subscriptions/{id}`). `just conformance contractd <url>` says whether yours fits.

```bash
just dev            # start the local services and the Desk
just demo-signup    # sign up a customer and seal October in billd
just test-db        # the integration tests, one fresh database each
```

Managed PostgreSQL needs `btree_gist` and `pg_trgm` in the `public` schema; the bundled database installs both. `GET /customers?q=…` returns up to 20 customers with their accounts; pass the returned `next` as `after` to continue.

[Configuration, API, events and passes](../../site/content/docs/services.md) · [HTTP contract](openapi.yaml)

| Task | Guide |
|---|---|
| Sell a tariff from a dated quote | [Selling](../../site/content/docs/selling.md) |
| Activate wholesale lines from S/PRI carrier updates | [Open-access provisioning](../../site/content/docs/open-access.md) |
| Record a missed installation or service visit and approve its credit (**Terminfälle**) | [Appointments](../../site/content/docs/appointments.md) |
| Take and approve a fibre outage claim (`PUT /outage-cases/{case}/claims/{request}`, `GET /outage-claims/{request}`) | [Service status and compensation](../../site/content/docs/service-status.md#resolve-a-total-fibre-outage) |
| Serve the customer service view, selective blocks and the cancellation form at `/kuendigen` | [Service status](../../site/content/docs/service-status.md) · [Customer portal](../../site/content/docs/selfcare.md) |
| Apply an approved agent plan change | [Review workflow](../../site/content/docs/agent-assistance.md) |
| Erase a former customer, or answer another system's `erasure@1` | [Erase a customer](../../site/content/docs/erasure.md) |
| Restore customers and contracts from a legacy snapshot | [Migration package](../../site/content/docs/migration-format.md) · [Cutover](../../site/content/docs/cutover.md) |

## Missed-appointment evidence

Register a visit at `POST /appointment-cases` with its UUID, subscription and evidence of the agreed fixed monthly fee. A named `field` credential reports visits for its bound cases as CloudEvents carrying the shared [`appointment@1`](../../schemas/profiles/README.md) profile under any event type; contractd routes by `dataschema` (`urn:open-utility-stack:appointment:1`), and `subject` and `data.client_reference` carry the case ID. Approval freezes the decision and publishes the case ID to billing.

## Cancellation form

Link the operator's visible **Verträge hier kündigen** control directly to `/kuendigen`; contractd serves a signed-out HTML form and a timestamped receipt there. Set `TELCO_CONFIRMATION_URL` and `TELCO_CONFIRMATION_TOKEN` (or `TELCO_CONFIRMATION_TOKEN_FILE`) to connect a transactional email adapter; without it, receipts stay queued. Commission the adapter before offering the public flow.
