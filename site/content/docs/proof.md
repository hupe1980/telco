+++
title = "Proof"
description = "What telco claims, which independent tool checks it, and how to repeat it yourself: veraPDF, KoSIT, Mustang, axe, byte-identical sample bills on every machine, and the core in your browser."
weight = 99
+++

A billing system is trusted when a stranger can repeat its claims. Every claim below is
checked in CI on every change, by a tool telco does not control, pinned by version and
hash — and you can run each one yourself.

| Claim | Checked by | Run it |
|---|---|---|
| The PDF is accessible: PDF/UA-1 | [veraPDF](https://verapdf.org) 1.30.4 (image by digest) | `just proof` |
| The PDF is archivable: PDF/A-3b, also with the e-invoice embedded | veraPDF 1.30.4 | `just proof` |
| The XRechnung (UBL) and the ZUGFeRD XML (CII) are valid | [KoSIT validator](https://github.com/itplr-kosit/validator) 1.6.3 with the XRechnung 3.0.2 configuration of 31.08.2026 | `just proof` |
| The ZUGFeRD PDF is valid as a whole | [Mustang](https://www.mustangproject.org) 2.26.0 | `just proof` |
| The bill page and every Desk screen are accessible | [axe-core](https://github.com/dequelabs/axe-core) 4.14.1, zero violations | `just desk-check` |
| The same bill, byte for byte, on Linux, macOS (arm64 and x86_64), Windows and in WebAssembly | `samples/SHA256SUMS`, compared on each OS | `just samples --check` |
| The core in your browser is the core the services bill with | the same requests through the native build and the WebAssembly module, compared byte for byte | `just wasm` |
| Every cent of a year adds up | `telco demo`: lines sum, numbers rise, a Stornorechnung negates its bill, the ledger equals the bills | `just seed` |

## The sample bills

`just samples` renders three bills from fixed inputs — no clock, no environment — and
writes them with their SHA-256 to `samples/`:

| File | What |
|---|---|
| `consumer.html`, `consumer.pdf` | A first fibre bill: a partial month, a set-up fee, a welcome discount, a call |
| `zugferd.pdf`, `zugferd.cii.xml` | A business bill with its ZUGFeRD e-invoice embedded |
| `xrechnung.pdf`, `xrechnung.ubl.xml` | A bill to a public buyer with a Leitweg-ID, as XRechnung |

The sums in `samples/SHA256SUMS` are the published ones: every release carries them, and
CI renders the bills on Linux, macOS and Windows and fails on any difference. A rendering
change is deliberate: `just samples` rewrites them and the diff shows which bills changed.

## The validators

`just proof` (Java 17+ and Docker) runs what CI runs. It downloads each tool once, checks
its SHA-256 **before** anything runs, and stops naming the file and the rule when a sample
does not conform. veraPDF runs from its official image, pinned by digest.

## The playground

The [playground](@/playground.md) runs the `telco` crate as WebAssembly in your browser —
923 KiB, about 250 KB over the wire, no server. It is held to the native build by the
parity lane: the same requests, byte for byte the same answers.

## Releases

Crates are published by crates.io Trusted Publishing, without a stored token. Binaries and
images carry build provenance in the public transparency log:

```sh
gh attestation verify telco-v0.1.0-aarch64-apple-darwin --repo hupe1980/telco
gh attestation verify oci://ghcr.io/hupe1980/telco:v0.1.0 --repo hupe1980/telco
```
