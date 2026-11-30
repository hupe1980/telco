# telco-render

Renders a sealed `telco_core::document::BillDocument` and the customer letters as HTML, PDF and EN 16931 e-invoices.

```sh
cargo add telco-render telco-core
```

- `html::bill`, `html::letter`: one self-contained, accessible page; every value escaped.
- `pdf::bill`, `pdf::letter`: one PDF that conforms to PDF/UA-1 and PDF/A-3b, typeset by
  Typst in a sandbox (template, data and bundled fonts only), byte-identical every time.
- `pdf::itemisation`: a separate tagged statement of the fixed-line calls the customer may see.
- `einvoice::{xml, pdf, prove}`: the EN 16931 invoice of a business bill — XRechnung (UBL)
  for public buyers, ZUGFeRD (CII, embedded in the PDF) otherwise — validated with
  [`en16931`](https://crates.io/crates/en16931).

HTML and PDF place the strings of one `view::PrintView`, so they cannot disagree.
See the [documents guide](https://hupe1980.github.io/telco/docs/documents/) and the [sample invoices](https://github.com/hupe1980/telco/tree/main/samples).
