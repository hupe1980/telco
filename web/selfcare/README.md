# Fibre self-care

Optional customer web components (native ES modules and CSS) over the headless [portal API](../../services/portald): a running bill estimate, sealed invoices in German, Leichte Sprache or English with line objections and verification links, service status and outage claims, tariff previews and a mailbox. The owning services supply every amount and explanation.

Serve the contents of [public](public) from the customer origin, either as the reference page or by embedding selected components in your own accessible page.

## Embed in an operator website

```html
<link rel="stylesheet" href="/selfcare.css">
<script type="module" src="/selfcare.js"></script>

<telco-session></telco-session>
<section aria-labelledby="invoices">
  <h2 id="invoices">Meine Rechnungen</h2>
  <telco-bills></telco-bills>
</section>
<section aria-labelledby="line">
  <h2 id="line">Anschluss &amp; Termine</h2>
  <telco-service support-url="/kontakt"></telco-service>
</section>
<a href="/kuendigen">Verträge hier kündigen</a>
```

| Element | Customer journey |
|---|---|
| `telco-session` | Sign in and sign out using the operator's identity adapter. |
| `telco-bills` | Read an estimate, save an invoice, request [fixed-line itemisation](../../site/content/docs/voice-itemisation.md), share a verification link or object to a line. |
| `telco-service` | Inspect appointments, outage compensation, switching and porting. Select an intake or recover its **Eingangsbeleg** by UUID. The saved receipt shows the original channel and Berlin time. Request or lift a selective block and distinguish requests from network confirmations. The service supplies operator contact details. The optional `support-url` adds a same-origin contact page. |
| `telco-plan-preview` | Select an active line, a tariff and a date. Compare both paths for the switch month and the following month. The quote has no contract effect. |
| `telco-mailbox` | Read invoice, objection, cancellation, notice and block records. A successful open records the read state. Issuer and dispatch evidence come from the source record. |

Each element uses native controls and light DOM. Keep the surrounding page's heading hierarchy, language and skip navigation. To apply brand colours, override the `--sc-ink`, `--sc-accent`, `--sc-paper`, `--sc-card` and `--sc-focus` properties. Check foreground contrast and focus visibility after changing colours.

## Connect a customer session

Use the [customer edge configuration](../../deploy/selfcare/Caddyfile) on its own origin, or build your own client against the [portal OpenAPI contract](../../services/portald/openapi.yaml). `GET /session` returns `{"account":"<uuid>"}` or HTTP 401. `GET /login` and `POST /logout` belong to the operator's identity adapter. The edge supplies the session’s account credential to the headless API under `/api/v1/portal/`.

When the operator changes accounts inside the same page, call `refreshSession()` from `/selfcare.js`. It clears the private DOM, aborts pending reads, invalidates the other tabs and loads the current session.

An original invoice can link to `/?bill=<invoice-uuid>` to open the matching invoice after sign-in. Public verification links expose limited billing evidence during their validity window. A new link replaces the previous one. The gateway also serves the script-free cancellation form at `/kuendigen` and bill verification at `/nachrechnen/<token>`.

## Verify changes

Run `npm ci && npm run check` here (or `just selfcare-check` from the root for the gateway and edge too). The suite lints the modules and drives a real Chromium against customer API fixtures; set `CHROME_PATH` or run `npx playwright-core install chromium` if no system Chrome is found. Before an operator rollout, review the branded pages with screen-reader users and Leichte Sprache readers, including sign-in, partial data, downloads and an interrupted submission. [Customer portal guide](../../site/content/docs/selfcare.md)
