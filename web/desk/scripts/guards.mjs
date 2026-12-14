// The Desk's security guards, as a check:
// the bundle carries no token, both edges state the same policy and the same narrow
// routes, the dev edge listens on loopback, and the bundle stays small.
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { gzipSync } from "node:zlib";

const here = new URL("..", import.meta.url).pathname;
const failures = [];
const must = (ok, what) => ok || failures.push(what);

// Build with a token in the environment; it must not reach the bundle.
const canary = "tok_guard_canary_7f3a9c1e5b2d4f60";
execFileSync("npx", ["vite", "build", "--logLevel", "error", "--outDir", "dist-guard", "--emptyOutDir"], {
  cwd: here,
  env: { ...process.env, TELCO_TOKEN: canary },
  stdio: "inherit",
});
const files = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)],
  );
let gz = 0;
for (const f of files(join(here, "dist-guard"))) {
  const body = readFileSync(f);
  must(!body.includes(canary), `the token reached the bundle: ${f}`);
  must(!/Bearer\s/.test(body.toString("latin1")), `an Authorization value in the bundle: ${f}`);
  if (/\.(js|css|html)$/.test(f)) gz += gzipSync(body).length;
}
// The whole bundle under 300 KB gzipped.
must(gz < 300 * 1024, `bundle is ${(gz / 1024).toFixed(0)} KB gzipped, over 300 KB`);

// The edge, live: the preview server in front of two stub services that record what
// reaches them. Nothing to /inbox or /mcp; the browser's Authorization replaced by the
// edge's; the policy on every page.
const seen = [];
const stub = (name) =>
  new Promise((ok) => {
    const s = createServer((req, res) => {
      seen.push({
        name,
        url: req.url,
        auth: req.headers.authorization,
        cookie: req.headers.cookie,
        delegated: req.headers["x-telco-reviewer-authorization"],
        operator: req.headers["x-telco-operator-authorization"],
      });
      res.writeHead(200, { "content-type": "application/json" }).end("{}");
    }).listen(0, "127.0.0.1", () => ok(s));
  });
