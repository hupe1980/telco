# Security policy

How to report a vulnerability in telco, and what happens next.

## Report privately

Use GitHub's private vulnerability reporting:
<https://github.com/hupe1980/telco/security/advisories/new>. Do not open a public issue,
pull request or discussion for a vulnerability.

A useful report names the commit or version, the component (a crate, a service, the Desk,
the customer kit, the `telco` command, an image), the steps that reproduce it and what
an attacker gains. English or German.

## In scope

- The latest release and `main`: the crates, the services, the Desk, the customer kit and
  their edges, the SQL schemas, the images and Compose files, the workflows.
- The published site, where it misstates a security property of the code.

## Not in scope

- **A running deployment.** telco is software an operator runs; this project runs none.
  A finding in a deployment — its configuration, hosts, identity provider or data — goes
  to that operator.
- The demo's development literals (`dev-token-0123456789`, `crm-token-0123456789`, the
  inbox secret, the webhook master key): they are
  public on purpose, and the base demo binds the Desk and the customer API to loopback by default.

## What happens

An acknowledgement within five working days, an assessment within fourteen, and a fix
in the next release for anything that breaks a property the docs promise: a sealed bill
that can change, a token that leaves the edge, an event that carries personal data, a
delivery accepted without its signature. The advisory names the reporter unless they ask
otherwise.

## Releases you can verify

Crates are published by crates.io Trusted Publishing. The images (`telco`, `telco-desk`,
`telco-selfcare`) carry SLSA provenance and an SBOM, and images and release binaries are
attested:

```sh
gh attestation verify oci://ghcr.io/hupe1980/telco:v0.1.0 --repo hupe1980/telco
gh attestation verify telco-v0.1.0-x86_64-unknown-linux-gnu --repo hupe1980/telco
```

Every feature is threat-modelled before it is built; its security requirements are
verified by tests before it is called done.
