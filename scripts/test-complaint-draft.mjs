// Exercise the generated German document in a browser; intercept the synthetic filing URL locally.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const require = createRequire(new URL("../web/desk/package.json", import.meta.url));
const { chromium } = require("playwright-core");
const axe = require("axe-core");
const executablePath = [
  process.env.CHROME_PATH, chromium.executablePath(),
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/chromium", "/usr/bin/google-chrome",
].find((path) => path && existsSync(path));
const cli = process.env.TELCO_BIN ?? join(process.env.CARGO_TARGET_DIR ?? join(root, "target"), "debug", "telco");
const inputs = ["registry", "crm", "portal"].map((n) => join(root, "samples/complaints", n + ".json"));
const review = JSON.parse(execFileSync(cli, ["complaints", "review", ...inputs]));
const html = execFileSync(cli, ["complaints", "draft", ...inputs, "--reviewed", review.review_sha256]);
const browser = await chromium.launch({ executablePath });
const tmp = mkdtempSync(join(tmpdir(), "complaint-page-"));
try {
  const path = join(tmp, "draft.html");
  writeFileSync(path, html);
  const page = await browser.newPage();
  const filing = "https://beispielnetz.example/beschwerde";
  const requests = [];
  await page.route(/^https?:/, async (route) => {
    requests.push(route.request().url());
    await route.fulfill({ contentType: "text/html", body: '<html lang="de"><title>Testformular</title><h1>Testformular</h1></html>' });
  });
  await page.goto(pathToFileURL(path).href);
  await page.getByRole("heading", { level: 1, name: "Beschwerdeverfahren" }).waitFor();
  const table = page.getByRole("table", { name: /Abgeschlossene Beschwerden/ });
  assert.equal(await table.getByRole("rowheader").count(), 4);
  assert.match(await table.getByRole("row", { name: /Vertragsdurchführung/ }).innerText(), /Keine abgeschlossenen Beschwerden/);
  await page.evaluate(axe.source);
  for (const width of [320, 1100]) {
    await page.setViewportSize({ width, height: 800 });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const violations = await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id));
    assert.deepEqual(violations, []);
  }
  assert.deepEqual(requests, []);
  const link = page.getByRole("link", { name: /Beschwerde einreichen/ });
  await page.keyboard.press("Tab");
  assert(await link.evaluate((el) => el === document.activeElement));
  await page.keyboard.press("Enter");
  await page.getByRole("heading", { name: "Testformular" }).waitFor();
  assert.deepEqual(requests, [filing]);
  console.log("German complaint draft passed keyboard navigation, heading and table checks, reflow and axe.");
} finally {
  await browser.close();
  rmSync(tmp, { recursive: true, force: true });
}
