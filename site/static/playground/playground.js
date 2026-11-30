// WebAssembly owns all pricing. Render shared tariff text only through text nodes.

const root = document.querySelector(".pg");
const $ = (id) => document.getElementById(id);
const MAX_LINK_BYTES = 256 * 1024; // what a share link may decompress to

/** An element with attributes and children; strings become text nodes. */
function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === false || v === null || v === undefined) continue;
    if (k === "class") el.className = v;
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false) continue;
    el.append(typeof c === "string" || typeof c === "number" ? document.createTextNode(String(c)) : c);
  }
  return el;
}

/** replaceChildren that skips empty slots, as `h` does. */
const fill = (el, ...children) => el.replaceChildren(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));

const eur = new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" });
const money = (s) => eur.format(s);
const pct = (s) => `${Number(s).toLocaleString("de-DE")} %`;


// ---------------------------------------------------------------- the module

let wasm;
async function load() {
  if (typeof WebAssembly !== "object") {
    throw new Error("This browser does not support WebAssembly.");
  }
  const res = await fetch(root.dataset.wasm);
  if (!res.ok) throw new Error(`the module did not load (${res.status})`);
  // A server that sends the wrong content type defeats streaming; bytes always work.
  const { instance } = await WebAssembly.instantiate(await res.arrayBuffer(), {});
  wasm = instance.exports;
}

const enc = new TextEncoder();
const dec = new TextDecoder();
function call(request) {
  const input = enc.encode(JSON.stringify(request));
  if (input.length > 512 * 1024) return { refused: { message: "This request exceeds the playground’s 512 KiB limit." } };
  const ptr = wasm.tw_alloc(input.length);
  if (!ptr) throw new Error("The browser could not allocate the rating buffer.");
  new Uint8Array(wasm.memory.buffer, ptr, input.length).set(input);
  const packed = wasm.tw_call(ptr, input.length);
  wasm.tw_free(ptr, input.length);
  const out = Number(packed >> 32n);
  const len = Number(packed & 0xffffffffn);
  const text = dec.decode(new Uint8Array(wasm.memory.buffer, out, len));
  wasm.tw_free(out, len);
  return JSON.parse(text);
}

// ---------------------------------------------------------------- the state

// Each case supplies rating inputs. Totals and explanations always come from the engine.
const mobile = (gb) => [{ id: "d1", kind: "data", date: "2026-11-03", quantity: gb * 1_000_000_000 }];
const samples = {
  "example-fibre": {
    name: "Fibre", title: "Follow the welcome discount",
    intro: "Compare a mid-month connection, a full month and the first bill after the offer ends.",
    plan: "glasfaser-1000", start: "2026-10-16",
    cases: [
      ["First bill", "Oct 2026", { period: "2026-10", usage: [{ id: "c1", kind: "calls-mobile", date: "2026-10-20", quantity: 754 }] }],
      ["Full month", "Nov 2026", { period: "2026-11" }],
      ["After discount", "Jan 2027", { period: "2027-01" }],
    ],
  },
  "example-mobile": {
    name: "Mobile", title: "Cross the data allowance",
    intro: "Smart 25 includes 25 GB. Try a month below, at or above the allowance.",
    plan: "smart-25", start: "2026-01-01",
    cases: [
      ["Below allowance", "20 GB", { usage: mobile(20) }],
      ["At allowance", "25 GB", { usage: mobile(25) }],
      ["Over allowance", "26.5 GB", { usage: mobile(26.5) }],
    ],
  },
  "example-business": {
    name: "Business", title: "Go from net price to invoice",
    intro: "See how a full month, a partial month and a wholesale line change the net charges and VAT.",
    plan: "business-fibre", start: "2026-01-01",
    cases: [
      ["Full month", "Retail fibre", {}],
      ["Mid-month start", "16 Nov", { start: "2026-11-16" }],
      ["Wholesale line", "Bitstream", { plan: "bitstrom" }],
    ],
  },
};
const state = { book: "example-fibre", files: [], file: 0, plan: "", start: "2026-10-16", end: "", period: "2026-10", usage: [] };
const drafts = new Map();
function inputs(sample, i) {
  return { plan: sample.plan, start: sample.start, end: "", period: "2026-11", usage: [], ...sample.cases[i][2] };
}

