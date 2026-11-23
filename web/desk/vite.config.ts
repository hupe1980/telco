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

function service(name: string, target: string): ProxyOptions {
  return {
    target,
    changeOrigin: true,
    rewrite: (path) => path.replace(new RegExp(`^/api/${name}`), ""),
    bypass: (req) => (NEVER.test(req.url ?? "") ? false : undefined),
    configure: (proxy) => {
      proxy.on("proxyReq", (req) => {
        req.removeHeader("authorization");
        if (TOKEN) req.setHeader("authorization", `Bearer ${TOKEN}`);
      });
    },
  };
}

const proxy = {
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
