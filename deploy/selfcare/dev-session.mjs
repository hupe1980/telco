// Single-account identity adapter for the loopback Compose example.
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";

const account = process.env.TELCO_SELFCARE_ACCOUNT;
const token = process.env.TELCO_SELFCARE_TOKEN;
const password = process.env.TELCO_SELFCARE_PASSWORD;
const uuid = /^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/i;
if (!uuid.test(account ?? "") ||
    !token || token.length < 16 || !password || password.length < 12) {
  throw Error("Configure a billing account, customer credential and local password of at least 12 characters.");
}

const digest = value => createHash("sha256").update(value).digest();
const secret = digest(password);
const sessions = new Map();
const lifetime = 30 * 60;
const cookie = (id, seconds) => `telco_dev_session=${id}; HttpOnly; SameSite=Strict; Path=/; Max-Age=${seconds}`;
function loginForm(bill, failed = false) {
  return `<!doctype html><html lang="de"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex,nofollow"><title>Im Kundenportal anmelden</title><link rel="stylesheet" href="/selfcare.css"></head>
<body class="sc-page"><main class="sc-wrap"><h1>Im Kundenportal anmelden</h1>
<form class="sc-card sc-stack sc-kit" method="post" action="/login">
${bill ? `<input type="hidden" name="bill" value="${bill}">` : ""}
${failed ? '<p id="login-error" class="sc-alert" role="alert">Anmeldung fehlgeschlagen. Prüfen Sie Ihr lokales Passwort.</p>' : ""}
<label>Lokales Passwort<input type="password" name="password" autocomplete="current-password" required ${failed ? 'aria-invalid="true" aria-describedby="login-error"' : ""}></label>
<div><button type="submit">Anmelden</button></div></form></main>
<footer class="sc-footer"><div class="sc-wrap"><a href="/kuendigen">Verträge hier kündigen</a></div></footer></body></html>`;
}
function invoiceReference(params) {
  const bill = params.get("bill");
  return uuid.test(bill ?? "") ? bill : null;
}

createServer(async (req, res) => {
  res.setHeader("Cache-Control", "private, no-store");
  const reply = (code, contents = "", type = "text/plain; charset=utf-8") => {
    res.writeHead(code, { "Content-Type": type });
    res.end(contents);
  };
  const id = /(?:^|;\s*)telco_dev_session=([\da-f]{64})(?:;|$)/.exec(req.headers.cookie ?? "")?.[1];
  const now = Date.now();
  for (const [key, expiry] of sessions) if (expiry <= now) sessions.delete(key);
  const [path,query] = (req.url ?? "").split("?",2);
  if (path === "/login" && req.method === "GET") {
    return reply(200, loginForm(invoiceReference(new URLSearchParams(query))), "text/html; charset=utf-8");
  }
  if (req.url === "/login" && req.method === "POST") {
    if (req.headers["content-type"]?.split(";")[0] !== "application/x-www-form-urlencoded") return reply(415);
    let data = "";
    for await (const part of req) {
      if (data.length + part.length > 2048) return reply(413);
      data += part.toString();
    }
    const fields = new URLSearchParams(data);
    const bill = invoiceReference(fields);
    if (!timingSafeEqual(secret, digest(fields.get("password") ?? ""))) {
      return reply(401, loginForm(bill, true), "text/html; charset=utf-8");
    }
    sessions.delete(id);
    if (sessions.size >= 100) sessions.delete(sessions.keys().next().value);
    const key = randomBytes(32).toString("hex");
    sessions.set(key, now + lifetime * 1000);
    res.setHeader("Set-Cookie", cookie(key, lifetime));
    res.setHeader("Location", bill ? `/?bill=${bill}` : "/");
    return reply(303);
  }
  if (req.method === "POST" && req.url === "/logout") {
    sessions.delete(id);
    res.setHeader("Set-Cookie", cookie("", 0));
    res.setHeader("Location", "/");
    return reply(303);
  }
  if (req.method !== "GET" || !["/session", "/authenticate"].includes(path)) return reply(404);
  if (!sessions.has(id)) return reply(401);
  if (path === "/session") return reply(200, JSON.stringify({ account }), "application/json");
  res.setHeader("X-Telco-Customer-Authorization", `Bearer ${token}`);
  return reply(204);
}).listen(Number(process.env.PORT ?? 8080), process.env.BIND ?? "0.0.0.0");