// ---------------------------------------------------------------- share links

const b64url = (bytes) => btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join("")).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const unb64url = (s) => Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

async function pack() {
  const { book, files, plan, start, end, period, usage } = state;
  const json = enc.encode(JSON.stringify({ book, files, plan, start, end, period, usage }));
  if (json.byteLength > MAX_LINK_BYTES) throw new Error("This scenario is too large for a share link.");
  const gz = await new Response(new Blob([json]).stream().pipeThrough(new CompressionStream("gzip"))).arrayBuffer();
  return b64url(new Uint8Array(gz));
}

/** The state in a link, decompressed — but never more than MAX_LINK_BYTES of it. */
async function unpack(s) {
  if (s.length > 2 * MAX_LINK_BYTES) throw new Error("The shared link exceeds the size limit.");
  const stream = new Blob([unb64url(s)]).stream().pipeThrough(new DecompressionStream("gzip"));
  const reader = stream.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > MAX_LINK_BYTES) {
      await reader.cancel();
      throw new Error("the shared state is larger than the playground takes");
    }
    chunks.push(value);
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.length;
  }
  const saved = exactInputs(dec.decode(all));
  if (!saved || !["book", "plan", "start", "end", "period"].every((key) => typeof saved[key] === "string")
      || !Array.isArray(saved.usage) || !Array.isArray(saved.files) || !saved.files.length || saved.files.length > 64
      || !saved.files.every((f) => f && typeof f.name === "string" && typeof f.text === "string")) {
    throw new Error("The saved billing inputs or source files are incomplete.");
  }
  const { book, files, plan, start, end, period, usage } = saved;
  return { book, files, plan, start, end, period, usage };
}

function drawFiles() {
  $("pg-file").replaceChildren(...state.files.map((file, i) => h("option", { value: i }, file.name)));
  $("pg-file").value = state.file;
  $("pg-text").value = state.files[state.file]?.text ?? "";
}

function drawPlans(plans) {
  const select = $("pg-plan");
  const available = plans.some((p) => p.id === state.plan);
  select.disabled = !plans.length;
  select.replaceChildren(...plans.map((p) => h("option", { value: p.id }, p.name)));
  if (available) {
    select.removeAttribute("aria-invalid");
    select.removeAttribute("aria-describedby");
  } else {
    select.prepend(h("option", { value: state.plan, disabled: true }, "Unavailable · " + (state.plan || "(empty)")));
    select.setAttribute("aria-invalid", "true");
    select.setAttribute("aria-describedby", "pg-refusal-reason");
  }
  select.value = state.plan;
  return available;
}

function noBill(message, details = "", recovery = null) {
  $("pg-bill").replaceChildren();
  $("pg-msg").replaceChildren(h("div", { class: "pg-refusal", role: "alert" },
    h("h2", {}, "Invoice unavailable"), h("p", { id: "pg-refusal-reason" }, message),
    details ? h("p", { class: "pg-note" }, details) : null, recovery));
  $("pg-announcement").textContent = "";
}

function showRefusal(r) {
  noBill(r.message, [r.code, r.at, r.rule, r.fix].filter(Boolean).join(" · "));
}

