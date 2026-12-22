+++
title = "Connect the account system"
description = "Connect billd to konto or another account system that issues the invoice: settings, the requests it must answer, what is handed over, and how prepaid top-ups come back."
weight = 89

[extra]
topic = "Operate the services"
+++

telco rates each month and explains every line; the account system (konto, or one like it) issues the invoice, keeps the account and collects the money. Connect it on billd with an address, a signing secret and a token. One account system serves every product a customer buys, so electricity, water and internet share one invoice and one balance.

| telco | The account system |
|---|---|
| Rates usage, applies the price book, closes the month | Issues the invoice: number, PDF, e-invoice, VAT |
| Corrects a line when a fact changes | Sends it, collects it, reminds |
| Explains each line („Warum?") in the Desk and the portal | Keeps the open items and books payments |
| Keeps the [prepaid balance](@/docs/prepaid.md) that is checked while a customer uses data | Books the top-up as a payment and reports it, and its return |

Outside development, billd does not start without an account system.

## Connect konto

[konto](https://hupe1980.github.io/konto/) 0.21 or later accepts these handovers and states [`payment-outcome@1`](https://hupe1980.github.io/open-utility-stack/docs/contracts/) for prepaid top-ups. `just dev` and `just demo` start it beside telco, already connected ([deploy/konto](https://github.com/hupe1980/telco/tree/main/deploy/konto)). `just invoices` lets it issue the invoices of the demo year and prints where the customer reads them; `just topup` books a bank transfer to a prepaid balance and has the bank return it as fraud (`FRAD`). `just demo` runs both.

On billd:

```sh
TELCO_HANDOFF_URL=https://konto.example/v1        # the base address of its API
TELCO_HANDOFF_SECRET_FILE=/run/secrets/handoff    # whsec_…, signs event batches
TELCO_HANDOFF_TOKEN_FILE=/run/secrets/handoff-token
```

On konto, register telco twice:

- in `KONTO_SENDERS`, with the same secret, `engine` `telco`, and as `source` the value of billd's events (`urn:telco:billd`, or `<TELCO_SOURCE>/billd`)
- in `KONTO_TOKENS`, with the SHA-256 of the token, `role` `producer` and `engine` `telco`

telco charges the base fee in advance. konto bills only what ends within the bill's period, so send `charges_end` with its bill request to include the month ahead: for October's bill with November's base fee, `"charges_end": "2026-12-01"`.

## Connect another system

Any system that answers these requests can stand in konto's place. The last two are needed only for [prepaid](@/docs/prepaid.md):

| Request | Carries | Sent |
|---|---|---|
| `POST {url}/accounts/{account}/holder` | [`account-holder@1`](https://hupe1980.github.io/open-utility-stack/docs/contracts/): name, address, contracts and how the invoice is delivered. With the token as `Bearer` and an `Idempotency-Key` | before an account's first lines, and after a change of address or contract |
| `POST {url}/events` | [`bill-section@1`](https://hupe1980.github.io/open-utility-stack/docs/contracts/) per contract and [`rated-charge@1`](https://hupe1980.github.io/open-utility-stack/docs/contracts/) per line, as one signed CloudEvents batch ([Standard Webhooks](@/docs/webhooks.md) headers) | for everything below |
| `PUT {url}/payment-references/{RF}` | The account and the contract `telco:prepaid/<account>` that payments with this RF reference are for | at once, when a prepaid balance is set up |
| `GET {url}/feed?after={n}&filter=[{"exact":{"dataschema":"urn:open-utility-stack:payment-outcome:1"}}]` | Answers `{"events": […], "next": n}` with [`payment-outcome@1`](https://hupe1980.github.io/open-utility-stack/docs/contracts/) as `data`, whatever the events' `type`. A pruned cursor answers `410` with `next` (an RFC 9457 extension member); telco goes on from there and logs that missing top-ups must be entered by hand | every ten seconds, once a balance exists |

The account is telco's billing-account UUID everywhere. telco reads two outcomes and ignores the rest:

| Outcome | Counts when | Effect on the balance |
|---|---|---|
| `booked` | `contract` is `telco:prepaid/<account>`, money came in, in euro, to the cent and above zero, and `rf_reference`, if stated, is the one registered | rises by `amount`, dated on `on` (not later than today, not before the balance began) |
| `returned` | that payment reached the balance | falls by what the payment brought, on `on`; what was spent already waits as a shortfall |

Each counts once per payment, however often it is stated. The balance's history names a return's ISO 20022 reason in German.

## What is handed over

| | Reference | Lines |
|---|---|---|
| A closed month | `UE-2026-000001`, lines `UE-2026-000001/01` … | Fees, usage and corrections |
| Used prepaid credit | `guthaben/<account>/<month>/<n>` | What the balance has paid in a month, once per change |
| A reviewed credit | `gutschrift/<proposal>` | The approved amount against one line |
| A compensation | `entschaedigung/<case>` | An approved outage or missed appointment, outside the scope of VAT |

- **Corrections** cancel a line exactly as it was handed over and add the new one; both name the line they correct. A credit names its line too, and never exceeds what is left of it.
- Each line is one amount without quantity and unit price, so a credit can take back a part of it. A consumer's line states the price with VAT (`gross_amount`), a business line without (`net_amount`).
- Each line names the SHA-256 of the closed month as its evidence.
- Used prepaid credit has a section and a contract of its own, `telco:prepaid/<account>`, so a top-up pays nothing else.
- Each contract's section states what telecoms law wants on an invoice: contract dates, notice period, data volumes and the right to object to single items.

### The invoice recipient

Nobody types a customer twice. telco states the recipient when a contract is concluded, and again after each change. A person's name goes whole, as `full_name`; telco never splits it. The invoice goes by PEPPOL if the account has a PEPPOL or Leitweg-ID, else by e-mail if it has an invoice address, else by post. For e-mail, the day the address was given goes as `consented_on`: the customer's consent to invoices by e-mail (§ 14 Abs. 1 UStG). A business in Germany receives e-invoices only, so contractd refuses its account without one of the three (`account.einvoice-route-missing`).

billd reads the name when it sends the statement and keeps no copy in its queue, so [erasing a customer](@/docs/erasure.md) also covers what is still waiting. The account system keeps its own copy: deliver it [the erasure event](@/docs/erasure.md#the-event) too. Correct a recipient in contractd: the next statement replaces what the account system has.

Bank accounts and direct-debit mandates are given to the account system. telco has no field for them.

### Prices with VAT

A consumer signs a price with VAT, and the invoice shows exactly that price: telco hands it over as it is in the contract, and the account system takes the VAT out of the sum per rate. The total on the invoice is the total on **Abrechnung**, to the cent. Business tariffs without VAT are handed over without it, and the VAT is added to their sum.

`gross_amount` extends the shared `rated-charge@1` profile; konto accepts it, and another system must too.

## Nothing gets lost

A month, credit or compensation is stored for sending in the transaction that creates it, and sent until it is answered:

| The account system answers | telco |
|---|---|
| 2xx | accepts; the handover never changes again |
| nothing, 401, 403, 429, 502 to 504 | stops the pass, tries everything again at the next one, the least tried first |
| 408, 425, another 5xx, 409 with `Retry-After` | tries this one again at the next pass |
| anything else, 409 included | leaves it to a clerk, with the reason given |

A repeat has the same reference, so nothing is booked twice. The handovers of one account go in order: the recipient before the first line, the line before its correction.

The Desk lists open handovers in **Eingang**, each with what to do about it. For a refused one, fix the reason, then choose **Erneut übergeben**. A refused recipient that is corrected in contractd clears itself. The API has the same: `GET /handoffs`, `GET /bills/{id}/handoff` and `POST /handoffs/{id}/retry`.

A month that cannot be handed over at all (a line without VAT, more than 1,000 lines) is held in **Eingang** like any other held month.

## What the customer sees

The [portal](@/docs/selfcare.md) shows each month's lines with „Warum?" and says that the invoice comes separately. Objections and the recalculation work on telco's lines. telco does not learn when an invoice is paid: ask the account system.
