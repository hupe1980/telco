# syntax=docker/dockerfile:1.7
FROM caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0
COPY web/selfcare/public /srv/portal
COPY deploy/selfcare/telco.wasm /srv/wasm/telco.wasm
COPY deploy/selfcare/Caddyfile /etc/caddy/Caddyfile
ENV XDG_CONFIG_HOME=/tmp XDG_DATA_HOME=/tmp
USER nobody
EXPOSE 8090