const month = new Intl.DateTimeFormat("en-GB", { month: "long", year: "numeric", timeZone: "UTC" });
function drawBill({ charges, totals, book }) {
  const byId = new Map(charges.map((charge) => [charge.id, charge]));
  const open = new Set([...$("pg-bill").querySelectorAll("details[open]")].map((el) => el.dataset.line));
  const rows = totals.lines.map((line) => {
    const why = line.charges.map((id) => byId.get(id)?.explanation).filter(Boolean);
    const label = h("span", { lang: "de" }, line.label);
    const amount = h("strong", { class: "pg-amount" }, money(line.amount));
    if (!why.length) return h("li", { class: "pg-plain" }, label, amount);
    const key = JSON.stringify([state.book, state.plan, line.kind, line.item]);
    return h("li", {}, h("details", { "data-line": key, open: open.has(key) }, h("summary", {}, label, amount),
      ...why.map((w) => h("p", { lang: "de" }, w))));
  });
  const included = charges.filter((c) => c.kind === "included").map((c) => h("li", { lang: "de" }, c.explanation));
  const row = (label, amount) => h("div", {}, h("dt", {}, label), h("dd", {}, money(amount)));
  const period = month.format(new Date(state.period + "-01T00:00:00Z"));
  $("pg-msg").replaceChildren();
  fill($("pg-bill"),
    h("div", { class: "pg-bill-head" },
      h("div", { class: "pg-bill-meta" }, h("h2", {}, "Invoice preview"), h("span", {}, period)),
      h("strong", { class: "pg-total" }, money(totals.gross)),
      h("p", {}, "Total incl. VAT · ", h("span", { lang: "de" }, $("pg-plan").selectedOptions[0]?.textContent))),
    h("div", { class: "pg-paper" },
      h("h3", {}, totals.prices === "net" ? "Net charges" : "Charges incl. VAT"),
      rows.length ? h("ul", { class: "pg-lines" }, rows) : h("p", {}, "No charges for this month."),
      included.length ? h("ul", { class: "pg-included" }, included) : null,
      h("dl", { class: "pg-sum" }, row("Subtotal excl. VAT", totals.net),
        ...totals.by_rate.map((r) => row("VAT · " + pct(r.rate), r.vat)), row("Invoice total", totals.gross)),
      h("small", { class: "pg-seal" }, book.id, " / ", book.version, " · ", book.hash.slice(0, 19))));
  $("pg-announcement").textContent = period + " invoice total " + money(totals.gross);
}

function drawTests(tests) {
  const failed = tests.filter((t) => !t.passed).length;
  $("pg-check-count").textContent = tests.length === 0 ? "No tests" : failed ? failed + " failed" : tests.length + " passed";
  $("pg-check-count").classList.toggle("pg-failed", failed > 0);
  fill($("pg-tests"), h("h3", {}, "Golden tests"), h("ul", {}, tests.map((t) =>
    h("li", {}, h("strong", { class: t.passed ? "pg-pass" : "pg-failed" }, t.passed ? "Pass " : "Fail "),
      t.name, t.diffs.length ? h("ul", {}, t.diffs.map((d) => h("li", {}, d))) : null))));
}

function matchesInputs(expected) {
  return ["start", "end", "period", "plan"].every((k) => state[k] === expected[k])
    && JSON.stringify(state.usage) === JSON.stringify(expected.usage);
}

function updateCases() {
  const sample = samples[state.book];
  [...$("pg-cases").children].forEach((button, i) => {
    button.setAttribute("aria-pressed", String(!button.disabled && !$("pg-usage").hasAttribute("aria-invalid") && matchesInputs(inputs(sample, i))));
  });
}

let checkedFiles;
let checked;
function scenario() {
  const { files, plan, start, end, period, usage } = state;
  return { op: "rate", files, plan, start, end: end || null, period, usage };
}

function clearExport() {
  $("pg-download").disabled = true;
  $("pg-export-status").textContent = "";
  $("pg-revision").textContent = "";
}

