+++
title = "Operate prepaid accounts"
description = "Run prepaid balances in chargingd: enroll subscriptions, top up from bank transfers, handle returned payments and cap monthly spending during use."
weight = 96

[extra]
topic = "Operate the services"
+++

chargingd keeps the prepaid balance and its monthly spend limit, because money must be reserved while a customer uses the service; payments arrive from [the account system](@/docs/account-system.md) by themselves. A customer tops up €20 and sets a €5 monthly spend limit. Their first €3.20 of metered usage leaves €16.80 available. Another €1.80 reaches the limit with €15 still in the wallet. If a further €0.60 of usage arrives before the network restricts service, the operator covers it.

| After | Available | Customer spend this month | Operator coverage |
|---|---:|---:|---:|
| Top-up | €20.00 | €0.00 | €0.00 |
| First usage | €16.80 | €3.20 | €0.00 |
| Limit reached | €15.00 | €5.00 | €0.00 |
| Late usage | €15.00 | €5.00 | €0.60 |

With [online charging](@/docs/online-charging.md), the customer statement distinguishes the balance, what is reserved for live sessions and what is still available. A reservation protects both funds and monthly headroom; rated usage from elsewhere uses only the remaining headroom. When a session reports consumption, the paid part is taken from the balance and the unused hold released. A reversal or lower cap that would invalidate a live hold returns `prepaid.online-budget`: retry once the session has ended.

## The money and the balance

The payment belongs in [the account system](@/docs/account-system.md), the balance in telco:

1. billd registers the balance's RF reference at the account system, for the contract `telco:prepaid/<account>`, as soon as the balance exists.
2. The customer transfers money with that reference, from any bank account. The account system books the payment for this contract only: no fee and no other invoice can use it up.
3. telco learns of the payment within seconds of its booking, reads the amount and raises the balance. A payment counts once, however often it is reported.
4. After the month, billd hands over what the balance has paid as one line, `guthaben/<account>/<month>/<n>`, on the same contract. The invoice carries it with its VAT, and the payment from step 2 settles it.
5. If a late record changes the month, the difference follows as a correction. What the operator covered is never handed over.

So the account system's reserved credit is telco's balance plus the use that is not invoiced yet.

## Open and fund a wallet

1. Open **Konto → Prepaid-Guthaben → Prepaid einrichten** in the Desk. Select the account's active subscriptions and the gross monthly limit. Start with a clean service month. The subscriptions share both funds and limit.
2. Give the payer the RF reference shown there and the bank account of the account system. The balance rises by itself once the transfer is booked.
3. If a payment came without the reference, assign it to the contract `telco:prepaid/<account>` in the account system: it then arrives like any other. For money that is not in the account system at all, choose **Aufladung erfassen** and enter payment, amount and date, or send `account`, `payment`, `amount_cents` and `date` to `POST /prepaid/top-ups` on chargingd. Do not do both.
4. Use **Monatslimit ändern** for an authorized change. Enter the new limit and a reason. A top-up leaves the month's spend intact.

### When a balance ends

After the last invoice, release what is left of the payments in the account system (konto: **Freigeben**). It then settles other open items or is paid out. Do not release a payment while the customer still uses the balance: telco goes on counting it.

### Take back a returned payment

When the bank returns a top-up, or a clerk takes one back in the account system (konto: **Zurücknehmen**), telco takes it off the balance by itself, on the day it was returned, by what that payment brought, and names the reason in the history the customer reads: „Von der Bank zurückgebucht: Verdacht auf Betrug (FRAD)". For a top-up entered by hand, open **Aufladung zurückbuchen** (the customer sees the reason you give), or send its name with `account`, `date` and `reason` to `POST /prepaid/reversals`. With the demo running, `just topup` plays a transfer and its return through konto. telco removes at most what is available. What was already spent is a shortfall: it stops further spending until someone has reviewed it. A later top-up stays in the wallet meanwhile.

Once the loss is decided, use **Fehlbetrag klären** and record the decision. Through the API, read `shortfall_review` and `shortfall_cents` from the operator's view of the wallet and send the review UUID as `id` with `account`, `shortfall_cents`, `date` and `reason` to `POST /prepaid/shortfall-resolutions`. The limit and the available funds still decide whether to release the service.

## Read the customer statement

Serve chargingd's `GET /prepaid/wallets/{id}/html` behind the customer portal. The portal authenticates the customer and supplies a server-side `customer:<account-uuid>` credential. The read-only statement shows funds, monthly spend, recent movements, when usage was last rated, and the latest requested and confirmed network actions. The same path without `/html` returns JSON.

billd applies the enrolled tariff and its allowances to cumulative usage for the service month. Later records can change the cumulative price; each revision records the funding decision. Fixed recurring charges are part of the monthly lines as usual. A later service record or a backdated plan change produces a new revision. Support can use a `read` credential for `GET /prepaid/ratings/{id}` on billd, with the evidence ID from the movement, to see the measured records, dated plan, tariff hashes, gross rating and allocation.

## Connect the network

Use a dedicated `prepaid-oss` credential to poll chargingd's `GET /prepaid/proposals`. Pass the last returned account UUID as `?after=<uuid>` to get the next page, and start from the beginning after each sweep. Persist the highest applied revision per account. Apply a proposal only to its listed chargeable subscriptions and preserve emergency access. Send `PUT /prepaid/proposals/{id}/ack` with `{"outcome":"confirmed"}` after applying the command. Use `failed` when delivery fails. A retry retains the proposal identity.

The account can have a pending release while its latest confirmed network state is restricted. The wallet page shows both. Monthly headroom renews on the operator's Berlin billing calendar. Empty credit or an unresolved shortfall can keep the restriction in place.

## Monitor balances and disputes

Read billd's `GET /prepaid/rating-metrics` for source lag in days, pending deliveries and the 95th percentile of elapsed delivery time. Read chargingd's `GET /prepaid/metrics` for outstanding network commands, acknowledgement latency, exposure and bill-shock disputes. Record an independently opened dispute once with `PUT /prepaid/wallets/{id}/disputes/{case_id}`. The monthly rate divides unique cases opened in the month by all accounts enrolled by month end, then multiplies by 1,000. The report retains both counts.

The five-second target covers recording an accepted rating update and making any proposal available; upstream feed delay and network acknowledgement are measured separately. [3GPP charging architecture and principles, section 4.3](https://www.etsi.org/deliver/etsi_ts/132200_132299/132240/18.06.00_60/ts_132240v180600p.pdf)

To measure the latency, send one account's usage over HTTP for 30 seconds at the rate in `TELCO_PREPAID_LOAD_PER_SECOND`, with `TELCO_TEST_DATABASE_URL` set to a PostgreSQL test administrator URL:

```sh
TELCO_PREPAID_LOAD_PER_SECOND=4 cargo test --release -p billd --test prepaid prepaid_decision_latency -- --ignored --nocapture
```
