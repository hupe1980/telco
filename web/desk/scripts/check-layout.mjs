import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { chromium } from "playwright-core";

const url = process.env.TELCO_DESK ?? "http://127.0.0.1:5179";
const executablePath = [
  process.env.CHROME_PATH,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  chromium.executablePath(),
].find((p) => p && existsSync(p));
assert(executablePath, "Set CHROME_PATH or run npx playwright-core install chromium.");
const browser = await chromium.launch({ executablePath });
try {
  const page = await browser.newPage();
  const health = await page.request.get(new URL("/api/contractd/status", url).href);
  assert(health.ok(), "Start the estate with just dev or set TELCO_DESK to its Desk URL.");
  await page.addInitScript({ path: createRequire(import.meta.url).resolve("axe-core/axe.min.js") });
  // A view may render an error calmly and still pass axe: no request may fail.
  const failed = [];
  page.on("response", (r) => {
    const { pathname } = new URL(r.url());
    // By design: the reply drafter is optional, and an account without prepaid credit is a 404.
    const expected =
      pathname.startsWith("/api/agentd/") ||
      (r.status() === 404 && pathname.startsWith("/api/chargingd/prepaid/wallets/"));
    if (r.status() >= 400 && !expected) failed.push(`${r.status()} ${pathname}`);
  });
  await page.goto(url);
  const nav = page.getByRole("navigation", { name: "Bereiche" });
  await nav.waitFor();
  const routes = await nav.getByRole("link").evaluateAll((links) => links.map((a) => a.href));
  assert(routes.length > 0, "Expected workspace links in the Desk sidebar");
  routes.push(new URL("/dev/gallery", url).href);
  for (const [width, colorScheme, contrast] of [
    [320, "light", "no-preference"],
    [320, "dark", "more"],
    [1280, "light", "more"],
    [1280, "dark", "no-preference"],
  ]) {
    await page.setViewportSize({ width, height: 800 });
    await page.emulateMedia({ colorScheme, contrast });
    for (const route of routes) {
      await page.goto(route, { waitUntil: "networkidle" });
      await page.getByRole("heading", { level: 1 }).waitFor();
      const label = `${new URL(route).pathname} at ${width}px, ${colorScheme}, contrast ${contrast}`;
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), label);
      const issues = await page.evaluate(async () =>
        (await window.axe.run()).violations.map((v) => [v.id, v.nodes.map((n) => n.target)]),
      );
      assert.deepEqual(issues, [], label);
    }
  }

  await page.setViewportSize({ width: 320, height: 740 });
  await page.goto(url);
  const toggle = page.getByRole("button", { name: "Bereiche" });
  await toggle.click();
  const last = nav.getByRole("link").last();
  await last.focus();
  await page.keyboard.press("Escape");
  assert(await toggle.evaluate((el) => el === document.activeElement), "Escape returns to Bereiche");
  await toggle.click();
  await last.click();
  await nav.waitFor({ state: "hidden" });
  await page.keyboard.press("Control+k");
  await page.keyboard.type("netz");
  await page.keyboard.press("Enter");
  await page.getByRole("heading", { level: 1, name: "Netz" }).waitFor();
  await page.keyboard.press("/");
  assert(await page.getByLabel("Kunden suchen").evaluate((el) => el === document.activeElement));
  if (process.argv.includes("--seeded")) {
    const search = page.getByLabel("Kunden suchen");
    await search.fill("Anna");
    await search.press("Enter");
    const account = page.getByRole("link", { name: /KD-\d+/ }).first();
    const target = await account.getAttribute("href");
    await account.click();
    await page.waitForURL((location) => location.pathname === target);
    const history = page.locator("section", { has: page.getByRole("heading", { name: "Verlauf" }) });
    await history.getByRole("listitem").first().waitFor();
    const invoice = page.getByRole("link", { name: /^UE-/ }).first();
    const number = (await invoice.textContent()).trim();
    await invoice.click();
    await page.getByRole("heading", { level: 1, name: number }).waitFor();
    const parent = page.getByRole("link", { name: "Zum Konto" });
    assert.equal(await parent.getAttribute("href"), target);
    assert(await parent.evaluate((el) => el.getBoundingClientRect().bottom <= innerHeight));
    await page.getByRole("table", { name: "Übergebene Positionen" }).waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const violations = await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id));
    assert.deepEqual(violations, [], "The closed month at 320px");
    // The explanation, opened by the clerk and again from its own address, in dark and light.
    const positions = page.getByRole("list", { name: "Abgerechnete Positionen" });
    await positions.locator("summary").first().press("Enter");
    await page.waitForURL((location) => location.searchParams.has("warum"));
    for (const colorScheme of ["dark", "light"]) {
      await page.emulateMedia({ colorScheme, contrast: "no-preference" });
      await page.reload();
      await positions.locator("details[open]").waitFor();
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      const found = await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id));
      assert.deepEqual(found, [], `Opened explanation at 320px, ${colorScheme}`);
    }
    await parent.click();
    await invoice.waitFor();
    assert.equal(new URL(page.url()).pathname, target);
    console.log(
      "Seeded mobile journey passed: global search, account, closed month, explanation and return to the same account.",
    );
  }
  assert.deepEqual(failed, [], "Every request of every view succeeds");
  console.log(
    `${routes.length} Desk workspaces passed reflow and axe checks in light, dark and more contrast.`,
  );
} finally {
  await browser.close();
}
