import { useMutation, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useState } from "react";
import { ApiError, billd, contractd, ok } from "../api/client";
import type { BookView, Listed, Quote, Signup, SignupAnswer, Status } from "../api/types";
import { date, eur, month } from "../lib/format";
import { Badge, Button, Card, Field, Loading, Page, Problem } from "../ui/bits";

/** The plans of every loaded book, as `book@version/plan` with their names. */
function usePlans() {
  return useQuery({
    queryKey: ["plans"],
    queryFn: async () => {
      const books = await ok<Listed[]>("billd", billd.GET("/price-books"));
      // A book that cannot be read leaves the others selectable.
      const settled = await Promise.allSettled(
        books.map((b) =>
          ok<BookView>("billd", billd.GET("/price-books/{ref}", { params: { path: { ref: b.reference } } })),
        ),
      );
      const views = settled.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
      if (views.length === 0 && settled[0]?.status === "rejected") throw settled[0].reason;
      return views.flatMap((v) =>
        v.plans.map((p) => ({
          ref: `${v.reference}/${p.id}`,
          name: p.name,
          regular: p.regular_month,
          gross: v.prices === "gross",
        })),
      );
    },
  });
}

function Choice({
  label,
  value,
  onChange,
  options,
  placeholder,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  options: { value: string; label: string }[];
  placeholder?: string;
}) {
  const id = useId();
  return (
    <div className="grid min-w-0 gap-1">
      <label htmlFor={id} className="text-body text-text-2">
        {label}
      </label>
      <select
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className="w-full min-w-0 rounded-control border border-control-edge bg-surface-raised px-3 py-2 focus:border-accent"
      >
        {placeholder && (
          <option value="" disabled>
            {placeholder}
          </option>
        )}
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
    </div>
  );
}

function Check({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <label className="flex items-center gap-2 text-body">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
        className="size-4 accent-accent"
      />
      {label}
    </label>
  );
}

