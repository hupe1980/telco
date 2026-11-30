# syntax=docker/dockerfile:1.7
# The Desk and its edge: the static build served by Caddy, which forwards
# /api/contractd/* and /api/billd/* with the token from its environment (Caddyfile).
#
#     docker build -t ghcr.io/hupe1980/telco-desk:dev web/desk

# Base images pinned by digest, as deploy/Dockerfile.
FROM node:26-alpine@sha256:6bd9ab43c0ec0190ca7b2d193906cb8b7edf6e7f4afa43ddeccd6452710bffb5 AS build
WORKDIR /desk
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY . .
RUN npm run build

FROM caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0
LABEL org.opencontainers.image.source="https://github.com/hupe1980/telco" \
      org.opencontainers.image.description="The telco Desk behind its edge"
COPY Caddyfile /etc/caddy/Caddyfile
COPY --from=build /desk/dist /srv/desk
ENV DESK_ROOT=/srv/desk DESK_PORT=9400 XDG_CONFIG_HOME=/tmp XDG_DATA_HOME=/tmp
USER nobody
EXPOSE 9400
