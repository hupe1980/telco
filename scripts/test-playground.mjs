// Run against a local Zola preview using the Desk's browser test dependencies.
import assert from "node:assert/strict";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { gunzipSync, gzipSync } from "node:zlib";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(new URL("../web/desk/package.json", import.meta.url));
const { chromium } = require("playwright-core");
const executablePath = [
  process.env.CHROME_PATH,
  chromium.executablePath(),
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/chromium",
  "/usr/bin/google-chrome",
].find((path) => path && existsSync(path));
const browser = await chromium.launch({ executablePath });
const tmp = mkdtempSync(join(tmpdir(), "telco-candidates-"));
const root = fileURLToPath(new URL("../", import.meta.url));
const cli = process.env.TELCO_BIN ?? join(process.env.CARGO_TARGET_DIR ?? join(root, "target"), "debug", "telco");
function checkBook(book, name, expected) {
  const checked = spawnSync(cli, ["price", "check", book], { encoding: "utf8" });
  if (checked.error) throw checked.error;
  assert.equal(checked.status, expected, checked.stdout + checked.stderr);
  assert((checked.stdout + checked.stderr).includes((expected ? "✗ " : "✓ ") + name));
}
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(30_000);
  await page.addInitScript({ path: require.resolve("axe-core/axe.min.js") });
  await page.goto(process.argv[2] ?? "http://localhost:1111/playground/");
  const cases = page.getByRole("group", { name: "Billing scenarios" }).getByRole("button");
  const invoice = page.locator(".pg-total");
  const testName = page.getByLabel("Test name", { exact: true });
  const download = page.getByRole("button", { name: "Download TOML" });
  const share = page.getByRole("button", { name: "Copy scenario link" });
  const base = page.url().split("#")[0];
  const scenarioLink = (scenario) => base + "#s=" + gzipSync(JSON.stringify(scenario)).toString("base64url");
  await page.locator("#pg-source summary").click();
  async function downloadCase(name, bookDir) {
    await testName.fill(name);
    const url = page.url();
    const sourceBefore = await page.getByLabel("TOML source").inputValue();
    const requests = [];
    const observe = (req) => { if (/^https?:/.test(req.url())) requests.push(req.url()); };
    page.on("request", observe);
    try {
      const pending = page.waitForEvent("download");
      await download.press("Enter");
      const file = await pending;
      assert.equal(file.suggestedFilename(), name + ".toml");
      const path = join(bookDir, "tests", file.suggestedFilename());
      await file.saveAs(path);
      assert.equal(page.url(), url);
      assert.deepEqual(requests, []);
      assert.equal(await page.getByLabel("TOML source").inputValue(), sourceBefore);
      assert.match(await page.locator("#pg-revision").innerText(), /sha256:[0-9a-f]{64}/);
      return path;
    } finally { page.off("request", observe); }
  }
  for (const name of ["Fibre", "Mobile", "Business"]) {
    await page.getByRole("button", { name, exact: true }).click();
    const book = "example-" + name.toLowerCase();
    const local = join(tmp, book);
    cpSync(join(root, "pricebooks", book), local, { recursive: true });
    assert.equal(await cases.count(), 3);
    for (const button of await cases.all()) {
      await button.click();
      const quoted = await button.locator("strong").innerText();
      assert.match(quoted, /€/);
      assert.equal(await invoice.innerText(), quoted);
      const caseName = "check-" + (await button.locator("span").evaluate((el) => el.firstChild.textContent)).toLowerCase().replaceAll(" ", "-");
      const path = await downloadCase(caseName, local);
      checkBook(local, caseName, 0);
      if (caseName === "check-over-allowance") {
        const clean = readFileSync(path, "utf8");
        assert.match(clean, /gross = "12.99"/);
        writeFileSync(path, clean.replace('gross = "12.99"', 'gross = "13.00"'));
        checkBook(local, caseName, 1);
        writeFileSync(path, clean);
      }
    }
  }
  await page.getByRole("button", { name: "Mobile", exact: true }).click();
  await page.getByRole("button", { name: /Over allowance/ }).click();
  await page.getByLabel("Price book file").selectOption({ label: "plans/smart-25.toml" });
  const source = page.getByLabel("TOML source");
  await source.fill((await source.inputValue()).replace('amount = "9.99"', 'amount = "10.99"'));
  await page.waitForFunction(() => document.querySelector(".pg-total")?.textContent.includes("13,99"));
  assert.match(await page.locator("#pg-check-count").innerText(), /failed/);
  const currentText = await source.inputValue();
  await source.fill("[plan.");
  assert(await download.isDisabled());
  await page.getByRole("heading", { name: "Invoice unavailable" }).waitFor();
  assert(await download.isDisabled());
  await source.fill(currentText);
  await invoice.waitFor();
  await testName.fill("retry-download");
  const cancelled = page.waitForEvent("download");
  await download.click();
  await (await cancelled).cancel();
  await testName.fill("overage");
  await download.click();
  assert.match(await page.locator("#pg-export-status").innerText(), /already exists/);
  const edited = await downloadCase("edited-allowance", join(tmp, "example-mobile"));
  assert.match(readFileSync(edited, "utf8"), /gross = "13.99"/);
  const localEdited = join(tmp, "example-mobile");
  writeFileSync(join(localEdited, "plans/smart-25.toml"), await source.inputValue());
  checkBook(localEdited, "overage", 1);
  // Other promises now fail, but the candidate must pass against the matching source.
  const all = spawnSync(cli, ["price", "check", localEdited], { encoding: "utf8" });
  assert.match(all.stdout + all.stderr, /✓ edited-allowance/);
  await page.getByRole("button", { name: "Copy scenario link" }).click();
  await page.waitForFunction(() => location.hash.startsWith("#s="));
  const sharedScenario = JSON.parse(gunzipSync(Buffer.from(page.url().split("#s=")[1], "base64url")));
  await page.reload();
  assert.equal((await invoice.innerText()).replace(/\s/g, ""), "13,99€");
  await page.locator("#pg-settings summary").click();
  await page.locator("#pg-source summary").click();
  const records = page.getByLabel("Usage records (JSON)");
  // A fractional token could otherwise round to a plausible integer in JavaScript.
  for (const quantity of ["9007199254740993", "1.00000000000000001"]) {
    await records.fill('{"id":"u","kind":"data","date":"2026-11-01","quantity":' + quantity + '}');
    assert(await download.isDisabled());
    await page.getByText(/Enter quantities as whole numbers/).waitFor();
  }
  await records.fill("{");
  assert(await download.isDisabled());
  await page.getByRole("heading", { name: "Invoice unavailable" }).waitFor();
  assert.equal(await invoice.count(), 0);
  assert(await page.getByRole("button", { name: "Copy scenario link" }).isDisabled());
  await page.getByRole("button", { name: /At allowance/ }).click();
  assert.equal((await invoice.innerText()).replace(/\s/g, ""), "10,99€");
  for (const [width, colorScheme] of [[320, "light"], [1280, "dark"]]) {
    await page.setViewportSize({ width, height: 800 });
    await page.emulateMedia({ colorScheme });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const violations = await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id));
    assert.deepEqual(violations, []);
  }
  // Follow a shared link in the same tab, then recover an unavailable plan by keyboard.
  const missing = { ...sharedScenario, plan: "retired-plan" };
  await page.goto(scenarioLink(missing));
  const choose = page.getByRole("button", { name: "Choose another plan" });
  await choose.waitFor();
  assert.equal(await invoice.count(), 0);
  await page.locator("#pg-source summary").click();
  assert(await download.isDisabled());
  await choose.press("Enter");
  const plan = page.getByLabel("Plan", { exact: true });
  assert(await plan.evaluate((el) => el === document.activeElement));
  assert.equal(await plan.inputValue(), missing.plan);
  assert.equal(await plan.getAttribute("aria-invalid"), "true");
  assert.match(await page.getByRole("alert").innerText(), /retired-plan/);
  assert.deepEqual(await page.evaluate(async () => (await window.axe.run()).violations.map((v) => v.id)), []);
  await plan.press("s");
  assert.equal(await plan.inputValue(), "smart-25");
  await invoice.waitFor();
  assert.equal((await invoice.innerText()).replace(/\s/g, ""), "13,99€");
  assert.equal(page.url(), base);

  // A source rename must not silently select its new ID. Restoring the source recovers the original bill.
  const editable = { ...sharedScenario, files: sharedScenario.files.filter((f) => !f.name.startsWith("tests/")) };
  await page.goto(scenarioLink(editable));
  await page.waitForFunction(() => document.querySelector("#pg-file")?.options.length === 3);
  await page.locator("#pg-source summary").click();
  await page.getByLabel("Price book file").selectOption({ label: "plans/smart-25.toml" });
  const original = await source.inputValue();
  await source.fill(original.replaceAll("plan.smart-25", "plan.renamed"));
  await choose.waitFor();
  assert(await download.isDisabled());
  assert.equal(await plan.inputValue(), "smart-25");
  await source.fill(original);
  await invoice.waitFor();
  assert.equal((await invoice.innerText()).replace(/\s/g, ""), "13,99€");
  assert.equal(await plan.getAttribute("aria-invalid"), null);
  assert(await download.isEnabled());

  // Hold each asynchronous share step until the user has moved to another scenario.
  await page.evaluate(() => {
    const bytes = Response.prototype.arrayBuffer;
    Response.prototype.arrayBuffer = async function () {
      await new Promise((resolve) => { window.finishCompression = resolve; });
      return bytes.call(this);
    };
    window.restoreBytes = () => { Response.prototype.arrayBuffer = bytes; };
    window.clipboardWrites = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
      writeText: (link) => new Promise((resolve) => {
        window.clipboardWrites.push(link);
        window.finishClipboard = resolve;
      }),
    } });
  });
  await share.click();
  await page.waitForFunction(() => !!window.finishCompression);
  await page.getByRole("button", { name: /At allowance/ }).click();
  await page.evaluate(() => { window.finishCompression(); window.restoreBytes(); });
  await share.click();
  await page.waitForFunction(() => !!window.finishClipboard);
  const copied = JSON.parse(gunzipSync(Buffer.from(page.url().split("#s=")[1], "base64url")));
  assert.equal(copied.usage[0].quantity, 25_000_000_000);
  assert.deepEqual(await page.evaluate(() => window.clipboardWrites), [page.url()]);
  await page.getByRole("button", { name: /Below allowance/ }).click();
  await page.evaluate(() => window.finishClipboard());
  assert.equal(page.url(), base);
  assert.equal(await page.locator("#pg-shared").innerText(), "");

  for (const files of [[], [{ name: "book.toml", text: "" }, null]]) {
    await page.goto(scenarioLink({ ...sharedScenario, files }));
    await page.getByText(/Opened the Fibre sample because the link could not be loaded/).waitFor();
    assert.equal(page.url(), base);
  }
  console.log("Nine native-checked downloads passed in Chromium, including one-cent failures, plan recovery, share races and accessibility checks.");
} finally {
  await browser.close();
  rmSync(tmp, { recursive: true, force: true });
}
