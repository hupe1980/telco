+++
title = "Webhook delivery"
description = "Register an endpoint, verify signatures, inspect delivery attempts and replay missed events."
weight = 97

[extra]
topic = "Connect systems"
+++

Each integration registers its own webhook with its own key, tests it, sees what was
delivered and replays what it missed, without an operator or a restart.

Register on **contractd** (`:9401`) for customers, contracts and subscriptions, on
**billd** (`:9402`) for bills; the calls are the same on both. Rotating the caller's key
under the same name keeps the webhook's secret, cursor and history.
[Rotate an API credential](@/docs/services.md#rotate-an-api-credential)

## 1. Register

```sh
curl -sS https://contractd.example/webhooks \
  -H "Authorization: Bearer $CRM_KEY" -H "Content-Type: application/json" \
  -H "Idempotency-Key: crm-webhook-1" \
  -d '{"name":"crm","url":"https://crm.example/telco","types":["contract","customer.moved"]}'
```

```json
{
  "name": "crm",
  "url": "https://crm.example/telco",
  "types": ["de.telco.contract.*", "de.telco.customer.moved"],
  "owner": "crm",
  "secret": "whsec_…",
  "note": "the secret is shown once; telco_events::webhook::verify checks deliveries with it"
}
```

- **The secret is shown once.** Store it where your receiver reads it. It is derived
  from `TELCO_WEBHOOK_KEY`, the service, the name and the creation time; nothing secret
  is stored. Re-creating the webhook gives a new one.
- **It starts at registration.** The webhook receives what happens from then on; to fetch the
  history, [replay](#4-replay) from `0`.
- **Types** are up to 20 patterns: a bare aggregate (`contract`) means all its types;
  empty means every type the key's own patterns allow.
- **Only public `https` URLs.** Outside development, a URL that is not `https`, carries
  credentials, or names `localhost`, a private, loopback, link-local or CGNAT address or
  an internal single-label host is refused (`422 webhook.url-forbidden`). The resolved
  address is checked again at every delivery.
- A key owns at most 20 webhooks. A `read` key may not create one.

## 2. Test

```sh
curl -sS -X POST https://contractd.example/webhooks/crm/test -H "Authorization: Bearer $CRM_KEY"
```

```json
{ "delivered": true, "status": 204, "error": null, "ms": 41 }
```

The ping is a real, signed delivery of type `de.telco.test.ping` with
`data: {"webhook": "crm"}`. It is never on the feed and does not move the cursor.

## 3. Watch

`GET /webhooks/crm` shows `pending`, `attempts`, `last_error` and `paused`;
`GET /webhooks/crm/deliveries?limit=50` the last attempts, newest first:

```json
[
  { "seq": 812, "type": "de.telco.contract.ended", "at": "2026-11-20T06:00:03Z", "status": 204, "error": null, "ms": 38 },
  { "seq": 811, "type": "de.telco.contract.renewed", "at": "2026-11-20T06:00:02Z", "status": 503, "error": null, "ms": 12 }
]
```

An attempt without an answer names `timeout`, `connect` or `address-not-public` (nothing
was sent). Attempts are kept 30 days. A failing receiver is retried after 1 s, doubling
to 5 min, in order. `410 Gone` pauses the webhook until a replay.

## 4. Replay

```sh
curl -sS -X POST https://contractd.example/webhooks/crm/replay \
  -H "Authorization: Bearer $CRM_KEY" -H "Content-Type: application/json" -d '{"after": 800}'
```

Everything after feed position `800` (a page's `next`) is delivered again, in order;
`{"after": 0}` sends the whole history. A replay only moves the cursor back, never
forward, and un-pauses the webhook. Delivery is at least once: de-duplicate on `source`
and `id`.

## 5. Receive

Every delivery is one CloudEvents envelope ([Events](@/docs/events.md)), signed per
[Standard Webhooks](https://www.standardwebhooks.com): `webhook-id`, `webhook-timestamp`,
`webhook-signature`. In Rust:

```rust,ignore
let secrets = [telco_events::webhook::Secret::parse(&std::env::var("CRM_WEBHOOK_SECRET")?)?];
telco_events::webhook::verify(&secrets, |h| headers.get(h).map(str::to_owned), &body, now_unix)?;
```

Any Standard Webhooks library verifies it too. Answer `2xx` quickly and work afterwards.
To rehearse before your endpoint exists:

```sh
telco listen --webhook 127.0.0.1:9199 --secret whsec_…
```

`telco listen --subscribe` registers a webhook pointing at itself and deletes it when it
ends ([CLI](@/docs/cli.md)).

## 6. Delete

`DELETE /webhooks/crm` stops deliveries and forgets the cursor and the log.

## Who sees what

| Key role | Webhooks |
|---|---|
| `operator` | All of them, including the subscribers configured on the service (`TELCO_SUBSCRIBERS`, read-only here) |
| `integration` | Only its own; another key's webhook is `404` |
| `read` | Lists and reads its own; creates none |

Calls are logged with the key's name, never a secret or event data. Every event's
contract is in the [AsyncAPI document](../../schemas/asyncapi.json).
