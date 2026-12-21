+++
title = "Letters and statements"
description = "Render the § 56 TKG renewal notice and the itemised call statement as accessible HTML and PDF/UA-1, PDF/A-3b archive files, with operator details checked."
weight = 89

[extra]
topic = "Operate the services"
+++

telco renders two documents itself, the renewal notice and the itemised calls; the invoice comes from [the account system](@/docs/account-system.md).

| Document | From | Formats |
|---|---|---|
| The renewal notice (§ 56 Abs. 3 TKG) | contractd: `GET /contracts/{id}/renewal-notice/html` and `/pdf` | HTML, PDF |
| The itemised calls of a month (§ 65 TKG) | usaged, through the [portal](@/docs/voice-itemisation.md) | PDF, JSON |

Each PDF is one file that is **PDF/UA-1 and PDF/A-3b**: tagged for screen readers and fit for the archive, and byte-identical on every rendering. The HTML is one self-contained page that follows the system's light or dark mode, is one column at 320 px and needs no script. See [a letter](https://github.com/hupe1980/telco/blob/main/samples/letter.pdf) and [an itemisation](https://github.com/hupe1980/telco/blob/main/samples/itemisation.pdf).

## Who writes

contractd reads the operator from `TELCO_OPERATOR` ([example](../../examples/operator.example.toml)) and checks it when it starts. § 62 Abs. 1 TKG asks for the name, a summonable address, a telephone number (landline or free), an e-mail address and a website, and for a domestic agent when the operator is abroad. A missing field stops the start and is named:

```rust
use telco_core::document::{Address, Operator};

let mut operator = Operator {
    name: "Stadtwerke Musterstadt GmbH".into(),
    address: Address::de("Am Werk 1", "12345", "Musterstadt"),
    phone: "0800 1234567".into(),
    email: "service@stadtwerke.example".into(),
    web: "www.stadtwerke.example".into(),
    agent: None,
    register: None,
    accent: None,
};
assert!(operator.validate().is_ok());
operator.phone.clear();
let refusal = operator.validate().unwrap_err();
assert_eq!((refusal.code, refusal.at.as_deref()), ("operator.invalid", Some("phone")));
assert_eq!(refusal.rule, Some("DE-TKG-62-1-content"));
```

`accent` is the brand colour. telco darkens or lightens it where it would not be readable.

## The renewal notice

Before a consumer contract renews tacitly, § 56 Abs. 3 TKG requires a notice on a durable medium. `document::renewal_notice` opens with the last day to cancel:

```rust
use telco_core::contract::{Salutation, Terms};
use telco_core::document::{Address, Operator, Recipient, renewal_notice};
use time::macros::date;

# let operator = Operator { name: "Stadtwerke Musterstadt GmbH".into(), address: Address::de("Am Werk 1", "12345", "Musterstadt"),
#     phone: "0800 1234567".into(), email: "service@stadtwerke.example".into(), web: "www.stadtwerke.example".into(),
#     agent: None, register: None, accent: None };
# let customer = Recipient { name: "Erika Mustermann".into(), address: Address::de("Hauptstr. 1", "12345", "Musterstadt"),
#     consumer: true, salutation: Salutation::Sie, customer_number: "KD-000002".into() };
let terms = Terms { consumer: true, start: date!(2026 - 10 - 01), initial_months: 24, notice_months: 1, renews: true };
let letter = renewal_notice(&operator, &customer, &terms, false, date!(2028 - 07 - 15))?;
assert_eq!(
    letter.opening,
    "Wenn Sie Ihren Vertrag nicht verlängern möchten, muss Ihre Kündigung spätestens am 31.08.2028 bei uns eingehen."
);
// After the last day to cancel there is nothing left to prevent.
let late = renewal_notice(&operator, &customer, &terms, false, date!(2028 - 09 - 01)).unwrap_err();
assert_eq!(late.code, "letter.not-applicable");
# Ok::<(), telco_core::Refusal>(())
```

## Rendering

The renderers live in the `telco-render` crate and are pure: `html::letter`, `pdf::letter` and `pdf::itemisation`. Typst runs in a sandbox that serves only the template, the data and bundled fonts: no packages, no network, no files. Customer text reaches the page escaped and the PDF as data, never as markup.
