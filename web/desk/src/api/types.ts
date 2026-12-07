import type { operations as BillOps } from "./billd.gen";
import type { components as ContractdComponents, operations as ContractOps } from "./contractd.gen";

/**
 * What the Desk reads from the services' answers. The OpenAPI documents type paths and
 * bodies; their responses are typed here until M18 generates them from the handlers.
 */

export type CustomerPage = ContractOps["searchCustomers"]["responses"][200]["content"]["application/json"];
export type HoldPage = BillOps["listOpenHolds"]["responses"][200]["content"]["application/json"];

/** A customer; an erased one has no name or address and says since when. */
export type Customer = {
  id: string;
  name: string | null;
  street: string | null;
  postcode: string | null;
  city: string | null;
  country: string;
  consumer: boolean;
  salutation: "sie" | "du";
  erased_on: string | null;
};

export type ErasureBasis =
  ContractOps["eraseCustomer"]["requestBody"]["content"]["application/json"]["basis"];

export type Account = {
  id: string;
  number: string;
  customer_id: string;
  payment_terms_days: number;
  vat_id: string | null;
  buyer_reference: string | null;
  invoice_email: string | null;
  payment_method: "transfer" | "direct-debit";
  mandate_reference: string | null;
  iban: string | null;
};

export type ContractView = {
  id: string;
  consumer: boolean;
  start_on: string;
  initial_months: number;
  notice_months: number;
  renews: boolean;
  state: string;
  termination_effective_on: string | null;
  ended_on: string | null;
  initial_term_end: string | null;
  last_day_to_cancel: string | null;
  renewed: boolean;
  subscriptions: { id: string; product: string; state: string }[];
};

export type Bill = {
  id: string;
  billing_account_id: string;
  period: string;
  number: string;
  kind: "invoice" | "final" | "credit-note";
  cites: string | null;
  reason: string | null;
  sealed_on: string;
  prices: "gross" | "net";
  net: string;
  vat: string;
  gross: string;
  sha256: string;
  content: {
    charges?: { kind: "advance" | "correction" | "usage"; month: string; subscription: string }[];
    document?: { recipient?: { consumer?: boolean; buyer_reference?: string | null } };
  };
};

export type OpenHold = HoldPage["items"][number];
export type Hold = Pick<OpenHold, "period" | "code" | "rules" | "fix" | "since">;

export type CloudEvent = {
  id: string;
  source: string;
  type: string;
  /** telco's own types: the aggregate; a role contract follows the shared profile and may leave it out. */
  subject?: string;
  time: string;
  dataschema: string;
  /** telco's own types: equal to subject; absent on an erasure@1. */
  partitionkey?: string;
  businessdate: string;
  orderref?: string;
  data: Record<string, unknown>;
};

export type Feed = { events: CloudEvent[]; next: number };

export type Status = ContractdComponents["schemas"]["Status"];

export type Clock = { today: string; kind: string };

export type Listed = { reference: string; id: string; version: string; hash: string; prices: string };

export type BookView = {
  reference: string;
  prices: string;
  hash: string;
  plans: { id: string; name: string; regular_month: string | null }[];
  tests: { name: string; passed: boolean; diffs: string[] }[];
};

export type Outcome =
  | { outcome: "gross"; amount: string }
  | { outcome: "missing" }
  | { outcome: "refused"; code: string };

export type BookDiff = {
  old: string;
  new: string;
  plans_added: string[];
  plans_removed: string[];
  cases: { name: string; plan: string; period: string; old: Outcome; new: Outcome; delta: string | null }[];
};

export type Webhook = {
  name: string;
  url: string;
  /** CloudEvents Subscriptions API filters; all must match, empty means every event. */
  filters: Filter[];
  owner: string | null;
  configured: boolean;
  pending: number;
  attempts: number;
  last_error: string | null;
  paused: boolean;
};

export type Attempt = {
  seq: number;
  type: string;
  at: string;
  status: number | null;
  error: string | null;
  ms: number;
};

export type Ping = { delivered: boolean; status: number | null; error: string | null; ms: number };

export type QuotedBill = {
  period: string;
  lines: { label: string; amount: string; from: string; to: string; why: string[] }[];
  net: string;
  vat: string;
  gross: string;
};

export type Quote = {
  plan: string;
  name: string;
  start: string;
  prices: string;
  first: QuotedBill;
  next: QuotedBill;
  steps: { from: string; gross: string }[];
  sentence: string;
};

export type Signup = ContractdComponents["schemas"]["Signup"];

export type SignupAnswer = {
  order_reference: string;
  probe: boolean;
  customer: { id: string };
  billing_account: { id: string; number: string };
  contract: {
    id: string;
    state: string;
    start: string;
    initial_term_end: string | null;
    last_day_to_cancel: string | null;
  };
  subscriptions: { id: string; plan: string; state: string }[];
  request_digest: string;
};

/** One Subscriptions API filter, as the services store it (canonical form). */
export type Filter = { [dialect: string]: unknown };
