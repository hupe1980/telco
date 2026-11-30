import { Bills } from "./bills.js";
import { Mailbox } from "./mailbox.js";
import { Plans } from "./plans.js";
import { Service } from "./service.js";
import { accountChanged, changes, current, logout, refreshSession } from "./session.js";
import { el, muted } from "./ui.js";

const billReference = new URLSearchParams(location.search).get("bill");
const loginPath =
  billReference && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(billReference)
    ? `/login?bill=${billReference}`
    : "/login";
for (const link of document.querySelectorAll("[data-sc-guest] a[href='/login']"))
  link.setAttribute("href", loginPath);
class Session extends HTMLElement {
  draw = () => {
    const account = current();
    if (account === undefined) {
      this.replaceChildren(muted("Anmeldung wird geprüft …"));
      return;
    }
    if (!account) {
      this.replaceChildren(el("a", { href: loginPath }, "Anmelden"));
      return;
    }
    this.replaceChildren(
      el(
        "form",
        {
          action: "/logout",
          method: "post",
          onsubmit: (event) => {
            // Keep native form navigation even as session reset clears this component.
            event.preventDefault();
            const submission = el("form", { action: "/logout", method: "post", hidden: true });
            document.body.append(submission);
            logout();
            submission.submit();
          },
        },
        el("button", { type: "submit", class: "sc-link" }, "Abmelden"),
      ),
    );
  };
  unavailable = () => {
    this.replaceChildren(
      el(
        "div",
        { class: "sc-row" },
        muted("Anmeldung nicht verfügbar."),
        el(
          "button",
          { class: "sc-link", type: "button", onclick: () => refreshSession() },
          "Erneut versuchen",
        ),
      ),
    );
  };
  connectedCallback() {
    this.classList.add("sc-kit");
    changes.addEventListener("session", this.draw);
    changes.addEventListener("session-error", this.unavailable);
    this.draw();
  }
  disconnectedCallback() {
    changes.removeEventListener("session", this.draw);
    changes.removeEventListener("session-error", this.unavailable);
  }
}
for (const [tag, component] of [
  ["telco-session", Session],
  ["telco-bills", Bills],
  ["telco-service", Service],
  ["telco-plan-preview", Plans],
  ["telco-mailbox", Mailbox],
]) {
  if (!customElements.get(tag)) customElements.define(tag, component);
}
void refreshSession();

export { accountChanged as refreshSession };
