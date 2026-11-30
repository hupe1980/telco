// Host applications call refreshSession after a login or account change.
// The browser receives an account identity; the edge supplies upstream credentials.
let identity;
let lifetime = new AbortController();
let probe = 0;
let overviewRequest;
const events = new EventTarget();
const tabs = typeof BroadcastChannel === "function" ? new BroadcastChannel("telco-customer-session") : null;
tabs?.addEventListener("message", ({ data }) => {
  if (data === "logout") {
    ++probe;
    resetSession(null);
  }
  if (data === "refresh" && !document.hidden) void refreshSession();
});
export function logout() {
  ++probe;
  resetSession(null);
  tabs?.postMessage("logout");
}
export function accountChanged() {
  tabs?.postMessage("refresh");
  return refreshSession();
}
export const changes = events;
export const current = () => identity;
const epoch = () => lifetime.signal;
export function resetSession(account) {
  lifetime.abort();
  lifetime = new AbortController();
  overviewRequest = undefined;
  identity = account;
  for (const block of document.querySelectorAll("[data-sc-private]")) block.hidden = !identity;
  for (const block of document.querySelectorAll("[data-sc-guest]")) block.hidden = account !== null;
  events.dispatchEvent(new Event("session"));
}
export async function refreshSession() {
  const turn = ++probe;
  resetSession(undefined);
  try {
    const res = await fetch("/session", { credentials: "same-origin", cache: "no-store", redirect: "error" });
    if (res.status !== 401 && !res.ok) throw new Error("session");
    const data = res.status === 401 ? null : await res.json();
    if (data && (typeof data.account !== "string" || !data.account)) throw new Error("session");
    if (turn !== probe) return;
    const account = data?.account ?? null;
    if (account !== identity) resetSession(account);
  } catch {
    if (turn !== probe) return;
    resetSession(null);
    events.dispatchEvent(new Event("session-error"));
  }
}
const portalBase = "/api/v1/portal/";
export function portalUrl(path) {
  const url = new URL(path, location.origin + portalBase);
  if (url.origin !== location.origin || !url.pathname.startsWith(portalBase))
    throw new Error("Ungültiger Verweis im Kundenkonto.");
  return url.href;
}
export async function api(path, options = {}) {
  const signal = epoch();
  if (!identity) throw new Error("Bitte melden Sie sich erneut an.");
  const { method = "GET", body } = options;
  const res = await fetch(portalUrl(path), {
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal,
    method,
    headers:
      body === undefined
        ? { Accept: "application/json" }
        : { Accept: "application/json", "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) {
    if (res.status === 401 && !signal.aborted) logout();
    const problem = await res.json().catch(() => ({}));
    const error = new Error(
      problem.detail || "Die Anfrage konnte nicht abgeschlossen werden. Bitte erneut versuchen.",
    );
    error.status = res.status;
    throw error;
  }
  if (res.status === 204) return null;
  return res.json();
}
export async function overview(section) {
  overviewRequest ??= api("overview");
  const request = overviewRequest;
  try {
    const page = await request;
    if (page.unavailable.includes(section) || page[section] == null) {
      throw new Error(
        section === "billing"
          ? "Die Abrechnung ist zurzeit nicht verfügbar."
          : "Der Anschlussstatus ist zurzeit nicht verfügbar.",
      );
    }
    return page[section];
  } catch (error) {
    if (overviewRequest === request) clearOverview();
    throw error;
  }
}
export function clearOverview() {
  overviewRequest = undefined;
}
export function invalidate() {
  clearOverview();
  events.dispatchEvent(new Event("documents"));
}
window.addEventListener("pagehide", () => {
  ++probe;
  resetSession(undefined);
});
window.addEventListener("pageshow", (event) => {
  if (event.persisted) void refreshSession();
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    ++probe;
    resetSession(undefined);
  } else void refreshSession();
});
