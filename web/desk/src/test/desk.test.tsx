import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { Problem } from "../ui/bits";
import { BillFrame } from "../views/Rechnung";
import { open, serve } from "./edge";

afterEach(() => vi.unstubAllGlobals());

describe("a service's problem", () => {
  it("is shown verbatim, with its code, service and fix", () => {
    render(
      <Problem
        error={
          new ApiError(
            "billd",
            422,
            "bill.held",
            "invoice email missing for a business account",
            "invoice_email",
          )
        }
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("invoice email missing for a business account");
    expect(screen.getByRole("alert")).toHaveTextContent("bill.held");
    expect(screen.getByRole("alert")).toHaveTextContent("billd");
    expect(screen.getByRole("alert")).toHaveTextContent("invoice_email");
  });

  it("names the service that cannot be reached", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Promise.reject(new TypeError("network"))),
    );
    open("/");
    expect(await screen.findAllByText(/antwortet nicht/)).not.toHaveLength(0);
  });
});

describe("the bill frame", () => {
  it("runs nothing: an empty sandbox and the page as srcdoc", () => {
    render(<BillFrame html="<h1>Rechnung</h1><script>parent.x=1</script>" title="Rechnung R-1" />);
    const frame = screen.getByTitle("Rechnung R-1");
    expect(frame).toHaveAttribute("sandbox", "");
    expect(frame.getAttribute("sandbox")).not.toMatch(/allow-scripts|allow-same-origin/);
    expect(frame.getAttribute("srcdoc")).toContain("<h1>Rechnung</h1>");
  });
});

describe("Konten", () => {
  it("asks nothing until two characters", async () => {
    const seen = serve({ "/api/billd/clock": { today: "2026-10-05", kind: "test" } });
    open("/konten?q=M");
    expect(await screen.findByText("Ab zwei Zeichen wird gesucht.")).toBeInTheDocument();
    expect(seen.filter((p) => p.startsWith("/api/contractd/customers"))).toEqual([]);
  });

  it("searches from two characters and links each account", async () => {
    serve({
      "/api/contractd/customers": [
        {
          id: "c1",
          name: "Erika Mustermann",
          city: "Köln",
          consumer: true,
          accounts: [{ id: "a1", number: "KD-000001" }],
        },
      ],
    });
    open("/konten?q=Mu");
    expect(await screen.findByText("Erika Mustermann")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: /KD-000001/ })).toHaveAttribute("href", "/konten/a1");
  });
});

describe("Eingang", () => {
  it("says so calmly when nothing is open", async () => {
    serve({
      "/api/billd/holds": [],
      "/api/contractd/health": { service: "contractd", status: "ok", clock: "test", subscribers: [] },
    });
    open("/");
    expect(await screen.findByText(/Nichts offen\./)).toBeInTheDocument();
  });

  it("shows a held month with its fix and a link to the account", async () => {
    serve({
      "/api/billd/holds": [
        {
          billing_account: "a1",
          customer_number: "KD-000002",
          name: "Beispiel GmbH",
          period: "2026-10",
          code: "bill.einvoice-invalid",
          rules: ["BR-DE-7"],
          fix: { field: "invoice_email", operation: "POST /billing-accounts/{id}/invoice-email" },
          since: "2026-11-01",
        },
      ],
      "/api/contractd/health": { service: "contractd", status: "ok", clock: "test", subscribers: [] },
    });
    open("/");
    expect(await screen.findByText("Beispiel GmbH")).toBeInTheDocument();
    expect(screen.getByText("invoice_email")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "E-Mail eintragen" })).toBeInTheDocument();
    expect(screen.getAllByRole("link").some((l) => l.getAttribute("href") === "/konten/a1")).toBe(true);
  });
});

