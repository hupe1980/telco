# syntax=docker/dockerfile:1.7
# The reference services and CLI share one image. Compose selects each entry point.
#
#     docker build -f deploy/Dockerfile -t ghcr.io/hupe1980/telco:dev .
#
# Distroless and non-root: no shell, no package manager, no curl. Configuration is the
# environment only (TELCO_*). `contractd healthcheck` / `billd healthcheck` is the health
# probe, since the image has no curl: it asks the operations listener's /readyz
# (TELCO_OPS_LISTEN, by default the public port + 100), which also serves /livez and
# /metrics.

# Base images are pinned by digest, so two builds of one tag build on the same bytes.
ARG RUST_VERSION=1.94
FROM rust:${RUST_VERSION}-slim-bookworm@sha256:cf9dd0ec73e75f827fe59123fff9dc65af1a1c8363c3c31ee8d7f8ad0b6a5fb2 AS build
ARG RUST_VERSION
WORKDIR /src
# The image carries the toolchain; rust-toolchain.toml would also ask rustup for clippy
# and rustfmt, which a release build does not need.
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION}
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p portald -p usaged -p chargingd -p accountingd -p contractd -p billd -p telco --bins \
 && for bin in contractd billd accountingd chargingd usaged portald telco; do install -D "target/release/$bin" "/out/$bin"; done

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
LABEL org.opencontainers.image.source="https://github.com/hupe1980/telco" \
      org.opencontainers.image.description="telco reference services and operator CLI" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
WORKDIR /app
COPY --from=build /out/ /usr/local/bin/
# What the configuration names by relative path: the sample price books and operator.
COPY pricebooks/ pricebooks/
COPY samples/voice/numbering.toml samples/voice/numbering.toml
COPY deploy/operator.example.toml deploy/operator.example.toml
ENV LOG_FORMAT=json
USER nonroot
EXPOSE 9401 9402 9403 9404 9405 9406 9501 9502 9503 9504 9505 9506
