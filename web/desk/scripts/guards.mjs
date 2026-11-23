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
      seen.push({ name, url: req.url, auth: req.headers.authorization });
      res.writeHead(200, { "content-type": "application/json" }).end("{}");
    }).listen(0, "127.0.0.1", () => ok(s));
  });
const [c, b] = [await stub("contractd"), await stub("billd")];
process.env.TELCO_TOKEN = canary;
process.env.TELCO_CONTRACTD = `http://127.0.0.1:${c.address().port}`;
process.env.TELCO_BILLD = `http://127.0.0.1:${b.address().port}`;
const { preview } = await import("vite");
const server = await preview({
  root: here,
  logLevel: "silent",
  build: { outDir: "dist-guard" },
  preview: { port: 0, strictPort: false },
});
const base = server.resolvedUrls.local[0].replace(/\/$/, "");
try {
  for (const path of ["/api/billd/inbox", "/api/billd/mcp", "/api/contractd/mcp", "/api/billd/mcp/x?y=1"]) {
    const r = await fetch(base + path, { method: "POST", body: "{}" });
    must(r.status >= 400, `the edge answered ${path} with ${r.status}`);
  }
  must(seen.length === 0, `the edge forwarded ${seen.map((s) => s.url).join(", ")}`);
  await fetch(`${base}/api/billd/clock`, { headers: { authorization: "Bearer from-the-browser" } });
  const hit = seen.find((s) => s.name === "billd" && s.url === "/clock");
  must(hit?.auth === `Bearer ${canary}`, `billd got Authorization ${hit?.auth ?? "nothing"}, not the edge's`);
  const page = await fetch(`${base}/`);
  const csp = page.headers.get("content-security-policy") ?? "";
  for (const d of ["script-src 'self'", "connect-src 'self'", "frame-ancestors 'none'"]) {
    must(csp.includes(d), `the served page lacks ${d}`);
  }
} finally {
  await server.close();
  c.close();
  b.close();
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
must(vite.includes("(inbox|mcp)"), "vite.config.ts must refuse /inbox and /mcp");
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