function downloadTest(event) {
  event.preventDefault();
  if ($("pg-download").disabled) return;
  const result = call({ ...scenario(), candidate: $("pg-case-name").value });
  if (result.refused) {
    $("pg-export-status").textContent = result.refused.message;
    return;
  }
  const { filename, text } = result.ok;
  const url = URL.createObjectURL(new Blob([text], { type: "application/toml;charset=utf-8" }));
  try {
    h("a", { href: url, download: filename }).click();
    $("pg-export-status").textContent = "Prepared " + filename + " for download.";
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}

function run() {
  $("pg-bill").inert = false;
  clearExport();
  const sourceChanged = checkedFiles !== state.files;
  if (sourceChanged) {
    checked = call({ op: "check", files: state.files });
    checkedFiles = state.files;
    const sample = samples[state.book];
    [...$("pg-cases").children].forEach((button, i) => {
      const rated = checked.ok && call({ op: "rate", files: state.files, ...inputs(sample, i), end: null });
      button.disabled = !rated?.ok;
      button.querySelector("strong").textContent = rated?.ok ? money(rated.ok.totals.gross) : "—";
    });
  }
  if (checked.refused) {
    $("pg-plan").replaceChildren();
    $("pg-plan").disabled = true;
    $("pg-plan").removeAttribute("aria-invalid");
    $("pg-plan").removeAttribute("aria-describedby");
    updateCases();
    $("pg-check-count").textContent = "Source error";
    $("pg-check-count").classList.add("pg-failed");
    $("pg-tests").replaceChildren();
    return showRefusal(checked.refused);
  }
  const plans = checked.ok.book.plans;
  const available = drawPlans(plans);
  if (sourceChanged) drawTests(checked.ok.tests);
  updateCases();
  if (!available) {
    const action = h("button", { type: "button" }, plans.length ? "Choose another plan" : "Edit tariff source");
    action.addEventListener("click", () => {
      $(plans.length ? "pg-settings" : "pg-source").open = true;
      $(plans.length ? "pg-plan" : "pg-text").focus();
    });
    const reason = state.plan ? "This book has no plan named “" + state.plan + "”." : "The scenario has no selected plan.";
    return noBill(reason, "", action);
  }
  if ($("pg-usage").hasAttribute("aria-invalid")) return noBill($("pg-usage").validationMessage);
  const answer = call(scenario());
  if (answer.refused) return showRefusal(answer.refused);
  drawBill(answer.ok);
  const { id, version, hash } = answer.ok.book;
  fill($("pg-revision"), h("strong", {}, id + " / " + version), h("br"), h("code", {}, hash));
  $("pg-download").disabled = false;
}

let timer;
function soon() {
  clearExport();
  $("pg-bill").inert = true;
  $("pg-announcement").textContent = "";
  clearTimeout(timer);
  timer = setTimeout(run, 120);
}

function syncControls() {
  $("pg-usage").setCustomValidity("");
  const sample = samples[state.book];
  const preset = sample.cases.find((_, i) => matchesInputs(inputs(sample, i)));
  $("pg-case-name").value = preset
    ? sample.name.toLowerCase() + "-" + preset[0].toLowerCase().replaceAll(" ", "-")
    : "tariff-example";
  for (const key of ["start", "end", "period"]) $("pg-" + key).value = state[key];
  $("pg-usage").value = state.usage.length ? JSON.stringify(state.usage, null, 2) : "";
  $("pg-usage").removeAttribute("aria-invalid");
  $("pg-share").disabled = false;
}

function pickCase(i) {
  Object.assign(state, inputs(samples[state.book], i));
  syncControls();
  run();
}

function drawSample() {
  const sample = samples[state.book];
  for (const button of $("pg-books").children) button.setAttribute("aria-pressed", String(button.value === state.book));
  $("pg-scenario").textContent = sample.title;
  $("pg-intro").textContent = sample.intro;
  $("pg-cases").replaceChildren(...sample.cases.map(([name, hint], i) =>
    h("button", { type: "button", value: i }, h("span", {}, name, h("small", {}, hint)), h("strong", {}))));
  drawFiles();
  syncControls();
}

function openBook(id) {
  const sample = samples[id];
  const { ok } = call({ op: "sample", book: id });
  Object.assign(state, { book: id, files: ok.files, file: 0 }, inputs(sample, 0));
}

async function main() {
  window.addEventListener("hashchange", (event) => {
    if ([event.oldURL, event.newURL].some((href) => new URL(href).hash.startsWith("#s="))) location.reload();
  });
  $("pg-loading").textContent = "Loading the local rating engine…";
  await load();
  openBook(state.book);
  const shared = location.hash.startsWith("#s=") ? location.hash.slice(3) : "";
  if (shared) {
    try {
      const saved = await unpack(shared);
      if (!Object.hasOwn(samples, saved.book)) throw new Error("Unknown sample book.");
      openBook(saved.book);
      Object.assign(state, saved);
    } catch (error) {
      history.replaceState(history.state, "", location.href.split("#")[0]);
      $("pg-shared").textContent = "Opened the Fibre sample because the link could not be loaded. " + error.message;
    }
  }
  $("pg-books").replaceChildren(...Object.entries(samples).map(([id, sample]) => h("button", { type: "button", value: id }, sample.name)));
  drawSample();
  run();
  let shareRevision = 0;
  function invalidateShare() {
    shareRevision++;
    $("pg-shared").textContent = "";
    if (location.hash.startsWith("#s=")) history.replaceState(history.state, "", location.href.split("#")[0]);
  }
  $("pg-export").addEventListener("submit", downloadTest);
  $("pg-case-name").addEventListener("input", () => { $("pg-export-status").textContent = ""; });
  $("pg-workspace").hidden = false;
  $("pg-loading").hidden = true;

  $("pg-books").addEventListener("click", (event) => {
    const id = event.target.closest("button")?.value;
    if (!id || id === state.book) return;
    invalidateShare();
    drafts.set(state.book, { state: { ...state }, usage: $("pg-usage").value });
    const draft = drafts.get(id);
    if (draft) Object.assign(state, draft.state);
    else openBook(id);
    drawSample();
    if (draft) {
      $("pg-usage").value = draft.usage;
      readUsage();
    }
    run();
  });
  $("pg-cases").addEventListener("click", (event) => {
    const button = event.target.closest("button");
    if (button) {
      const i = Number(button.value);
      if (!matchesInputs(inputs(samples[state.book], i)) || $("pg-usage").hasAttribute("aria-invalid")) invalidateShare();
      pickCase(i);
    }
  });
  $("pg-file").addEventListener("change", (event) => {
    state.file = Number(event.target.value);
    $("pg-text").value = state.files[state.file].text;
  });
  $("pg-text").addEventListener("input", (event) => {
    invalidateShare();
    state.files[state.file].text = event.target.value;
    checkedFiles = undefined;
    soon();
  });
  for (const key of ["plan", "start", "end", "period"]) {
    $("pg-" + key).addEventListener("input", (event) => {
      invalidateShare();
      state[key] = event.target.value;
      soon();
    });
  }
  $("pg-usage").addEventListener("input", () => { invalidateShare(); readUsage(); soon(); });
  $("pg-share").addEventListener("click", async () => {
    const revision = ++shareRevision;
    try {
      const link = location.href.split("#")[0] + "#s=" + await pack();
      if (revision !== shareRevision) return;
      history.replaceState(null, "", link);
      let message = "Scenario link is in the address bar.";
      try {
        await navigator.clipboard.writeText(link);
        message = "Scenario link copied.";
      } catch { /* The address bar also works without clipboard access. */ }
      if (revision === shareRevision) $("pg-shared").textContent = message + (link.length > 8000 ? " Some apps may truncate this long link." : "");
    } catch (error) {
      if (revision === shareRevision) $("pg-shared").textContent = "Could not share this scenario. " + error.message;
    }
  });
}

// Inspect the numeric tokens before a rounded JSON Number can become a different usage quantity.
// JSON strings (including source files and record IDs) are skipped whole.
function exactInputs(text) {
  if (text.length > 512 * 1024 || enc.encode(text).length > 512 * 1024) throw new Error("The inputs exceed the 512 KiB limit.");
  const value = JSON.parse(text);
  for (const token of text.matchAll(/"(?:\\.|[^"\\])*"|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g)) {
    if (token[1] && (!/^\d+$/.test(token[1]) || !Number.isSafeInteger(Number(token[1])))) {
      throw new Error("Enter quantities as whole numbers from 0 to 9007199254740991.");
    }
  }
  return value;
}

function readUsage() {
  const field = $("pg-usage");
  try {
    const parsed = exactInputs(field.value.trim() || "[]");
    if (!parsed || typeof parsed !== "object") throw new Error();
    state.usage = Array.isArray(parsed) ? parsed : [parsed];
    field.setCustomValidity("");
    field.removeAttribute("aria-invalid");
    $("pg-share").disabled = false;
  } catch (error) {
    field.setCustomValidity(error instanceof SyntaxError || !error.message ? "Enter a usage record or an array of records as valid JSON." : error.message);
    field.setAttribute("aria-invalid", "true");
    $("pg-share").disabled = true;
  }
}

main().catch((error) => {
  $("pg-loading").textContent = "The playground could not start. " + error.message;
  $("pg-share").disabled = true;
});
