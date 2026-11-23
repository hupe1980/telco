# telco-render

Renders a `telco::document::BillDocument` — frozen at the seal — and the letters:

- `html::bill`, `html::letter`: one self-contained, accessible page; every value escaped.
- `pdf::bill`, `pdf::letter`: one PDF that conforms to PDF/UA-1 and PDF/A-3b, typeset by
  Typst in a sandbox (template, data and bundled fonts only), byte-identical every time.
- `einvoice::{xml, pdf, prove}`: the EN 16931 invoice of a business bill — XRechnung (UBL)
  for public buyers, ZUGFeRD (CII, embedded in the PDF) otherwise — validated with
  [`en16931`](https://crates.io/crates/en16931).

HTML and PDF place the strings of one `view::PrintView`, so they cannot disagree.
See the [documents page](https://hupe1980.github.io/telco/docs/documents/).