/** The quote as the customer will read it: the sentence, then the first bill's lines. */
function QuoteCard({ quote }: { quote: Quote }) {
  return (
    <Card title="Was es kostet">
      <div className="grid gap-3">
        <p className="text-title2 font-semibold" aria-live="polite">
          {quote.sentence}
        </p>
        <div className="overflow-x-auto">
          <table className="w-full text-body">
            <caption className="pb-1 text-left text-callout text-text-2">
              Erste Rechnung · {month(quote.first.period)}
            </caption>
            <tbody>
              {quote.first.lines.map((l) => (
                <tr key={`${l.label}-${l.from}`} className="border-t border-separator align-top">
                  <td className="py-1.5">
                    {l.label}
                    <span className="block text-callout text-text-2">{l.why.join(" ")}</span>
                  </td>
                  <td className="py-1.5 pl-3 text-right tabular-nums">{eur(l.amount)}</td>
                </tr>
              ))}
              <tr className="border-t border-separator font-semibold">
                <td className="py-1.5">Summe</td>
                <td className="py-1.5 pl-3 text-right tabular-nums">{eur(quote.first.gross)}</td>
              </tr>
            </tbody>
          </table>
        </div>
        {quote.steps.length > 1 && (
          <ul className="flex flex-wrap gap-2 text-callout">
            {quote.steps.map((s) => (
              <li key={s.from}>
                <Badge>
                  ab {month(s.from)}: {eur(s.gross)}
                </Badge>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Card>
  );
}

export function Neukunde() {
  const plans = usePlans();
  const clock = useQuery({
    queryKey: ["status", "contractd"],
    queryFn: () => ok<Status>("contractd", contractd.GET("/status")),
    retry: false,
  });
  const today = clock.isSuccess ? clock.data.today : "";
  const [name, setName] = useState("");
  const [street, setStreet] = useState("");
  const [postcode, setPostcode] = useState("");
  const [city, setCity] = useState("");
  const [consumer, setConsumer] = useState(true);
  const [salutation, setSalutation] = useState("sie");
  const [email, setEmail] = useState("");
  const [chosen, setPlan] = useState("");
  const [start, setStart] = useState("");
  const [months, setMonths] = useState("24");
  const [approved, setApproved] = useState(false);
  // One order per form: a press repeated after a lost answer replays, never signs twice.
  const [order] = useState(() => `DESK-${crypto.randomUUID()}`);
  // A consumer is offered the gross-priced books first, a business the net ones.
  const offered = [...(plans.data ?? [])].sort(
    (a, b) => Number(b.gross === consumer) - Number(a.gross === consumer),
  );
  const selected = chosen || (offered.length === 1 ? offered[0]?.ref : "");
  const plan = offered.find((p) => p.ref === selected)?.ref ?? "";
  const from = start || today;
  const quote = useQuery({
    queryKey: ["quote", plan, from],
    enabled: Boolean(plan && from),
    queryFn: () => ok<Quote>("billd", billd.GET("/quote", { params: { query: { plan, start: from } } })),
  });
  const sign = useMutation({
    mutationFn: (body: Signup) => ok<SignupAnswer>("contractd", contractd.POST("/signups", { body })),
  });
  const retryOrder =
    sign.error instanceof ApiError && (sign.error.status === 0 || sign.error.status >= 500)
      ? sign.variables
      : undefined;
  if (sign.data) {
    const a = sign.data;
    return (
      <Page title="Vertrag angelegt" lead={`${name} ist Kunde ${a.billing_account.number}.`}>
        <Card>
          <p>
            Vertrag ab {date(a.contract.start)}
            {a.contract.initial_term_end ? `, Mindestlaufzeit bis ${date(a.contract.initial_term_end)}` : ""}
            {a.contract.state === "awaiting_approval"
              ? " — wartet auf die Bestätigung der Vertragszusammenfassung."
              : "."}
          </p>
          <div className="mt-3 flex gap-2">
            <Link
              to="/konten/$account"
              params={{ account: a.billing_account.id }}
              className="font-semibold text-accent"
            >
              Zum Konto →
            </Link>
          </div>
        </Card>
      </Page>
    );
  }
  const ready =
    name.trim() &&
    street.trim() &&
    postcode.trim() &&
    city.trim() &&
    // A business in Germany receives e-invoices only; the Desk takes them by e-mail.
    (consumer || email.trim()) &&
    today &&
    quote.isSuccess &&
    !sign.isPending;
  return (
    <Page title="Neukunde" lead="Kundendaten erfassen, Tarif wählen und das Angebot prüfen.">
      {clock.isError && <Problem error={clock.error} />}
      {plans.isError && <Problem error={plans.error} />}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(0,26rem)]">
        <form
          id="signup-form"
          className="grid grid-cols-1 content-start gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (retryOrder) sign.mutate(retryOrder);
            else if (ready)
              sign.mutate({
                order_reference: order,
                probe: false,
                concluded_on: today,
                customer: { name, street, postcode, city, consumer, salutation: salutation as "sie" | "du" },
                account: email ? { invoice_email: email } : {},
                contract: {
                  start: from,
                  initial_months: Number(months),
                  notice_months: 1,
                  renews: true,
                  summary_before_conclusion: false,
                  ...(approved ? { approved_on: today } : {}),
                },
                subscriptions: [{ product: plans.data?.find((p) => p.ref === plan)?.name ?? plan, plan }],
              });
          }}
        >
          <fieldset
            disabled={sign.isPending || Boolean(retryOrder)}
            className="grid min-w-0 grid-cols-1 gap-4"
          >
            <Card title="Kunde">
              <div className="grid gap-3">
                <Field label="Name" value={name} onChange={setName} autoFocus />
                <Field label="Straße und Hausnummer" value={street} onChange={setStreet} />
                <div className="grid grid-cols-[8rem_1fr] gap-3">
                  <Field label="PLZ" value={postcode} onChange={setPostcode} />
                  <Field label="Ort" value={city} onChange={setCity} />
                </div>
                <div className="grid gap-3 sm:grid-cols-2">
                  <Choice
                    label="Anrede in Briefen"
                    value={salutation}
                    onChange={setSalutation}
                    options={[
                      { value: "sie", label: "Sie" },
                      { value: "du", label: "du" },
                    ]}
                  />
                  <Field
                    label={consumer ? "Rechnungs-E-Mail (optional)" : "Rechnungs-E-Mail für die E-Rechnung"}
                    type="email"
                    value={email}
                    onChange={setEmail}
                  />
                </div>
                <Check
                  label="Verbraucher (§ 13 BGB)"
                  checked={consumer}
                  onChange={(v) => {
                    setConsumer(v);
                    setApproved(false);
                  }}
                />
              </div>
            </Card>
            <Card title="Vertrag">
              <div className="grid gap-3">
                {plans.isPending && <Loading what="Die Tarife" />}
                {offered.length > 0 && (
                  <Choice
                    label="Tarif"
                    value={plan}
                    placeholder="Tarif wählen"
                    onChange={(v) => {
                      setPlan(v);
                      setApproved(false);
                    }}
                    options={offered.map((p) => ({
                      value: p.ref,
                      label: `${p.name}${p.regular ? ` · ${eur(p.regular)} im Monat` : ""} · ${p.ref.split("/")[0]}`,
                    }))}
                  />
                )}
                <div className="grid gap-3 sm:grid-cols-2">
                  <Field
                    label="Beginn"
                    type="date"
                    value={from}
                    onChange={(v) => {
                      setStart(v);
                      setApproved(false);
                    }}
                  />
                  <Choice
                    label="Mindestlaufzeit"
                    value={months}
                    onChange={(v) => {
                      setMonths(v);
                      setApproved(false);
                    }}
                    options={[
                      { value: "24", label: "24 Monate" },
                      { value: "12", label: "12 Monate" },
                      { value: "1", label: "1 Monat" },
                    ]}
                  />
                </div>
                <Check
                  label="Vertragszusammenfassung heute bestätigt (§ 54 Abs. 3 TKG)"
                  checked={approved}
                  onChange={setApproved}
                />
              </div>
            </Card>
          </fieldset>
          {sign.isError && <Problem error={sign.error} />}
          {retryOrder && (
            <p>
              Der Auftragsstatus ist unklar. Senden Sie denselben Auftrag erneut, um die Bestätigung
              abzurufen.
            </p>
          )}
        </form>
        <div className="lg:sticky lg:top-4 lg:self-start">
          {quote.isError && (
            <div className="grid justify-items-start gap-2">
              <Problem error={quote.error} />
              <Button onPress={() => void quote.refetch()} isDisabled={quote.isFetching}>
                Angebot erneut laden
              </Button>
            </div>
          )}
          {quote.isFetching && !quote.data && <Loading what="Das Angebot" />}
          {quote.isSuccess && <QuoteCard quote={quote.data} />}
          {plans.isSuccess && offered.length === 0 && (
            <p>Kein Tarif verfügbar. Prüfen Sie die geladenen Preisbücher.</p>
          )}
          {offered.length > 0 && !plan && (
            <Card title="Angebot">
              <p className="text-body text-text-2">
                Wählen Sie einen Tarif, um die erste Rechnung und spätere Preisstufen zu sehen.
              </p>
            </Card>
          )}
        </div>
        <div className="flex justify-end lg:col-start-1">
          <Button form="signup-form" type="submit" variant="primary" isDisabled={!ready && !retryOrder}>
            {sign.isPending
              ? "Vertrag wird angelegt …"
              : retryOrder
                ? "Denselben Auftrag erneut senden"
                : "Vertrag anlegen"}
          </Button>
        </div>
      </div>
    </Page>
  );
}
