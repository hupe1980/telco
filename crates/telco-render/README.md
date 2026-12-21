# telco-render

Renders a German telecom operator's customer letters, such as the § 56 TKG renewal notice,
and call itemisations as accessible HTML and archivable PDF. The letters come from
[`telco-core`](https://crates.io/crates/telco-core)'s `document` module.

```sh
cargo add telco-render telco-core
```

- `html::letter`: one self-contained, accessible page; every value escaped.
- `pdf::letter`: one PDF that conforms to PDF/UA-1 and PDF/A-3b, typeset by Typst in a
  sandbox (template, data and bundled fonts only), byte-identical every time.
- `pdf::itemisation`: a tagged statement of the calls the customer may see.
- `qr::svg`: a QR code as one SVG.

HTML and PDF place the strings of one view, so they cannot disagree. The crate renders no
invoice; the account system that receives the closed month issues it.

[Letters guide](https://hupe1980.github.io/telco/docs/letters/) · [Samples](https://github.com/hupe1980/telco/tree/main/samples)
