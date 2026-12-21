import { changes, current } from "./session.js";
export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (value == null || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? "" : String(value));
  }
  for (const child of children.flat(Infinity)) if (child != null) node.append(child);
  return node;
}
export const paragraph = (text, cls) => el("p", { class: cls }, text);
export const stack = (...content) => el("div", { class: "sc-stack" }, ...content);
export const card = (...content) => el("div", { class: "sc-card sc-stack" }, ...content);
export const grid = (...content) => el("div", { class: "sc-grid" }, ...content);
export const heading = (text) => el("h3", {}, text);
export const muted = (text) => paragraph(text, "sc-muted");
export const button = (text, fn, cls = "sc-secondary") =>
  el("button", { type: "button", class: cls, onclick: fn }, text);
export const field = (text, node) => el("label", {}, text, node);
export const details = (title, ...nodes) => el("details", {}, el("summary", {}, title), ...nodes);
export const live = () => el("div", { "aria-live": "polite", "aria-atomic": "true" });
const icons = new URL("./icons.svg", import.meta.url).href;
const SVG = "http://www.w3.org/2000/svg";
/** A state as word, icon and tint: "critical" or "done", as in the shared design. */
export function status(tone, message) {
  const svg = document.createElementNS(SVG, "svg");
  const use = document.createElementNS(SVG, "use");
  use.setAttribute("href", `${icons}#${{ critical: "warn", info: "info" }[tone] ?? "check"}`);
  svg.setAttribute("aria-hidden", "true");
  svg.append(use);
  return el("p", { class: "sc-status", "data-status": tone }, svg, el("span", {}, message));
}
export function feedback(target, message, error = false) {
  target.replaceChildren(status(error ? "critical" : "done", message));
}
export function errorText(error) {
  return error instanceof TypeError
    ? "Die Verbindung ist unterbrochen. Bitte erneut versuchen."
    : error.message;
}
export function money(value, lang = "de") {
  if (value == null || value === "" || !Number.isFinite(Number(value)))
    return lang === "en" ? "Unavailable" : "Nicht verfügbar";
  return new Intl.NumberFormat(lang === "en" ? "en-GB" : "de-DE", {
    style: "currency",
    currency: "EUR",
  }).format(value);
}
export function date(value, lang = "de") {
  if (!value) return "—";
  if (!/^\d{4}-\d{2}(?:-\d{2})?$/.test(value)) return value;
  const precision = value.length === 7 ? "month" : "day";
  const opts =
    precision === "month"
      ? { month: "long", year: "numeric" }
      : { day: "numeric", month: "short", year: "numeric" };
  return new Intl.DateTimeFormat(lang === "en" ? "en-GB" : "de-DE", { ...opts, timeZone: "UTC" }).format(
    new Date(`${precision === "month" ? `${value}-01` : value}T12:00:00Z`),
  );
}
export function euroCents(value) {
  if (!Number.isSafeInteger(value)) return money(null);
  const cents = BigInt(value);
  const absolute = cents < 0n ? -cents : cents;
  return money(`${cents < 0n ? "-" : ""}${absolute / 100n}.${String(absolute % 100n).padStart(2, "0")}`);
}
export const endpoint = (id) => encodeURIComponent(id);
export function saveText(name, text) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  const link = el("a", { href: url, download: name });
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
export class KitElement extends HTMLElement {
  connect = () => this.load();
  connectedCallback() {
    this.classList.add("sc-kit");
    changes.addEventListener("session", this.connect);
    this.load();
  }
  disconnectedCallback() {
    changes.removeEventListener("session", this.connect);
    this.revision++;
    this.replaceChildren();
  }
  revision = 0;
  async load() {
    const version = ++this.revision;
    this.replaceChildren();
    if (!current()) {
      this.removeAttribute("aria-busy");
      return;
    }
    this.setAttribute("aria-busy", "true");
    this.append(muted("Wird geladen …"));
    try {
      const content = await this.view();
      if (version === this.revision) this.replaceChildren(content);
    } catch (error) {
      if (version === this.revision)
        this.replaceChildren(
          stack(
            status("critical", errorText(error)),
            button("Erneut laden", () => this.load()),
          ),
        );
    } finally {
      if (version === this.revision) this.removeAttribute("aria-busy");
    }
  }
}
