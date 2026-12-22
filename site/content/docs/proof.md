+++
title = "Verify the documents, the core and the releases"
description = "Reproduce telco's checks yourself: PDF/UA and PDF/A with veraPDF, byte-identical samples, the browser core, release attestations and closed-month proofs."
weight = 99

[extra]
topic = "Understand the billing core"
+++

Every quality claim telco makes has a command you can run: the table names the claim, the tool that checks it and the command.

| Claim | Checked by | Run it |
|---|---|---|
| The PDF is accessible: PDF/UA-1 | [veraPDF](https://verapdf.org) 1.30.4 (image by digest) | `just proof` |
| The PDF is archivable: PDF/A-3b | veraPDF 1.30.4 | `just proof` |
| The Desk and portal views pass automated accessibility checks | [axe-core](https://github.com/dequelabs/axe-core) 4.14.1, zero violations | `just desk-check` |
| The same document, byte for byte, on Linux, macOS (arm64 and x86_64), Windows and in WebAssembly | `samples/SHA256SUMS`, compared on each OS | `just samples --check` |
| The core in your browser is the core the services bill with | the same requests through the native build and the WebAssembly module, compared byte for byte | `just wasm` |
| Every cent of a year adds up | `telco demo`: lines sum, numbers rise, the handover equals the month; then konto invoices the same totals | `just seed`, `just invoices` |

## The sample documents

`just samples` renders a renewal notice and an itemisation from fixed inputs (no clock, no
environment) and writes them with their SHA-256 to `samples/`: `letter.html`,
`letter.pdf` and `itemisation.pdf`. CI renders them on Linux, macOS and Windows and fails
on any difference; every release carries `samples/SHA256SUMS`. After a deliberate rendering
change, `just samples` rewrites them.

`just proof` (Docker) runs veraPDF over them, pinned by digest, and names the file and rule
of a sample that does not conform.

## The playground

Choose Fibre, Mobile or Business, then pick a scenario. Open a charge in the bill to read the rating engine’s explanation. **Adjust billing inputs** changes the plan, dates and usage. **Tariff source & tests** lets you edit the TOML and see which golden tests pass.

**Copy scenario link** puts the book and billing inputs in the URL fragment; copy again after an edit. The calculation runs locally with the same Rust core as the services. [Open the tariff playground](@/playground.md)

## Releases

The release workflow uses crates.io Trusted Publishing and creates provenance attestations for binaries and images. To verify a released artifact, substitute its tag and filename below.

```sh
gh attestation verify telco-v0.6.1-aarch64-apple-darwin --repo hupe1980/telco
gh attestation verify oci://ghcr.io/hupe1980/telco:v0.6.1 --repo hupe1980/telco
```

## Verify a closed month

In the customer portal, a customer can create a verification link for a closed month. The script-free page compares each line and the VAT breakdown with a fresh rating against the pinned price books, and tells a calculation difference from missing or changed pricing. Only the sharing link opens the masked calculation publicly.

Anyone with the link sees service dates, tariff items, quantities and amounts. It expires after seven days on the service clock and allows 60 reads across page, QR and evidence; revoking or replacing it closes all three. billd admits four concurrent public proof requests and 240 per minute per process.

For local verification, publish each required price book. The browser fetches the masked inputs and pricing from the customer origin, checks the pinned hashes and rates in WebAssembly (up to 512 KiB of input); larger bills and operator-retained tariffs use the server result. [Customer portal setup](@/docs/selfcare.md)
