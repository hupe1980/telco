import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { after, before, test } from "node:test";
import axe from "axe-core";
import { chromium } from "playwright-core";

let server, browser, origin;
const publicDir = new URL("../public/", import.meta.url);
before(async () => {
  server = createServer(async (req, res) => {
    const key = new URL(req.url, "http://localhost").pathname.slice(1) || "index.html";
    if (!/^[\w.-]+$/.test(key)) {
      res.writeHead(404).end();
      return;
    }
    try {
      const data = await readFile(new URL(key, publicDir));
      res
        .writeHead(200, {
          "content-type": key.endsWith(".js")
            ? "text/javascript"
            : key.endsWith(".css")
              ? "text/css"
              : key.endsWith(".svg")
                ? "image/svg+xml"
                : "text/html",
          "cache-control": "no-store",
        })
        .end(data);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  origin = `http://127.0.0.1:${server.address().port}`;
  const executablePath = [
    process.env.CHROME_PATH,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    chromium.executablePath(),
  ].find((p) => p && existsSync(p));
  assert.ok(
    executablePath,
    "Set CHROME_PATH to Chrome or install Chromium with npx playwright-core install chromium.",
  );
  browser = await chromium.launch({ executablePath, headless: true });
});
after(async () => {
  await browser?.close();
  if (server) await new Promise((r) => server.close(r));
});

// How the customer reads the month of `bill`.
const MONTH = "November 2026";
const bill = {
  id: "00000000-0000-4000-8000-000000000001",
  number: "UE-2026-17",
  kind: "invoice",
  period: "2026-11-01",
  sealed_on: "2026-11-04",
  gross: "42.60",
  read_on: null,
};
const line = {
  line: 0,
  label: "Glasfaser 300",
  kind: "recurring",
  item: "fibre",
  from: "2026-10-10",
  to: "2026-10-31",
  amount: "35.80",
  why: "Für 22 von 31 Tagen.",
};
const stamp = "2026-11-23";
function fixture() {
  return {
    account: "account-a",
    reads: [],
    writes: [],
    objections: [],
    blocks: [],
    brokenBill: false,
    openGross: "49.00",
    usageState: "no-records",
    unavailableService: false,
    failedSubmit: false,
    failOnce: false,
    logoutCalls: 0,
    preview: 0,
    requests: [],
  };
}
const portal = "/api/v1/portal";
function overviewData(f) {
  const billing = {
    account: f.account,
    as_of: stamp,
    open:
      f.openGross === null
        ? null
        : {
            period: "2026-12",
            gross: f.openGross,
            usage_state: f.usageState,
            net: "41.18",
            vat: "7.82",
            lines: [line],
          },
    bills: f.account === "account-a" ? [bill] : [],
    objections: f.objections,
    subscriptions: [{ id: "00000000-0000-4000-8000-000000000002", plan: "small", book: "fibre@nov" }],
    plans: [
      { name: "Glasfaser 300", reference: "fibre@nov/small" },
      { name: "Glasfaser 500", reference: "fibre@nov/large" },
    ],
  };
  const service = f.unavailableService
    ? null
    : {
        as_of: stamp,
        support: { email: "hilfe@example.test", phone: "+49 30 12345" },
        receipts: [
          ...f.blocks.map((b) => ({ ...b, text: "Sperrantrag erfasst.", type: "block", date: stamp })),
          {
            id: "00000000-0000-4000-8000-000000000003",
            type: "notice",
            date: stamp,
            status: "dispatched",
            sender: "Kundenbetreuung",
            text: "Ihr neuer Termin",
            dispatch_reference: "post-1",
            read_on: null,
          },
        ],
        subscriptions: [
          {
            id: "00000000-0000-4000-8000-000000000002",
            product: "Glasfaser 300",
            state: "active",
            appointments: [{ id: "visit-1", status: "failed", appointment_on: "2026-11-19" }],
            outages: f.incident ? [{ id: f.incident.id, reported_on: f.incident.reported_on }] : [],
            outage: {
              managed: Boolean(f.incident),

              status: "reported",
              reported_on: "2026-11-18",
              date: "2026-11-18",
              estimate_cents: 2000,
              claimed_cents: 1000,
              source: "Entstördienst",
              next_step: "Leitung messen",
              expected_on: "2026-11-24",
              through: "2026-11-22",
              approved_cents: null,
              booked_cents: null,
              rule: "§ 58 Abs. 3 TKG",
            },
            switch: { status: "delayed", date: stamp },
            porting: { status: "completed", date: stamp },
            selective_blocks: f.blocks,
            arrears: null,
          },
        ],
      };
  return { billing, service, unavailable: f.unavailableService ? ["service"] : [] };
}
function mailboxData(f) {
  const { billing, service, unavailable } = overviewData(f);
  const document = (kind, data, title, issued, sender, query = "") => ({
    ref: `${kind}:${data.id}`,
    kind,
    data,
    issued,
    title,
    sender,
    read_path: `${portal}/mailbox/${kind}:${data.id}/read${query}`,
  });
  return {
    documents: [
      ...billing.bills.map((b) =>
        document("bill", b, `Abrechnung ${MONTH}`, b.sealed_on, "Abrechnung", "?version=issued"),
      ),
      ...billing.objections.map((d) =>
        document(
          "objection",
          d,
          `Einwand zur Position ${d.line + 1}`,
          d.answered_on ?? d.received_on,
          "Abrechnung",
          `?version=${d.status}`,
        ),
      ),
      ...(service?.receipts ?? []).map((r) =>
        document(
          r.type,
          r,
          r.type === "notice" ? "Vertragsmitteilung" : "Sperrauftrag",
          r.date,
          r.sender ?? "Vertragsservice",
          r.type === "block" ? `?version=${r.status}` : "",
        ),
      ),
    ],
    unavailable,
  };
}
async function routes(ctx, f) {
  await ctx.route(`${origin}/**`, async (route) => {
    const req = route.request(),
      url = new URL(req.url()),
      path = url.pathname;
    const ok = (body) => route.fulfill({ json: body });
    const noContent = () => route.fulfill({ status: 204 });
    if (path === "/session") return f.account ? ok({ account: f.account }) : route.fulfill({ status: 401 });
    if (path === "/logout") {
      ++f.logoutCalls;
      f.account = null;
      return route.fulfill({ status: 303, headers: { location: "/" } });
    }
    if (path === "/kuendigen")
      return route.fulfill({
        contentType: "text/html;charset=utf-8",
        body: "<form><button>Jetzt kündigen</button></form>",
      });
    if (!path.startsWith("/api/")) return route.continue();
    assert.ok(path.startsWith(`${portal}/`), `Unknown API path ${path}`);
    f.requests.push(path);
    if (!f.account) return route.fulfill({ status: 401 });
    if (path === `${portal}/overview`) return ok(overviewData(f));
    if (path === `${portal}/mailbox`) return ok(mailboxData(f));
    if (path.endsWith(`/bills/${bill.id}`)) {
      if (f.brokenBill)
        return route.fulfill({ status: 503, json: { detail: "Abrechnung derzeit nicht verfügbar." } });
      return ok({
        ...bill,
        net: "35.80",
        vat: "6.80",
        lines: [
          {
            ...line,
            why:
              { en: "The monthly fee covers 22 of 31 days.", "de-easy": "Sie bezahlen für 22 von 31 Tagen." }[
                url.searchParams.get("lang")
              ] || line.why,
          },
        ],
      });
    }
    if (path.endsWith("/itemisation"))
      return ok({
        prices: "gross",
        calls: [
          {
            answered_at: "2026-10-31T23:55:00+01:00",
            destination: "+4930123***",
            seconds: 61,
            billed_units: 120,
            lines: [0],
            amount: "0.38",
          },
        ],
      });
    if (path.endsWith("/verification"))
      return req.method() === "DELETE"
        ? noContent()
        : ok({ path: "/nachrechnen/example", expires_on: "2026-11-30", qr_path: "/nachrechnen/example/qr" });
    if (path.endsWith("/read")) {
      f.reads.push(path + url.search);
      return noContent();
    }
    if (path.includes("/objections/")) {
      f.writes.push(path);
      const id = path.split("/").pop(),
        saved = f.objections.find((r) => r.id === id);
      const r = saved || { id, ...req.postDataJSON(), bill: bill.id, status: "received", received_on: stamp };
      if (!saved) f.objections.push(r);
      if (f.failOnce && !f.failedSubmit) {
        f.failedSubmit = true;
        return route.abort();
      }
      return ok(r);
    }
    if (path.includes("/outages/") && f.incident) {
      const id = path.split("/").pop();
      if (req.method() === "PUT") {
        assert.deepEqual(req.postDataJSON(), {});
        f.writes.push(path);
        const receipt = { id, channel: "portal", received_on: stamp, received_at: `${stamp}T07:10:00Z` };
        f.incident.state = "received";
        f.incident.claim ??= receipt;
        if (f.failOnce && !f.failedSubmit) {
          f.failedSubmit = true;
          return route.abort();
        }
        return ok({ ...f.incident, claim: receipt });
      }
      if (path.includes("/claims/")) {
        const found = [f.omittedReceipt, f.incident.claim, ...(f.incident.claims ?? [])].find(
          (r) => r?.id === id,
        );
        return found
          ? ok(found)
          : route.fulfill({ status: 404, json: { detail: "Eingangsbeleg nicht gefunden." } });
      }
      return ok(f.incident);
    }
    if (path.includes("/blocks/")) {
      const r = { id: path.split("/").pop(), ...req.postDataJSON(), status: "requested", date: stamp };
      f.blocks.push(r);
      return ok(r);
    }
    if (path.endsWith("/preview")) {
      ++f.preview;
      const q = {
        reference: "fibre@nov/small",
        first: "46.00",
        regular: "49.00",
        first_lines: [line],
        following_lines: [line],
      };
      return ok({
        from: url.searchParams.get("from"),
        current: q,
        proposed: { ...q, reference: "fibre@nov/large", regular: "59.00" },
        assumption: "Ohne zusätzlichen Verbrauch.",
      });
    }
    throw Error(`Unexpected API ${path}`);
  });
}
async function open(t, f = fixture(), opts = {}) {
  const ctx = await browser.newContext(opts);
  t.after(() => ctx.close());
  await routes(ctx, f);
  const page = await ctx.newPage();
  page.setDefaultTimeout(6000);
  await page.goto(origin + (opts.path || "/"));
  return { ctx, page, f };
}
test("signed-out and script-free visitors can reach cancellation", async (t) => {
  const f = fixture();
  f.account = null;
  for (const javaScriptEnabled of [false, true]) {
    const { page } = await open(t, f, { javaScriptEnabled });
    if (javaScriptEnabled) {
      await page.getByRole("link", { name: "Zum Kundenkonto" }).waitFor();
      assert.equal(f.requests.length, 0);
    }
    await page.getByRole("link", { name: "Verträge hier kündigen" }).click();
    await page.getByRole("button", { name: "Jetzt kündigen" }).waitFor();
  }
});
test("reads one invoice in three modes, shares and revokes proof, retries one objection", async (t) => {
  const { page, f } = await open(t);
  const bills = page.locator("telco-bills");
  await bills.locator("summary", { hasText: MONTH }).click();
  await bills.getByText("Für 22 von 31 Tagen.", { exact: true }).last().waitFor();
  await bills.getByLabel("Lesefassung").selectOption("en");
  await bills.getByText("The monthly fee covers 22 of 31 days.").waitFor();
  await bills.getByText(/Pay the amount on that invoice/).waitFor();
  await bills.getByRole("button", { name: "Show itemised calls" }).click();
  await bills.getByText(/4930123\*\*\*/).waitFor();
  assert.match(
    await bills.getByRole("link", { name: "Save itemised calls as PDF" }).getAttribute("href"),
    /itemisation\?format=pdf$/,
  );
  await bills.getByRole("button", { name: "Verify invoice" }).click();
  assert.match(
    await bills.getByRole("link", { name: "Open verification" }).getAttribute("href"),
    /\/nachrechnen\/example$/,
  );
  await bills.getByRole("button", { name: "Revoke verification links" }).click();
  await bills.getByText("The verification links have been revoked.").waitFor();
  await bills.getByLabel("Lesefassung").selectOption("de-easy");
  await bills.getByText("Sie bezahlen für 22 von 31 Tagen.").waitFor();
  await bills.getByText("Hier stimmt etwas nicht", { exact: true }).click();
  await bills.getByLabel("Was ist falsch?").fill("Die Aktivierung war später.");
  f.failOnce = true;
  await bills.getByRole("button", { name: "Einwand senden" }).click();
  await bills.getByText(/Verbindung ist unterbrochen/).waitFor();
  await bills.getByRole("button", { name: "Einwand senden" }).click();
  await bills.getByText(/Ihr Einwand ist angekommen/).waitFor();
  assert.equal(f.objections.length, 1);
  assert.equal(f.writes[0], f.writes[1]);
  const download = page.waitForEvent("download");
  await bills.getByRole("button", { name: "Beleg speichern" }).click();
  assert.match((await download).suggestedFilename(), /^einwand-.*\.txt$/);
  await page.locator("telco-mailbox").getByText("Einwand zur Position 1").waitFor();
});
test("a closed month says that its invoice comes separately", async (t) => {
  const { page } = await open(t);
  const bills = page.locator("telco-bills");
  await bills.getByRole("heading", { name: "Abgerechnete Monate" }).waitFor();
  await bills.locator("summary", { hasText: MONTH }).click();
  await bills.getByText(/Die Rechnung für diesen Monat erhalten Sie getrennt/).waitFor();
  await bills.getByText("Für 22 von 31 Tagen.", { exact: true }).last().waitFor();
  await bills.getByText("Position beanstanden").waitFor();
  await bills.getByRole("button", { name: "Abrechnung nachrechnen" }).waitFor();
  await bills.getByLabel("Lesefassung").selectOption("de-easy");
  await bills.getByText(/Bitte bezahlen Sie nur diese Rechnung/).waitFor();
  await bills.getByLabel("Lesefassung").selectOption("en");
  await bills.getByText(/Pay the amount on that invoice/).waitFor();
});
test("shows distinct service status and request receipts and previews without changing the plan", async (t) => {
  const { page, f } = await open(t);
  const service = page.locator("telco-service");
  await service.getByText("Störung und Entschädigung").click();
  await service.getByText("Laufende Schätzung").waitFor();
  await service.getByText("Gemeldet durch: Entstördienst").waitFor();
  await service.getByText("Nächster Schritt: Leitung messen").waitFor();
  await service.getByText("Voraussichtlich am 24. Nov. 2026").waitFor();
  assert.equal(
    await service.getByRole("link", { name: "hilfe@example.test" }).getAttribute("href"),
    "mailto:hilfe@example.test",
  );
  const mail = page.locator("telco-mailbox");
  await mail.getByText("Vertragsmitteilung", { exact: true }).click();
  await mail.getByText("Versandnachweis: post-1").waitFor();
  await mail.getByText("Versandt", { exact: true }).waitFor();
  assert.equal(await service.getByText("Gutgeschrieben").count(), 0);
  await service.getByText("Anbieterwechsel und Rufnummer").click();
  await service.getByText("Verzögert").waitFor();
  await service.getByText("Abgeschlossen").waitFor();
  await service.getByText("Kostenpflichtige Dienste verwalten").click();
  await service.getByRole("button", { name: "Änderung beantragen" }).click();
  await service.getByText(/Premium-Dienste · Sperren · Beantragt/).waitFor();
  assert.equal(f.blocks.length, 1);
  const block = mail.locator("li").filter({ hasText: "Sperrauftrag" });
  await block.locator("summary").click();
  await block.getByText("Gelesen", { exact: true }).waitFor();
  assert.ok(f.reads.includes(`${portal}/mailbox/block:${f.blocks[0].id}/read?version=requested`));
  const plans = page.locator("telco-plan-preview");
  assert.equal(await plans.getByLabel("Vergleichstarif").inputValue(), "fibre@nov/large");
  await plans.getByRole("button", { name: "Kosten vergleichen" }).click();
  await plans.getByText("Ohne zusätzlichen Verbrauch.").waitFor();
  assert.equal(f.preview, 1);
  assert.equal(f.writes.length, 0);
});
test("retains unread state when a document fails and marks it after a successful retry", async (t) => {
  const f = fixture();
  f.brokenBill = true;
  f.unavailableService = true;
  const { page } = await open(t, f);
  const mail = page.locator("telco-mailbox");
  await mail.getByText("Die Vertragsbelege sind zurzeit nicht verfügbar.").waitFor();
  await mail.getByText(`Abrechnung ${MONTH}`, { exact: true }).click();
  await mail.getByText("Abrechnung derzeit nicht verfügbar.").waitFor();
  assert.deepEqual(f.reads, []);
  f.brokenBill = false;
  await mail.getByRole("button", { name: "Erneut laden", exact: true }).click();
  await mail.getByText("Gelesen", { exact: true }).waitFor();
  assert.deepEqual(f.reads, [`${portal}/mailbox/bill:${bill.id}/read?version=issued`]);
  const service = page.locator("telco-service");
  await service.getByText("Der Anschlussstatus ist zurzeit nicht verfügbar.").waitFor();
  f.unavailableService = false;
  await service.getByRole("button", { name: "Erneut laden" }).click();
  await service.getByText("Störung und Entschädigung").waitFor();
  assert.equal(f.requests.filter((p) => p === `${portal}/overview`).length, 2);
  await mail.getByRole("button", { name: "Postfach erneut laden" }).click();
  await mail.getByText("Vertragsmitteilung", { exact: true }).waitFor();
  assert.equal(await mail.getByText("Die Vertragsbelege sind zurzeit nicht verfügbar.").count(), 0);
});
test("revalidates before restoring private content and clears another tab on sign-out", async (t) => {
  const { ctx, page, f } = await open(t);
  await page.locator("telco-bills summary", { hasText: MONTH }).waitFor();
  const other = await ctx.newPage();
  await other.goto(origin);
  await other.locator("telco-bills summary", { hasText: MONTH }).waitFor();
  f.account = "account-b";
  await other.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await other.getByText("Es ist noch kein Monat abgerechnet.").waitFor();
  assert.equal(await other.getByText(MONTH, { exact: false }).count(), 0);
  await page.getByRole("button", { name: "Abmelden" }).click();
  await other.getByRole("link", { name: "Zum Kundenkonto" }).waitFor();
  assert.equal(await other.locator("telco-service").textContent(), "");
  assert.equal(f.logoutCalls, 1);
});
test("the invoice reflows at 320 pixels and exposes keyboard and accessible names", async (t) => {
  const { page } = await open(t, fixture(), { viewport: { width: 320, height: 830 } });
  await page.locator("telco-service h3").first().waitFor();
  await page.keyboard.press("Tab");
  assert.equal(await page.locator(":focus").textContent(), "Zum Inhalt");
  await page.keyboard.press("Enter");
  assert.equal(await page.locator(":focus").getAttribute("id"), "inhalt");
  const summary = page.locator("telco-bills summary", { hasText: MONTH });
  await summary.focus();
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Abrechnung nachrechnen" }).waitFor();
  const widths = await page.evaluate(() => [
    document.documentElement.clientWidth,
    document.documentElement.scrollWidth,
  ]);
  assert.ok(widths[1] <= widths[0], widths);
  await page.addScriptTag({ content: axe.source });
  const findings = await page.evaluate(async () => {
    const r = await axe.run(document, {
      runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"] },
    });
    return r.violations.map((v) => ({ id: v.id, nodes: v.nodes.map((n) => n.target) }));
  });
  assert.deepEqual(findings, []);
});

test("distinguishes a zero estimate from missing evidence and opens only an owned invoice link", async (t) => {
  const f = fixture();
  f.openGross = "0.00";
  const { page } = await open(t, f, { path: `/?bill=${bill.id}` });
  await page.getByRole("button", { name: "Abrechnung nachrechnen" }).waitFor();
  assert.match(await page.locator(".sc-amount").textContent(), /0,00/);
  await page.getByText("So setzt sich der Betrag zusammen").click();
  await page.getByText("Für diesen Zeitraum ist noch keine Nutzung eingegangen.").waitFor();
  f.usageState = "included";
  await page.reload();
  await page.getByText("So setzt sich der Betrag zusammen").click();
  await page.getByText("Die gemeldete Nutzung ist im Tarif enthalten.").waitFor();
  f.openGross = null;
  await page.goto(`${origin}/?bill=not-mine`);
  await page.getByText("Die laufende Abrechnung ist nicht verfügbar.").waitFor();
  assert.equal(await page.locator(".sc-amount").count(), 0);
  assert.equal(
    f.requests.some((path) => path.endsWith("/bills/not-mine")),
    false,
  );
});

test("passes only a valid invoice UUID through the signed-out entry", async (t) => {
  const f = fixture();
  f.account = null;
  const uuid = "00000000-0000-4000-8000-000000000011";
  const { page } = await open(t, f, { path: `/?bill=${uuid}` });
  const login = page.getByRole("link", { name: "Zum Kundenkonto" });
  await login.waitFor();
  assert.equal(await login.getAttribute("href"), `/login?bill=${uuid}`);
  await page.goto(`${origin}/?bill=https://unrelated.example`);
  await login.waitFor();
  assert.equal(await login.getAttribute("href"), "/login");
});

test("shares one overview request and acknowledges the mailbox version delivered with an answer", async (t) => {
  const f = fixture(),
    caseId = "00000000-0000-4000-8000-000000000004";
  f.objections.push({
    id: caseId,
    bill: bill.id,
    line: 0,
    received_on: stamp,
    answered_on: stamp,
    status: "answered",
    answer: "Der Betrag wurde geprüft.",
  });
  const { page } = await open(t, f);
  const mail = page.locator("telco-mailbox");
  await page.locator("telco-service h3").first().waitFor();
  await page.locator("telco-bills summary", { hasText: MONTH }).waitFor();
  await page.locator("telco-plan-preview").getByLabel("Vergleichstarif").waitFor();
  await mail.getByText("Einwand zur Position 1", { exact: true }).click();
  await mail.getByText("Der Betrag wurde geprüft.", { exact: true }).waitFor();
  await mail.getByText("Gelesen", { exact: true }).waitFor();
  assert.deepEqual(f.reads, [`${portal}/mailbox/objection:${caseId}/read?version=answered`]);
  assert.equal(f.requests.filter((p) => p === `${portal}/overview`).length, 1);
  assert.equal(f.requests.filter((p) => p === `${portal}/mailbox`).length, 1);
});

function outageFixture() {
  const f = fixture();
  f.incident = {
    id: "00000000-0000-4000-8000-000000000004",
    subscription: "00000000-0000-4000-8000-000000000002",
    reported_on: stamp,
    claim: null,
    state: "reported",
    through: stamp,
    estimate_cents: 2400,
    assessment_cents: null,
  };
  return f;
}
async function openOutage(page) {
  await page.getByText("Störung und Entschädigung", { exact: true }).click();
  await page.getByText(/^Störung vom/).click();
}

test("outage claim keeps keyboard focus, reuses a lost receipt and survives reload", async (t) => {
  const f = outageFixture();
  f.failOnce = true;
  const { page } = await open(t, f);
  await openOutage(page);
  await page.getByText("Laufende Schätzung", { exact: true }).waitFor();
  assert.equal(await page.getByText("Freigegeben", { exact: true }).count(), 0);
  const submit = page.getByRole("button", {
    name: /Entschädigung beantragen|Denselben Antrag erneut senden/,
  });
  await submit.focus();
  await page.keyboard.press("Enter");
  await page.getByText(/Verbindung ist unterbrochen/).waitFor();
  assert.equal(await submit.evaluate((n) => n === document.activeElement), true);
  await page.keyboard.press("Enter");
  await page.getByRole("status").filter({ hasText: "Ihr Eingangsbeleg ist verfügbar" }).waitFor();
  assert.equal(f.writes.length, 2);
  assert.equal(f.writes[0], f.writes[1]);
  const save = page.getByRole("button", { name: "Eingangsbeleg speichern" });
  assert.equal(await save.evaluate((n) => n === document.activeElement), true);
  await page.reload();
  await openOutage(page);
  await save.waitFor();
  const receiptId = f.incident.claim.id;
  await page.getByText(receiptId, { exact: true }).waitFor();
  const downloaded = page.waitForEvent("download");
  await save.click();
  const file = await downloaded;
  const receipt = await readFile(await file.path(), "utf8");
  assert.equal(file.suggestedFilename(), `eingangsbeleg-${receiptId}.txt`);
  assert.match(receipt, /Eingangsweg: Kundenportal/);
  assert.ok(receipt.includes(`Zeitstempel: ${stamp}T07:10:00Z`));
  assert.ok(receipt.split("\n").includes(`Eingangsbeleg: ${receiptId}`));
  assert.ok(receipt.split("\n").includes(`Störungsfall: ${f.incident.id}`));
  assert.equal(await submit.count(), 0);
  assert.equal(await page.getByText("Beantragt", { exact: true }).count(), 0);
  Object.assign(f.incident, {
    state: "pending",
    estimate_cents: null,
    assessment_cents: 2000,
    approved_cents: 2000,
    booked_cents: null,
    reference: null,
  });
  const refresh = page.getByRole("button", { name: "Stand abrufen" });
  await refresh.click();
  await page.getByText("Gutschrift freigegeben – noch nicht auf Ihrem Kundenkonto").waitFor();
  assert.equal(await page.getByText("Beleg", { exact: true }).count(), 0);
  f.incident.booking_status = "unavailable";
  await refresh.click();
  await page.getByText("Gutschrift freigegeben – Stand derzeit nicht abrufbar").waitFor();
  assert.equal(await page.getByText("Beleg", { exact: true }).count(), 0);
  Object.assign(f.incident, {
    state: "posted",
    booking_status: "posted",
    booked_cents: 2000,
    reference: "buchung-123",
  });
  await refresh.click();
  await page.getByText("buchung-123", { exact: true }).waitFor();
  await page.setViewportSize({ width: 320, height: 830 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth),
    true,
  );
  await page.addScriptTag({ content: axe.source });
  const issues = await page.evaluate(async () =>
    (
      await axe.run(document.querySelector("telco-service"), {
        runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"] },
      })
    ).violations.map((v) => v.id),
  );
  assert.deepEqual(issues, []);
  assert.equal(f.writes.length, 2);
});

test("outage refresh keeps the selected receipt and finds a saved receipt outside the listed claims", async (t) => {
  const f = outageFixture();
  const { page } = await open(t, f, {
    timezoneId: "America/Los_Angeles",
    viewport: { width: 320, height: 830 },
  });
  await openOutage(page);
  await page.getByRole("button", { name: "Entschädigung beantragen" }).click();
  await page.getByText("Antrag eingegangen. Ihr Eingangsbeleg ist verfügbar.").waitFor();
  const submitted = f.incident.claim;
  const phone = {
    id: "00000000-0000-4000-8000-000000000065",
    channel: "phone",
    received_on: "2026-10-25",
    received_at: "2026-10-25T00:30:00Z",
  };
  const written = {
    ...phone,
    id: "00000000-0000-4000-8000-000000000066",
    channel: "mail",
    received_at: "2026-10-25T01:30:00Z",
  };
  Object.assign(f.incident, { claim: phone, claims: [phone, written] });
  f.omittedReceipt = submitted;
  const refresh = page.getByRole("button", { name: "Stand abrufen" });
  const selector = page.getByLabel("Eingangsbeleg auswählen");
  const receiptNumber = (id) => page.locator("telco-service dd", { hasText: id });
  await refresh.click();
  await selector.waitFor();
  assert.equal(await selector.inputValue(), submitted.id);
  await receiptNumber(submitted.id).waitFor();
  assert.equal(await page.getByText(`Störungsfall: ${f.incident.id}`, { exact: true }).isVisible(), true);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  const label = page.getByText("Belegnummer", { exact: true });
  assert.ok(
    await label.evaluate(
      (n) => n.getBoundingClientRect().bottom <= n.nextElementSibling.getBoundingClientRect().top,
    ),
  );
  await selector.selectOption(written.id);
  await receiptNumber(written.id).waitFor();
  assert.equal(
    await page.locator("time[datetime='2026-10-25T01:30:00Z']").textContent(),
    "25.10.2026, 02:30:00 MEZ",
  );
  await selector.selectOption(phone.id);
  assert.equal(
    await page.locator("time[datetime='2026-10-25T00:30:00Z']").textContent(),
    "25.10.2026, 02:30:00 MESZ",
  );
  await page.reload();
  await openOutage(page);
  await receiptNumber(phone.id).waitFor();
  await page.getByText("Gespeicherten Beleg finden").click();
  const input = page.getByLabel("Belegnummer suchen");
  const path = `${portal}/subscriptions/${f.incident.subscription}/outages/${f.incident.id}/claims/${submitted.id}`;
  const reads = () => f.requests.filter((p) => p === path).length;
  const before = reads();
  await input.fill("abc");
  await input.press("Enter");
  await page.getByText("Geben Sie die vollständige Belegnummer mit Bindestrichen ein.").waitFor();
  await input.fill(submitted.id.toUpperCase());
  assert.equal(reads(), before);
  await input.press("Enter");
  await page.getByText("Eingangsbeleg gefunden.").waitFor();
  assert.equal(reads(), before + 1);
  await receiptNumber(submitted.id).waitFor();
  assert.equal(await selector.inputValue(), submitted.id);
  assert.ok(!page.url().includes(submitted.id));
  await refresh.click();
  await page.getByText("Fallstand aktualisiert.").waitFor();
  assert.equal(await selector.inputValue(), submitted.id);
  const save = page.getByRole("button", { name: "Eingangsbeleg speichern" });
  const downloaded = page.waitForEvent("download");
  await save.click();
  const file = await downloaded;
  assert.equal(file.suggestedFilename(), `eingangsbeleg-${submitted.id}.txt`);
  assert.ok((await readFile(await file.path(), "utf8")).includes(submitted.received_at));
  await input.fill("00000000-0000-4000-8000-000000000099");
  await input.press("Enter");
  await page.getByText("Für diese Störung wurde kein Beleg mit dieser Nummer gefunden.").waitFor();
  assert.equal(await save.isVisible(), false);
  assert.equal(f.writes.length, 1);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
});

test("outage claim refuses a mismatched acknowledgement and reuses the same request", async (t) => {
  const f = outageFixture();
  const { page } = await open(t, f);
  await openOutage(page);
  const keys = [];
  let mismatch = "channel";
  await page.route("**/outages/*/claims/*", (route) => {
    const key = route.request().url().split("/").pop();
    keys.push(key);
    const claim = {
      id: mismatch === "receipt" ? bill.id : key,
      channel: mismatch === "channel" ? "phone" : "portal",
      received_on: stamp,
      received_at: `${stamp}T12:30:00Z`,
    };
    return route.fulfill({
      json: { ...f.incident, id: mismatch === "case" ? bill.id : f.incident.id, claim },
    });
  });
  await page.getByRole("button", { name: "Entschädigung beantragen" }).click();
  await page.getByText("Der Eingangsbeleg konnte nicht bestätigt werden.").waitFor();
  assert.equal(await page.getByRole("button", { name: "Eingangsbeleg speichern" }).count(), 0);
  const retry = page.getByRole("button", { name: "Denselben Antrag erneut senden" });
  for (const field of ["receipt", "case"]) {
    mismatch = field;
    await retry.click();
    await page
      .getByText(
        field === "case"
          ? "Der Störungsfall konnte nicht bestätigt werden."
          : "Der Eingangsbeleg konnte nicht bestätigt werden.",
      )
      .waitFor();
    assert.equal(await page.getByRole("button", { name: "Eingangsbeleg speichern" }).count(), 0);
  }
  mismatch = null;
  await page.getByRole("button", { name: "Denselben Antrag erneut senden" }).click();
  await page.getByText("Antrag eingegangen. Ihr Eingangsbeleg ist verfügbar.").waitFor();
  assert.equal(keys.length, 4);
  assert.equal(new Set(keys).size, 1);
});

test("a late lookup cannot replace a newer choice and a mismatched read cannot be saved", async (t) => {
  const f = outageFixture();
  const first = { id: bill.id, channel: "desk", received_on: stamp, received_at: `${stamp}T01:12:00Z` };
  const second = { ...first, id: "00000000-0000-4000-8000-000000000051" };
  Object.assign(f.incident, { claim: first, claims: [first, second] });
  const { page } = await open(t, f);
  await openOutage(page);
  await page.getByText("Gespeicherten Beleg finden").click();
  const input = page.getByLabel("Belegnummer suchen");
  await input.fill(first.id);
  const pending = Promise.withResolvers();
  await page.route(`**/claims/${first.id}`, (route) => pending.resolve(route));
  await input.press("Enter");
  const route = await pending.promise;
  const select = page.getByLabel("Eingangsbeleg auswählen");
  await select.selectOption(second.id);
  const delivered = page.waitForResponse(route.request().url());
  await route.fulfill({ json: first });
  await (await delivered).finished();
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await page.getByText(second.id, { exact: true }).waitFor();
  assert.equal(await select.inputValue(), second.id);
  const wrong = "00000000-0000-4000-8000-000000000052";
  await page.route(`**/claims/${wrong}`, (route) => route.fulfill({ json: first }));
  await input.fill(wrong);
  await input.press("Enter");
  await page.getByText("Der Eingangsbeleg konnte nicht bestätigt werden.").waitFor();
  assert.equal(await page.getByRole("button", { name: "Eingangsbeleg speichern" }).count(), 0);
  assert.equal(f.writes.length, 0);
});

const audit = async (page, label) => {
  await page.addScriptTag({ content: axe.source });
  const found = await page.evaluate(async () => {
    const run = await window.axe.run(document, {
      runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"] },
    });
    return run.violations.map((v) => ({ id: v.id, nodes: v.nodes.map((n) => n.target) }));
  });
  assert.deepEqual(found, [], label);
  const [client, scroll] = await page.evaluate(() => [
    document.documentElement.clientWidth,
    document.documentElement.scrollWidth,
  ]);
  assert.ok(scroll <= client, `${label} scrolls sideways: ${scroll} > ${client}`);
};
const looks = ["light", "dark"].flatMap((colorScheme) =>
  [320, 1280].map((width) => ({ colorScheme, viewport: { width, height: 830 } })),
);

test("the portal passes in light and dark, on a phone and a desk, with a refusal on screen", async (t) => {
  for (const look of looks) {
    const f = fixture();
    f.brokenBill = true;
    const { page } = await open(t, f, look);
    await page.locator("telco-service h3").first().waitFor();
    await page.locator("telco-bills summary", { hasText: MONTH }).click();
    const refusal = page.locator('.sc-status[data-status="critical"]').first();
    await refusal.waitFor();
    assert.ok(await refusal.locator("svg use").getAttribute("href"));
    await audit(page, `portal, ${look.colorScheme}, ${look.viewport.width} px`);
    const lightness = await page.evaluate(() => {
      const [r, g, b] = getComputedStyle(document.body)
        .backgroundColor.match(/[\d.]+/g)
        .map(Number);
      return (r + g + b) / 3;
    });
    assert.equal(lightness < 128, look.colorScheme === "dark", "the page follows the system");
  }
});

test("every page a service serves itself passes in light and dark, on a phone and a desk", async (t) => {
  const pages = new URL("./pages/", import.meta.url);
  const css = await Promise.all(
    ["stack.css", "page.css"].map((f) => readFile(new URL(f, publicDir), "utf8")),
  );
  for (const name of ["wallet", "meter", "cancellation", "cancellation-receipt", "proof"]) {
    const html = await readFile(new URL(`${name}.html`, pages), "utf8");
    assert.ok(name === "proof" || html.includes("<style></style>"), name);
    for (const look of looks) {
      const ctx = await browser.newContext(look);
      t.after(() => ctx.close());
      const page = await ctx.newPage();
      await page.route(`${origin}/page`, (route) =>
        route.fulfill({
          contentType: "text/html;charset=utf-8",
          body: html.replace("<style></style>", () => `<style>${css.join("")}</style>`),
        }),
      );
      await page.goto(`${origin}/page`);
      await audit(page, `${name}, ${look.colorScheme}, ${look.viewport.width} px`);
    }
  }
});

test("an operator's own page keeps its type and colours, and one accent reaches the kit", async (t) => {
  const ctx = await browser.newContext();
  t.after(() => ctx.close());
  const page = await ctx.newPage();
  const host = (link) =>
    `<!doctype html><html lang="de" data-theme="light"><title>Stadtwerke</title>${link}<style>:root{--accent:rgb(120, 0, 90)}</style><h1>Stadtwerke</h1><p>Text</p><div class="sc-kit"><button>Weiter</button></div>`;
  const look = async (link) => {
    await page.route(`${origin}/host`, (route) =>
      route.fulfill({ contentType: "text/html;charset=utf-8", body: host(link) }),
    );
    await page.goto(`${origin}/host`);
    const styles = await page.evaluate(() =>
      ["html", "h1", "p"].map((s) => {
        const c = getComputedStyle(document.querySelector(s));
        return [c.fontSize, c.fontFamily, c.lineHeight, c.color, c.backgroundColor];
      }),
    );
    const button = await page.evaluate(
      () => getComputedStyle(document.querySelector("button")).backgroundColor,
    );
    await page.unroute(`${origin}/host`);
    return { styles, button };
  };
  const bare = await look("");
  const kit = await look('<link rel="stylesheet" href="/selfcare.css">');
  assert.deepEqual(kit.styles, bare.styles);
  assert.equal(kit.button, "rgb(120, 0, 90)");
});
