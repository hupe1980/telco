# portald

The stateless customer gateway on port 9406 serves one account-scoped API for billing, service status, objections, plan previews and the mailbox. It forwards the caller's bearer to the owning services. They authorize the request, calculate amounts and retain command receipts.

For a managed outage listed in the subscription's `outages`, fetch
`GET /api/v1/portal/subscriptions/{id}/outages/{case}`. To claim, send an
empty JSON object with `PUT` to the same URL plus `/claims/{request}`, using
a UUID for the request. Reuse the UUID after a lost reply. GET that claim URL to retrieve its original
channel, date and timestamp. A GET on the parent case returns its current
assessment and whether the credit was handed over.

| Setting | Purpose |
|---|---|
| `TELCO_ENVIRONMENT` | Defaults to `production`. Production requires HTTPS for owner connections outside loopback. The development Compose example uses the private Docker network. |
| `TELCO_LISTEN` | Listening address, normally `127.0.0.1:9406` locally |
| `TELCO_USAGED_URL` | Private usage service origin for account-scoped itemisation |
| `TELCO_BILLD_URL` | Private billing service origin |
| `TELCO_CONTRACTD_URL` | Private contract service origin |

`GET /api/v1/portal/openapi.yaml` serves the standalone contract. The operations listener (`TELCO_OPS_LISTEN`, default port 9506) serves `/livez`, `/readyz` and `/metrics`. Source outages are reported on the customer resources. The service needs no database. Use matching customer-scoped credentials at both owners. After seeding a local estate, `just portald` configures a selected demo account and starts the API.

[Integration guide](../../site/content/docs/portal-api.md) · [OpenAPI](openapi.yaml) · [Optional web components](../../web/selfcare)
