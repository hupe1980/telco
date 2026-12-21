/// <reference types="vitest/config" />
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type ProxyOptions } from "vite";

/**
 * The development edge. The page calls same-origin `/api/contractd/*` and
 * `/api/billd/*`; this server forwards them and adds the token from its own
 * environment (`TELCO_TOKEN`), so the page never holds it — the Caddyfile does
 * the same in a deployment. `/inbox` and `/mcp` are never forwarded.
 */
const TOKEN = process.env.TELCO_TOKEN ?? "";
const CONTRACTD = process.env.TELCO_CONTRACTD ?? "http://127.0.0.1:9401";
const BILLD = process.env.TELCO_BILLD ?? "http://127.0.0.1:9402";

/** The Desk's content security policy — the Caddyfile states the same. */
export const CSP = [
  "default-src 'none'",
  "script-src 'self'",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data:",
  "frame-src 'self' data:",
  "connect-src 'self'",
  "font-src 'self'",
  "base-uri 'none'",
  "form-action 'self'",
  "frame-ancestors 'none'",
].join("; ");

/** Paths no edge forwards: the inbox is authenticated by its signature, MCP is for agents. */
export const NEVER = /^\/api\/(contractd|billd)\/(inbox|mcp)(\/|\?|$)/;

/** All the Desk may ask chargingd: sessions, and a clerk's work on one prepaid balance. */
const CHARGING: [string, RegExp][] = [
  ["GET", /^\/api\/chargingd\/(?:charging-metrics|charging-sessions(?:\/[0-9a-f-]+)?|clock)(?:\?|$)/i],
  ["GET", /^\/api\/chargingd\/prepaid\/wallets\/[0-9a-f-]+(?:\/html)?(?:\?|$)/i],
  ["POST", /^\/api\/chargingd\/prepaid\/(?:top-ups|reversals|shortfall-resolutions|caps)(?:\?|$)/],
  ["PUT", /^\/api\/chargingd\/clock(?:\?|$)/],
];

function isClaimLookup(method: string | undefined, path: string): boolean {
  return method === "GET" && /^\/outage-claims\/[^/?]+(?:\?|$)/.test(path);
}

function service(name: string, target: string): ProxyOptions {
  return {
    target,
    changeOrigin: true,
    rewrite: (path) => path.replace(new RegExp(`^/api/${name}`), ""),
    bypass: (req, res) => {
      const path = req.url ?? "";
      if (name === "agentd") {
        res?.setHeader("Cache-Control", "private, no-store");
        return process.env.AGENTD_TOKEN &&
          ["GET", "PUT", "DELETE"].includes(req.method ?? "") &&
          /^\/api\/agentd\/drafts\/[0-9a-f-]{36}\/[1-9][0-9]{0,4}$/i.test(path)
          ? undefined
          : false;
      }
      if (/^\/api\/contractd\/outage-claims(?:[/?]|$)/.test(path)) {
        res?.setHeader("Cache-Control", "private, no-store");
        const permitted =
          isClaimLookup(req.method, path.slice("/api/contractd".length)) &&
          process.env.TELCO_DESK_OPERATOR_TOKEN;
        return permitted ? undefined : false;
      }
      return (name === "usaged" &&
        !(
          (req.method === "GET" &&
            /^\/api\/usaged\/(?:voice-batches(?:\/[0-9a-f-]+)?|usage\/events|clock)(?:\?|$)/i.test(
              req.url ?? "",
            )) ||
          (req.method === "PUT" && /^\/api\/usaged\/clock(?:\?|$)/.test(req.url ?? ""))
        )) ||
        (name === "chargingd" && !CHARGING.some(([m, route]) => m === req.method && route.test(path))) ||
        /^\/api\/billd\/(?:online-charging\/(?:entitlements|reports)|compensations)(?:[/?]|$)/.test(
          req.url ?? "",
        ) ||
        /^\/api\/(?:billd\/(?:selfcare|nachrechnen)|contractd\/(?:kuendigen|selfcare\/(?:service|mailbox|subscriptions\/[^/?]+\/(?:blocks|outages))))(?:[/?]|$)/.test(
          req.url ?? "",
        ) ||
        /^\/api\/billd\/(?:classified-voice-batches|voice-invoice-facts|invoice-dispatches)(?:[/?]|$)/.test(
          req.url ?? "",
        ) ||
        /^\/api\/contractd\/(?:outage|appointment)-cases\/[^/?]+\/award(?:[/?]|$)/.test(req.url ?? "") ||
        NEVER.test(req.url ?? "") ||
        /^\/api\/(?:billd\/agent\/(?:mcp|dispatches)|contractd\/agent-[^/?]*)(?:[/?]|$)/.test(req.url ?? "")
        ? false
        : undefined;
    },
    configure: (proxy) => {
      proxy.on("proxyReq", (req) => {
        req.removeHeader("authorization");
        req.removeHeader("cookie");
        req.removeHeader("x-telco-operator-authorization");
        req.removeHeader("x-telco-reviewer-authorization");
        const decision =
          name === "billd" && /^\/agent\/proposals\/[0-9a-f-]+\/decision\/?(?:\?|$)/i.test(req.path);
        const outageWrite =
          name === "contractd" &&
          ["PUT", "POST"].includes(req.method ?? "") &&
          /^\/outage-cases\/[^/?]+\/(?:claims\/[^/?]+|reviews\/[^/?]+|approval)\/?(?:\?|$)/.test(req.path);
        const credential =
          outageWrite || (name === "contractd" && isClaimLookup(req.method, req.path))
            ? process.env.TELCO_DESK_OPERATOR_TOKEN
            : decision
              ? process.env.TELCO_DESK_REVIEWER_TOKEN
              : TOKEN;
        if (name === "agentd") {
          if (process.env.AGENTD_TOKEN) req.setHeader("authorization", `Bearer ${process.env.AGENTD_TOKEN}`);
          return;
        }
        if (credential) req.setHeader("authorization", `Bearer ${credential}`);
      });
    },
  };
}

const proxy = {
  "/api/agentd": service("agentd", process.env.AGENTD_URL ?? "http://127.0.0.1:9408"),
  "/api/usaged": service("usaged", process.env.TELCO_USAGED_URL ?? "http://127.0.0.1:9403"),
  "/api/chargingd": service("chargingd", process.env.TELCO_CHARGING_URL ?? "http://127.0.0.1:9405"),
  "/api/contractd": service("contractd", CONTRACTD),
  "/api/billd": service("billd", BILLD),
};

export default defineConfig({
  plugins: [react(), tailwindcss()],
  // The development edge listens on this machine only.
  server: { host: "127.0.0.1", port: 5179, strictPort: true, proxy },
  preview: {
    host: "127.0.0.1",
    port: 4179,
    strictPort: true,
    proxy,
    headers: { "content-security-policy": CSP },
  },
  build: { target: "es2022", sourcemap: false },
  test: { environment: "jsdom", globals: true, setupFiles: ["./src/test-setup.ts"] },
});
