// The playground: the telco core as WebAssembly (crates/telco-wasm), a price book on the
// left, the bill and its golden tests on the right. No framework and no server: the
// module answers JSON, this file draws it.
//
// Every text from a book or an answer reaches the page as a text node — never as HTML —
// because a shared link is somebody else's input.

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
const money = (s) => eur.format(Number(s));
const pct = (s) => `${Number(s).toLocaleString("de-DE")} %`;
const day = (iso) => (iso ? iso.split("-").reverse().join(".") : "");

// ---------------------------------------------------------------- the module

let wasm;
async function load() {
  if (typeof WebAssembly !== "object") {
    $("pg-unsupported").hidden = false;
    throw new Error("no WebAssembly");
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
  const ptr = wasm.tw_alloc(input.length);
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

const state = {
  book: "example-fibre",
  files: [],
  file: 0,
  plan: "",
  start: "2026-10-16",
  end: "",
  period: "2026-10",
  usage: [],
};

// ---------------------------------------------------------------- share links

const b64url = (bytes) => btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const unb64url = (s) => Uint8Array.from(atob(s.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

async function pack() {
  const { book, files, plan, start, end, period, usage } = state;
  const json = enc.encode(JSON.stringify({ book, files, plan, start, end, period, usage }));
  const gz = await new Response(new Blob([json]).stream().pipeThrough(new CompressionStream("gzip"))).arrayBuffer();
  return b64url(new Uint8Array(gz));
}

/** The state in a link, decompressed — but never more than MAX_LINK_BYTES of it. */
async function unpack(s) {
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
  const s2 = JSON.parse(dec.decode(all));
  const str = (v, d) => (typeof v === "string" ? v : d);
  return {
    book: str(s2.book, state.book),
    files: Array.isArray(s2.files) ? s2.files.filter((f) => f && typeof f.name === "string" && typeof f.text === "string").slice(0, 64) : [],
    plan: str(s2.plan, ""),
    start: str(s2.start, state.start),
    end: str(s2.end, ""),
    period: str(s2.period, state.period),
    usage: Array.isArray(s2.usage) ? s2.usage : [],
  };
}

// ---------------------------------------------------------------- drawing

function drawTabs() {
  const tabs = $("pg-tabs");
  tabs.replaceChildren(
    ...state.files.map((f, i) =>
      h(
        "button",
        {
          type: "button",
          role: "tab",
          class: "pg-tab",
          "aria-selected": String(i === state.file),
          tabindex: i === state.file ? "0" : "-1",
          "aria-controls": "pg-text",
        },
        f.name,
      ),
    ),
  );
  [...tabs.children].forEach((t, i) => {
    t.addEventListener("click", () => select(i));
  });
  $("pg-text").value = state.files[state.file]?.text ?? "";
}

function select(i) {
  state.file = i;
  drawTabs();
  $("pg-tabs").children[i]?.focus();
}

function refusal(r) {
  return h(
    "div",
    { class: "pg-refusal", role: "alert" },
    h("p", {}, h("strong", {}, r.message)),
    h(
      "p",
      { class: "pg-note" },
      h("code", {}, r.code),
      r.at ? ` · ${r.at}` : "",
      r.rule ? ` · ${r.rule}` : "",
    ),
    r.fix ? h("p", {}, `Fix: ${r.fix}`) : null,
  );
}

function drawPlans(plans) {
  const select = $("pg-plan");
  const ids = plans.map((p) => p.id);
  if (!ids.includes(state.plan)) state.plan = ids[0] ?? "";
  const same = [...select.options].map((o) => o.value).join() === ids.join();
  if (!same) select.replaceChildren(...plans.map((p) => h("option", { value: p.id, title: p.id }, p.name)));
  select.value = state.plan;
}

/** A refusal above the bill; the last good bill stays, dimmed, until the next one. */
function drawBill(answer) {
  const bill = $("pg-bill");
  if (answer.refused) {
    bill.classList.add("pg-stale");
    $("pg-msg").replaceChildren(refusal(answer.refused));
    return;
  }
  bill.classList.remove("pg-stale");
  $("pg-msg").replaceChildren();
  const { charges, totals, book } = answer.ok;
  const byId = new Map(charges.map((c) => [c.id, c]));
  const rows = totals.lines.map((l) => {
    const why = l.charges.map((id) => byId.get(id)?.explanation).filter(Boolean);
    return h(
      "li",
      { class: "pg-line" },
      h("span", { class: "pg-label" }, l.label),
      h("span", { class: "pg-amount" }, money(l.amount)),
      why.length ? h("details", {}, h("summary", {}, "Warum?"), ...why.map((w) => h("p", {}, w))) : null,
    );
  });
  const included = charges.filter((c) => c.kind === "included").map((c) => h("li", { class: "pg-included" }, c.explanation));
  const rates = totals.by_rate.flatMap((r) => [
    h("div", {}, h("dt", {}, `Netto (${pct(r.rate)} USt)`), h("dd", {}, money(r.net))),
    h("div", {}, h("dt", {}, `USt ${pct(r.rate)}`), h("dd", {}, money(r.vat))),
  ]);
  fill(
    bill,
    h(
      "div",
      { class: "pg-bill-head" },
      h("h2", {}, `Rechnung ${new Date(`${state.period}-01`).toLocaleDateString("de-DE", { month: "long", year: "numeric" })}`),
      h("span", { class: "pg-total" }, money(totals.gross)),
    ),
    rows.length ? h("ol", { class: "pg-lines" }, rows) : h("p", { class: "pg-note" }, "Nothing to bill in this month."),
    included.length ? h("ul", { class: "pg-lines" }, included) : null,
    h("dl", { class: "pg-sum" }, rates, h("div", { class: "pg-gross" }, h("dt", {}, "Summe"), h("dd", {}, money(totals.gross)))),
    h("p", { class: "pg-note" }, `Preisbuch ${book.id} ${book.version} · ${book.hash.slice(0, 19)}…`),
  );
}

function drawTests(tests) {
  const failed = tests.filter((t) => !t.passed).length;
  $("pg-tests").replaceChildren(
    h(
      "div",
      { class: "pg-bill-head" },
      h("h2", {}, "Golden tests"),
      h("span", { class: failed ? "pg-badge pg-bad" : "pg-badge pg-good" }, failed ? `${failed} red` : `all ${tests.length} green`),
    ),
    h(
      "ul",
      { class: "pg-testlist" },
      tests.map((t) =>
        h(
          "li",
          { class: t.passed ? "pg-pass" : "pg-fail" },
          h("span", { "aria-hidden": "true" }, t.passed ? "✓ " : "✗ "),
          t.name,
          h("span", { class: "sr-only" }, t.passed ? " passed" : " failed"),
          t.diffs.length ? h("ul", { class: "pg-diffs" }, t.diffs.map((d) => h("li", {}, d))) : null,
        ),
      ),
    ),
  );
}

// ---------------------------------------------------------------- the loop

function run() {
  const status = $("pg-status");
  const checked = call({ op: "check", files: state.files });
  if (checked.refused) {
    status.replaceChildren(refusal(checked.refused));
    $("pg-bill").classList.add("pg-stale");
    $("pg-tests").classList.add("pg-stale");
    return;
  }
  $("pg-tests").classList.remove("pg-stale");
  const { book, tests } = checked.ok;
  status.replaceChildren(
    h("span", { class: "pg-ok" }, "✓ "),
    `${book.id} ${book.version} · ${book.plans.length} plan${book.plans.length === 1 ? "" : "s"} · ${tests.length} tests`,
  );
  drawPlans(book.plans);
  drawTests(tests);
  drawBill(
    call({
      op: "rate",
      files: state.files,
      plan: state.plan,
      start: state.start,
      end: state.end || null,
      period: state.period,
      usage: state.usage,
    }),
  );
}

let timer;
const soon = () => {
  clearTimeout(timer);
  timer = setTimeout(run, 120);
};

function controls() {
  $("pg-start").value = state.start;
  $("pg-end").value = state.end;
  $("pg-period").value = state.period;
  $("pg-usage").value = state.usage.length ? JSON.stringify(state.usage, null, 1) : "";
  $("pg-usage-count").textContent = state.usage.length ? `(${state.usage.length})` : "";
}

function openBook(id) {
  const answer = call({ op: "sample", book: id });
  if (answer.refused) return;
  const books = answer.ok.books;
  const select = $("pg-book");
  if (!select.options.length) {
    select.replaceChildren(...books.map((b) => h("option", { value: b }, b.replace("example-", ""))));
  }
  select.value = id;
  state.book = id;
  state.files = answer.ok.files;
  state.file = 0;
  state.plan = "";
  if (id === "example-fibre" && !state.usage.length) {
    state.usage = [{ id: "c1", kind: "calls-mobile", date: "2026-10-20", quantity: 754 }];
  } else if (id !== "example-fibre") {
    state.usage = [];
  }
}

async function main() {
  await load();
  openBook(state.book);
  const shared = location.hash.startsWith("#s=") ? location.hash.slice(3) : "";
  if (shared) {
    try {
      Object.assign(state, await unpack(shared), { file: 0 });
      if (!state.files.length) openBook(state.book);
      $("pg-book").value = state.book;
    } catch (e) {
      $("pg-shared").textContent = `The shared link could not be opened: ${e.message}`;
    }
  }
  drawTabs();
  controls();
  run();

  $("pg-text").addEventListener("input", (e) => {
    state.files[state.file].text = e.target.value;
    soon();
  });
  // Tab inserts two spaces, as an editor would; Escape leaves the field for the keyboard.
  $("pg-text").addEventListener("keydown", (e) => {
    if (e.key === "Tab" && !e.shiftKey && !e.altKey) {
      e.preventDefault();
      e.target.setRangeText("  ", e.target.selectionStart, e.target.selectionEnd, "end");
      e.target.dispatchEvent(new Event("input"));
    }
  });
  $("pg-tabs").addEventListener("keydown", (e) => {
    const n = state.files.length;
    if (e.key === "ArrowRight") select((state.file + 1) % n);
    if (e.key === "ArrowLeft") select((state.file + n - 1) % n);
  });
  $("pg-book").addEventListener("change", (e) => {
    openBook(e.target.value);
    drawTabs();
    controls();
    run();
  });
  $("pg-plan").addEventListener("change", (e) => {
    state.plan = e.target.value;
    run();
  });
  for (const [id, key] of [["pg-start", "start"], ["pg-end", "end"], ["pg-period", "period"]]) {
    $(id).addEventListener("input", (e) => {
      state[key] = e.target.value;
      soon();
    });
  }
  $("pg-usage").addEventListener("input", (e) => {
    try {
      const parsed = e.target.value.trim() ? JSON.parse(e.target.value) : [];
      state.usage = Array.isArray(parsed) ? parsed : [parsed];
      $("pg-usage-count").textContent = state.usage.length ? `(${state.usage.length})` : "";
      e.target.removeAttribute("aria-invalid");
      soon();
    } catch {
      e.target.setAttribute("aria-invalid", "true");
    }
  });
  $("pg-share").addEventListener("click", async () => {
    const link = `${location.origin}${location.pathname}#s=${await pack()}`;
    history.replaceState(null, "", link);
    if (link.length > 8000) {
      $("pg-shared").textContent = "The link is long; some chat apps cut links past 8 000 characters.";
    }
    try {
      await navigator.clipboard.writeText(link);
      $("pg-shared").textContent = "Link copied.";
    } catch {
      $("pg-shared").textContent = "The link is in the address bar.";
    }
  });
}

main().catch((e) => {
  if (e.message !== "no WebAssembly") {
    $("pg-status").replaceChildren(h("span", { class: "pg-error" }, `The playground could not start: ${e.message}`));
  }
});
