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
  const health = await page.request.get(new URL("/api/contractd/health", url).href);
  assert(health.ok(), "Start the estate with just dev or set TELCO_DESK to its Desk URL.");
  await page.addInitScript({ path: createRequire(import.meta.url).resolve("axe-core/axe.min.js") });
  await page.goto(url);
  const nav = page.getByRole("navigation", { name: "Bereiche" });
  await nav.waitFor();
  const routes = await nav.getByRole("link").evaluateAll((links) => links.map((a) => a.href));
  assert(routes.length > 0, "Expected workspace links in the Desk sidebar");
  for (const [width, colorScheme] of [
    [320, "light"],
    [1280, "dark"],
  ]) {
    await page.setViewportSize({ width, height: 800 });
    await page.emulateMedia({ colorScheme });
    for (const route of routes) {
      await page.goto(route, { waitUntil: "networkidle" });
      await page.getByRole("heading", { level: 1 }).waitFor();
      const label = `${new URL(route).pathname} at ${width}px`;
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
  assert(await page.getByLabel("Kunden suchen").evaluate((el) => el === document.activeElement));
  if (process.argv.includes("--seeded")) {
    const search = page.getByLabel("Kunden suchen");
    await search.fill("Anna");
    await search.press("Enter");
    const account = page.getByRole("link", { name: /KD-\d+/ }).first();
    const target = await account.getAttribute("href");
    await account.click();
    await page.waitForURL((location) => location.pathname === target);
    const invoice = page.getByRole("link", { name: /^RE-/ }).first();
    const number = (await invoice.textContent()).trim();
    await invoice.click();
    await page.getByRole("heading", { level: 1, name: number }).waitFor();
    const parent = page.getByRole("link", { name: "Zum Konto" });
    assert.equal(await parent.getAttribute("href"), target);
    assert(await parent.evaluate((el) => el.getBoundingClientRect().bottom <= innerHeight));
    const disclosure = page.getByText("Weitere Aktionen", { exact: true });
    const exportLink = page.getByRole("link", { name: "TMF-Rechnungsdaten (JSON)", includeHidden: true });
    assert(await page.getByRole("link", { name: "PDF herunterladen" }).isVisible());
    assert(!(await exportLink.isVisible()), "Machine exports start collapsed");
    await disclosure.press("Enter");
    await page.getByRole("link", { name: "TMF-Rechnungsdaten (JSON)" }).waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const violations = await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id));
    assert.deepEqual(violations, [], "Invoice actions at 320px");
    await disclosure.press("Enter");
    await parent.click();
    await invoice.waitFor();
    assert.equal(new URL(page.url()).pathname, target);
    console.log(
      "Seeded mobile journey passed: global search, account, sealed invoice and return to the same account.",
    );
  }
  console.log(`${routes.length} Desk workspaces passed reflow and axe checks in light and dark layouts.`);
} finally {
  await browser.close();
}