const [c, b, a, charging, usage, drafter] = await Promise.all(
  ["contractd", "billd", "accountingd", "chargingd", "usaged", "agentd"].map(stub),
);
process.env.AGENTD_URL = `http://127.0.0.1:${drafter.address().port}`;
process.env.AGENTD_TOKEN = "drafter-guard-canary";
process.env.TELCO_USAGED_URL = `http://127.0.0.1:${usage.address().port}`;
process.env.TELCO_CHARGING_URL = `http://127.0.0.1:${charging.address().port}`;
process.env.TELCO_TOKEN = canary;
process.env.TELCO_DESK_OPERATOR_TOKEN = "operator-guard-canary";
process.env.TELCO_DESK_REVIEWER_TOKEN = "review-guard-canary";
process.env.TELCO_CONTRACTD = `http://127.0.0.1:${c.address().port}`;
process.env.TELCO_BILLD = `http://127.0.0.1:${b.address().port}`;
process.env.TELCO_ACCOUNTING_URL = `http://127.0.0.1:${a.address().port}`;
const { preview } = await import("vite");
const server = await preview({
  root: here,
  logLevel: "silent",
  build: { outDir: "dist-guard" },
  preview: { port: 0, strictPort: false },
});
const base = server.resolvedUrls.local[0].replace(/\/$/, "");
try {
  for (const path of [
    "/api/usaged/evn/purge",
    "/api/usaged/evn/bills/foreign",
    "/api/billd/voice-invoice-facts/lookup",
    "/api/chargingd/nchf-convergedcharging/v3/chargingdata",
    "/api/chargingd/charging-bindings/id",
    "/api/accountingd/prepaid/online-postings",
    "/api/accountingd/prepaid/online-budget",
    "/api/billd/online-charging/entitlements",
    "/api/billd/online-charging/reports/id",
    "/api/accountingd/agent-credits",
    "/api/accountingd/agent-credit-basis/id",
    "/api/contractd/agent-plan-changes",
    "/api/accountingd/prepaid/wallets/id/agent-evidence",
    "/api/billd/agent/dispatches/id/ack",
    "/api/billd/agent/mcp",
    "/api/accountingd/bookings",
    "/api/accountingd/prepaid/charges",
    "/api/accountingd/prepaid/wallets",
    "/api/accountingd/prepaid/proposals/proposal-id/ack",
    "/api/accountingd/prepaid/proposals/proposal-id/ack/",
    "/api/accountingd/prepaid/proposals/?after=next",
    "/api/accountingd/appointment-credits",
    "/api/accountingd/outage-credits",
    "/api/accountingd/outage-credits/case",
    "/api/contractd/outage-cases/case/award",
    "/api/contractd/outage-claims/01234567-89ab-cdef-0123-456789abcdef",
    "/api/contractd/selfcare/subscriptions/sub/outages/case/claims/key",
    "/api/billd/inbox",
    "/api/billd/mcp",
    "/api/billd/mcp/public",
    "/api/contractd/mcp",
    "/api/billd/mcp/x?y=1",
  ]) {
    const r = await fetch(base + path, { method: "POST", body: "{}" });
    must(r.status >= 400, `the edge answered ${path} with ${r.status}`);
  }
  for (const [path, method] of [
    ["/api/usaged/voice-batches/abcd", "PUT"],
    [
      "/api/accountingd/finance/exports?month=2026-11&journal=telco.local%2Fbooks&adviser=12345&client=1234",
      "GET",
    ],
    ["/api/accountingd/finance/exports/preview?month=2026-11", "GET"],
    ["/api/billd/invoice-dispatches?seal_month=2026-11", "GET"],
    ["/api/billd/invoice-dispatches?seal_month=2026-11", "HEAD"],
    ["/api/billd/finance-close/2026-11", "GET"],
    ["/api/chargingd/charging-sessions", "PUT"],
    ["/api/agentd/private", "GET"],
    ["/api/agentd/drafts/01234567-89ab-cdef-0123-456789abcdef/0", "GET"],
    ["/api/agentd/drafts/01234567-89ab-cdef-0123-456789abcdef/1", "POST"],
    ["/api/chargingd/charging-bindings/id", "PUT"],
    ["/api/accountingd/prepaid/proposals", "GET"],
    ["/api/accountingd/prepaid/proposals/receipt/ack/", "PUT"],
  ]) {
    const response = await fetch(base + path, { method });
    must(response.status >= 400, `the edge answered ${method} ${path} with ${response.status}`);
  }
  must(seen.length === 0, `the edge forwarded ${seen.map((s) => s.url).join(", ")}`);
  const draftPath = "/api/agentd/drafts/01234567-89ab-cdef-0123-456789abcdef/3";
  await fetch(base + draftPath, {
    method: "PUT",
    headers: { authorization: "Bearer browser", cookie: "private=test" },
  });
  const inv = seen.at(-1);
  must(
    inv?.name === "agentd" && inv.auth === "Bearer drafter-guard-canary" && !inv.cookie,
    "private drafter credential is edge-owned",
  );
  delete process.env.AGENTD_TOKEN;
  must((await fetch(base + draftPath)).status === 404, "unconfigured drafter stays hidden");
  await fetch(`${base}/api/billd/clock`, { headers: { authorization: "Bearer from-the-browser" } });
  const hit = seen.find((s) => s.name === "billd" && s.url === "/clock");
  must(hit?.auth === `Bearer ${canary}`, `billd got Authorization ${hit?.auth ?? "nothing"}, not the edge's`);
  await fetch(`${base}/api/billd/agent/proposals/abcd/decision`, {
    method: "PUT",
    headers: {
      authorization: "Bearer forged",
      cookie: "session=secret",
      "x-telco-reviewer-authorization": "Bearer forged",
    },
  });
  const approval = seen.at(-1);
  must(
    approval.auth === "Bearer review-guard-canary" && !approval.cookie && !approval.delegated,
    "Decision must use only the server's reviewer credential",
  );
  await fetch(`${base}/api/chargingd/charging-sessions?before=test`);
  must(
    seen.at(-1)?.name === "chargingd" && seen.at(-1)?.auth === `Bearer ${canary}`,
    "Desk session read uses the operator credential",
  );
  await fetch(`${base}/api/usaged/voice-batches`, { headers: { cookie: "private=test" } });
  must(seen.at(-1)?.name === "usaged" && !seen.at(-1)?.cookie, "redacted receipts use the usage service");
  await fetch(`${base}/api/usaged/usage/events?limit=5`);
  must(seen.at(-1)?.url === "/usage/events?limit=5", "Desk edge forwards the redacted usage event feed");
  await fetch(`${base}/api/contractd/outage-cases/incident/approval`, {
    method: "POST",
    headers: { authorization: "Bearer browser", cookie: "private=test" },
  });
  must(
    seen.at(-1)?.auth === "Bearer operator-guard-canary" && !seen.at(-1)?.cookie,
    "outage approval uses the named operator credential",
  );
  const lookup = "/outage-claims/01234567-89ab-cdef-0123-456789abcdef";
  const address = `${base}/api/contractd${lookup}`;
  const response = await fetch(address, {
    headers: {
      authorization: "Bearer from-the-browser",
      cookie: "session=secret",
      "x-telco-operator-authorization": "Bearer from-the-browser",
    },
  });
  const receipt = seen.at(-1);
  must(response.headers.get("cache-control") === "private, no-store", "receipt lookup must remain private");
  must(
    response.ok &&
      receipt?.url === lookup &&
      receipt?.auth === "Bearer operator-guard-canary" &&
      !receipt.cookie &&
      !receipt.operator,
    "receipt lookup must use only the named operator",
  );
  delete process.env.TELCO_DESK_OPERATOR_TOKEN;
  const forwarded = seen.length;
  const denied = await fetch(address);
  must(
    denied.status >= 400 &&
      denied.headers.get("cache-control") === "private, no-store" &&
      seen.length === forwarded,
    "a receipt lookup without the operator credential reached contractd",
  );
  const page = await fetch(`${base}/`);
  const csp = page.headers.get("content-security-policy") ?? "";
  for (const d of ["script-src 'self'", "connect-src 'self'", "frame-ancestors 'none'"]) {
    must(csp.includes(d), `the served page lacks ${d}`);
  }
} finally {
  await server.close();
  c.close();
  b.close();
  a.close();
  usage.close();
  drafter.close();
  charging.close();
}
execFileSync("rm", ["-rf", join(here, "dist-guard")]);

