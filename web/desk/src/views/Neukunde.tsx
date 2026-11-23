import { useMutation, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useDeferredValue, useId, useState } from "react";
import { billd, contractd, ok } from "../api/client";
import type { BookView, Clock, Listed, Quote, SignupAnswer } from "../api/types";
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
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  options: { value: string; label: string }[];
}) {
  const id = useId();
  return (
    <div className="grid gap-1">
      <label htmlFor={id} className="text-sm text-muted">
        {label}
      </label>
      <select
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className="rounded-lg border border-line bg-raise px-3 py-2 outline-none focus:border-accent"
      >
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
    <label className="flex items-center gap-2 text-sm">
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
function QuoteCard({ plan, start }: { plan: string; start: string }) {
  const q = useQuery({
    queryKey: ["quote", plan, start],
    enabled: Boolean(plan && start),
    queryFn: () => ok<Quote>("billd", billd.GET("/quote", { params: { query: { plan, start } } })),
    placeholderData: (previous) => previous,
  });
  return (
    <Card title="Was es kostet" tone="accent" aside={q.isFetching ? "rechnet …" : "wie es abgerechnet wird"}>
      {q.isError && <Problem error={q.error} />}
      {!q.data && !q.isError && <Loading what="Das Angebot" />}
      {q.data && (
        <div className="grid gap-3">
          <p className="text-lg font-semibold" aria-live="polite">
            {q.data.sentence}
          </p>
          <div className="overflow-x-auto">
            <table className="w-full text-sm">
              <caption className="pb-1 text-left text-xs text-muted">
                Erste Rechnung · {month(q.data.first.period)}
              </caption>
              <tbody>
                {q.data.first.lines.map((l) => (
                  <tr key={`${l.label}-${l.from}`} className="border-t border-line align-top">
                    <td className="py-1.5">
                      {l.label}
                      <span className="block text-xs text-muted">{l.why.join(" ")}</span>
                    </td>
                    <td className="py-1.5 pl-3 text-right tabular-nums">{eur(l.amount)}</td>
                  </tr>
                ))}
                <tr className="border-t border-line font-semibold">
                  <td className="py-1.5">Summe</td>
                  <td className="py-1.5 pl-3 text-right tabular-nums">{eur(q.data.first.gross)}</td>
                </tr>
              </tbody>
            </table>
          </div>
          {q.data.steps.length > 1 && (
            <ul className="flex flex-wrap gap-2 text-xs">
              {q.data.steps.map((s) => (
                <li key={s.from}>
                  <Badge>
                    ab {month(s.from)}: {eur(s.gross)}
                  </Badge>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </Card>
  );
}

export function Neukunde() {
  const plans = usePlans();
  const clock = useQuery({
    queryKey: ["clock", "contractd"],
    queryFn: () => ok<Clock>("contractd", contractd.GET("/clock")),
    retry: false,
  });
  const today = clock.data?.today ?? new Date().toISOString().slice(0, 10);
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
  const [approved, setApproved] = useState(true);
  // One order per form: a press repeated after a lost answer replays, never signs twice.
  const [order] = useState(() => `DESK-${crypto.randomUUID()}`);
  // A consumer is offered the gross-priced books first, a business the net ones.
  const offered = [...(plans.data ?? [])].sort(
    (a, b) => Number(b.gross === consumer) - Number(a.gross === consumer),
  );
  const plan = (chosen && offered.some((p) => p.ref === chosen) ? chosen : "") || offered[0]?.ref || "";
  const from = start || today;
  // The quote follows the typing without asking on every key.
  const quoteStart = useDeferredValue(/^\d{4}-\d{2}-\d{2}$/.test(from) ? from : today);
  const sign = useMutation({
    mutationFn: () =>
      ok<SignupAnswer>(
        "contractd",
        contractd.POST("/signups", {
          body: {
            order_reference: order,
            probe: false,
            concluded_on: today,
            customer: { name, street, postcode, city, consumer, salutation: salutation as "sie" | "du" },
            account: { payment_method: "transfer", ...(email ? { invoice_email: email } : {}) },
            contract: {
              start: from,
              initial_months: Number(months),
              notice_months: 1,
              renews: true,
              summary_before_conclusion: false,
              ...(approved ? { approved_on: today } : {}),
            },
            subscriptions: [{ product: plans.data?.find((p) => p.ref === plan)?.name ?? plan, plan }],
          },
        }),
      ),
  });
  if (sign.data) {
    const a = sign.data;
    return (
      <Page title="Vertrag angelegt" lead={`${name} ist Kunde ${a.billing_account.number}.`}>
        <Card tone="accent">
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
              className="font-medium text-accent"
            >
              Zum Konto →
            </Link>
          </div>
        </Card>
      </Page>
    );
  }
  const ready = name && street && postcode && city && plan && /^\d{4}-\d{2}-\d{2}$/.test(from);
  return (
    <Page
      title="Neukunde"
      lead="Ein Vertrag in einem Schritt: Kunde, Konto, Vertrag und Anschluss. Der Preis rechts ist der, der abgerechnet wird."
    >
      {plans.isError && <Problem error={plans.error} />}
      <div className="grid gap-4 lg:grid-cols-[1fr_minmax(0,26rem)]">
        <form
          className="grid content-start gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready) sign.mutate();
          }}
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
                <Field label="Rechnungs-E-Mail (optional)" type="email" value={email} onChange={setEmail} />
              </div>
              <Check label="Verbraucher (§ 13 BGB)" checked={consumer} onChange={setConsumer} />
            </div>
          </Card>
          <Card title="Vertrag">
            <div className="grid gap-3">
              {plans.isPending && <Loading what="Die Tarife" />}
              {plans.data && (
                <Choice
                  label="Tarif"
                  value={plan}
                  onChange={setPlan}
                  options={offered.map((p) => ({
                    value: p.ref,
                    label: `${p.name}${p.regular ? ` · ${eur(p.regular)} im Monat` : ""} · ${p.ref.split("/")[0]}`,
                  }))}
                />
              )}
              <div className="grid gap-3 sm:grid-cols-2">
                <Field label="Beginn" type="date" value={from} onChange={setStart} />
                <Choice
                  label="Mindestlaufzeit"
                  value={months}
                  onChange={setMonths}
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
          {sign.isError && <Problem error={sign.error} />}
          <div className="flex justify-end">
            <Button type="submit" variant="primary" isDisabled={!ready || sign.isPending}>
              Vertrag anlegen
            </Button>
          </div>
        </form>
        <div className="lg:sticky lg:top-4 lg:self-start">
          {plan && <QuoteCard plan={plan} start={quoteStart} />}
        </div>
      </div>
    </Page>
  );
}
