# syntax=docker/dockerfile:1.7
# The Desk and its edge: the static build served by Caddy, which forwards
# /api/contractd/* and /api/billd/* with the token from its environment (Caddyfile).
#
#     docker build -t ghcr.io/hupe1980/telco-desk:dev web/desk

# Base images pinned by digest, as deploy/Dockerfile.
FROM node:22-alpine@sha256:1314fb30ec37592d5845e5a160d522c0e680972aa534549940b8d73bde88481a AS build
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