// Both edges, same rules: one policy, narrow routes, loopback in development.
const vite = readFileSync(join(here, "vite.config.ts"), "utf8");
const caddy = readFileSync(join(here, "Caddyfile"), "utf8");
for (const [name, text] of [
  ["vite.config.ts", vite],
  ["Caddyfile", caddy],
]) {
  for (const d of [
    "script-src 'self'",
    "connect-src 'self'",
    "frame-ancestors 'none'",
    "default-src 'none'",
  ]) {
    must(text.includes(d), `${name} lacks ${d}`);
  }
  must(!/script-src[^;"]*unsafe-inline/.test(text), `${name} allows inline script`);
}
must(
  /host:\s*"127\.0\.0\.1"[\s\S]*preview:\s*{[\s\S]*host:\s*"127\.0\.0\.1"/.test(vite),
  "the dev edge must listen on 127.0.0.1",
);
must(
  caddy.includes("/api/accountingd/prepaid/proposals /api/accountingd/prepaid/proposals/*"),
  "Caddy must refuse the prepaid OSS queue and acknowledgements",
);
must(vite.includes("(inbox|mcp|bookings)"), "vite.config.ts must refuse /inbox and /mcp");
must(/@never\s+path_regexp[^\n]*\(inbox\|mcp\)/.test(caddy), "Caddyfile must refuse /inbox and /mcp");
must(
  /header_up\s+Authorization\s+"Bearer \{env\.TELCO_TOKEN\}"/.test(caddy),
  "Caddyfile must replace Authorization from its environment",
);

if (failures.length) {
  console.error(`desk guards failed:\n  ${failures.join("\n  ")}`);
  process.exit(1);
}
console.log(
  `desk guards ok: no token in the bundle, ${(gz / 1024).toFixed(0)} KB gzipped, edges agree, the live edge refuses /inbox and /mcp and replaces Authorization`,
);