describe("Webhooks", () => {
  const crm = {
    name: "crm",
    url: "https://crm.example/telco",
    types: ["de.telco.contract.*"],
    owner: "crm",
    configured: false,
    pending: 2,
    attempts: 3,
    last_error: "the endpoint answered 503",
    paused: false,
  };

  it("shows each service's webhooks and whether they arrive", async () => {
    serve({
      "/api/contractd/webhooks": [crm],
      "/api/billd/webhooks": [],
    });
    open("/webhooks");
    expect(await screen.findByText("https://crm.example/telco")).toBeInTheDocument();
    expect(screen.getByText(/Fehler · 2 offen/)).toBeInTheDocument();
    expect(screen.getByText("Zuletzt: the endpoint answered 503")).toBeInTheDocument();
    expect(await screen.findByText("Kein Webhook.")).toBeInTheDocument();
  });

  it("tests one and says what the endpoint answered", async () => {
    const seen = serve({
      "/api/contractd/webhooks": [crm],
      "/api/billd/webhooks": [],
      "/api/contractd/webhooks/crm/test": { delivered: true, status: 204, error: null, ms: 41 },
    });
    open("/webhooks");
    (await screen.findByRole("button", { name: "Testen" })).click();
    expect(await screen.findByText("Test zugestellt: 204 in 41 ms.")).toBeInTheDocument();
    expect(seen).toContain("/api/contractd/webhooks/crm/test");
  });

  it("shows a new webhook's secret once", async () => {
    serve({
      "/api/contractd/webhooks": { name: "crm", secret: "whsec_c2VjcmV0", owner: "desk" },
      "/api/billd/webhooks": [],
    });
    open("/webhooks");
    const [create] = await screen.findAllByRole("button", { name: "Webhook anlegen" });
    create?.click();
    const name = await screen.findByLabelText("Name");
    const user = userEvent.setup();
    await user.type(name, "crm");
    await user.type(screen.getByLabelText("URL"), "https://crm.example/telco");
    await user.click(screen.getByRole("button", { name: "Anlegen" }));
    expect(await screen.findByText("whsec_c2VjcmV0")).toBeInTheDocument();
    expect(screen.getByText(/nur jetzt/)).toBeInTheDocument();
  });
});

describe("Neukunde", () => {
  const quote = {
    plan: "example-fibre@2026-11/glasfaser-1000",
    name: "Glasfaser 1000",
    start: "2026-12-05",
    prices: "gross",
    first: {
      period: "2026-12",
      lines: [
        {
          label: "Bereitstellung",
          amount: "69.99",
          from: "2026-12-05",
          to: "2026-12-05",
          why: ["Einmalig."],
        },
      ],
      net: "80.76",
      vat: "15.34",
      gross: "96.10",
    },
    next: { period: "2027-01", lines: [], net: "25.18", vat: "4.79", gross: "29.97" },
    steps: [
      { from: "2027-01", gross: "29.97" },
      { from: "2027-03", gross: "59.97" },
    ],
    sentence: "Erste Rechnung 96,10 €, danach 29,97 € im Monat, ab März 2027 59,97 €.",
  };
  const edge = {
    "/api/billd/clock": { today: "2026-11-20", kind: "test" },
    "/api/contractd/clock": { today: "2026-11-20", kind: "test" },
    "/api/billd/price-books": [
      {
        reference: "example-fibre@2026-11",
        id: "example-fibre",
        version: "2026-11",
        hash: "h",
        prices: "gross",
      },
    ],
    "/api/billd/price-books/example-fibre@2026-11": {
      reference: "example-fibre@2026-11",
      prices: "gross",
      hash: "h",
      plans: [{ id: "glasfaser-1000", name: "Glasfaser 1000", regular_month: "59.97" }],
      tests: [],
    },
    "/api/billd/quote": quote,
    "/api/contractd/signups": {
      order_reference: "DESK-1",
      probe: false,
      customer: { id: "c" },
      billing_account: { id: "a", number: "KD-000007" },
      contract: {
        id: "k",
        state: "effective",
        start: "2026-11-20",
        initial_term_end: "2028-11-19",
        last_day_to_cancel: "2028-10-19",
      },
      subscriptions: [{ id: "s", plan: "example-fibre@2026-11/glasfaser-1000", state: "ordered" }],
      request_digest: "sha256:x",
    },
  };

  it("quotes the plan as it will be billed", async () => {
    serve(edge);
    open("/neukunde");
    expect(await screen.findByText(quote.sentence)).toBeInTheDocument();
    expect(screen.getByText("ab März 2027: 59,97 €")).toBeInTheDocument();
  });

  it("signs up in one call, once per form", async () => {
    const seen = serve(edge);
    const user = userEvent.setup();
    open("/neukunde");
    await user.type(await screen.findByLabelText("Name"), "Erika Mustermann");
    await user.type(screen.getByLabelText("Straße und Hausnummer"), "Hauptstr. 1");
    await user.type(screen.getByLabelText("PLZ"), "12345");
    await user.type(screen.getByLabelText("Ort"), "Musterstadt");
    await screen.findByRole("option", { name: /Glasfaser 1000/ });
    await user.click(screen.getByRole("button", { name: "Vertrag anlegen" }));
    expect(await screen.findByText(/ist Kunde KD-000007/)).toBeInTheDocument();
    expect(seen.filter((p) => p === "/api/contractd/signups")).toHaveLength(1);
  });
});
