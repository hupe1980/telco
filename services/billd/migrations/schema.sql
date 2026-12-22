-- billd's schema, applied by billd_owner with search_path = billd after the shared
-- facts and events (telco_service::db::SHARED_SQL). The runtime role gets DML only, on
-- this schema only. Unreleased: edited in place.
-- Business dates come from the service's clock as bind parameters; the only
-- database-side time is clock_timestamp() for when a row was recorded.

CREATE EXTENSION IF NOT EXISTS btree_gist SCHEMA public;

-- ---------------------------------------------------------------- the projection
-- What billd bills from: replaced whole from the source's current reads (the inbox),
-- never written by billd's own API. Column names follow contractd's reads. How an
-- account pays is the account system's.

CREATE TABLE IF NOT EXISTS accounts (
    id                 uuid PRIMARY KEY,
    customer_number    text NOT NULL CHECK (length(customer_number) BETWEEN 1 AND 35),
    customer_id        uuid NOT NULL,
    name               text NOT NULL,
    street             text NOT NULL,
    postcode           text NOT NULL,
    city               text NOT NULL,
    country            text NOT NULL CHECK (country ~ '^[A-Z]{2}$'),
    consumer           boolean NOT NULL,
    salutation         text NOT NULL CHECK (salutation IN ('sie', 'du')),
    vat_id             text,
    buyer_reference    text,
    peppol_id          text,
    invoice_email      text,
    invoice_email_since date,
    source_event       text NOT NULL
);
CREATE INDEX IF NOT EXISTS accounts_by_customer ON accounts (customer_id);

CREATE TABLE IF NOT EXISTS agent_contacts (
    id uuid PRIMARY KEY,
    account uuid NOT NULL REFERENCES accounts(id),
    opened_on date NOT NULL,
    handed_off boolean NOT NULL DEFAULT false,
    human_decision boolean NOT NULL DEFAULT false,
    confirmed_on date,
    answer uuid,
    reopened boolean NOT NULL DEFAULT false,
    UNIQUE(account,id),
    CHECK ((confirmed_on IS NULL) = (answer IS NULL))
);
CREATE INDEX IF NOT EXISTS agent_contacts_by_month ON agent_contacts(opened_on);

CREATE TABLE IF NOT EXISTS contracts (
    id                       uuid PRIMARY KEY,
    billing_account_id       uuid NOT NULL REFERENCES accounts (id),
    consumer                 boolean NOT NULL,
    start_on                 date NOT NULL,
    initial_months           integer NOT NULL,
    notice_months            integer NOT NULL,
    renews                   boolean NOT NULL,
    state                    text NOT NULL,
    termination_effective_on date,
    ended_on                 date,
    source_event             text NOT NULL
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id           uuid PRIMARY KEY,
    contract_id  uuid NOT NULL REFERENCES contracts (id),
    product      text NOT NULL,
    state        text NOT NULL,
    active_from  date,
    ends_on      date,
    source_event text NOT NULL
);

CREATE TABLE IF NOT EXISTS plan_slices (
    subscription_id uuid NOT NULL REFERENCES subscriptions (id),
    plan            text NOT NULL,
    book_version    text NOT NULL,
    valid           daterange NOT NULL CHECK (NOT isempty(valid) AND lower(valid) IS NOT NULL),
    EXCLUDE USING gist (subscription_id WITH =, valid WITH &&)
);

-- ---------------------------------------------------------------- billing (M3)

CREATE TABLE IF NOT EXISTS usage (
    subscription_id uuid NOT NULL REFERENCES subscriptions (id),
    usage_id        text NOT NULL CHECK (length(usage_id) BETWEEN 1 AND 128),
    kind            text NOT NULL CHECK (length(kind) BETWEEN 1 AND 64),
    used_on         date NOT NULL,
    quantity        bigint NOT NULL CHECK (quantity >= 0),
    bill_id         uuid,
    prepaid_revision bigint,
    online_report uuid UNIQUE,
    received_on     date NOT NULL,
    PRIMARY KEY (subscription_id, usage_id)
);
-- Seek directly into the requested month and continue in source-ID order.
CREATE INDEX IF NOT EXISTS usage_monthly_history ON usage
    (subscription_id, (date_trunc('month', used_on::timestamp)::date), usage_id);
CREATE INDEX IF NOT EXISTS usage_unbilled ON usage (subscription_id, used_on) WHERE bill_id IS NULL;

-- Gapless document numbers: one row per series and year, incremented inside the seal
-- transaction after the bill was composed, so a rollback returns the number.
CREATE TABLE IF NOT EXISTS number_series (
    series text PRIMARY KEY CHECK (series ~ '^UE-[0-9]{4}$'),
    last   bigint NOT NULL CHECK (last >= 0)
);

-- A closed month: what telco rated and how it explains it. The invoice for it is issued by
-- the system it is handed over to.
CREATE TABLE IF NOT EXISTS bills (
    id                 uuid PRIMARY KEY,
    billing_account_id uuid NOT NULL REFERENCES accounts (id),
    period             date NOT NULL CHECK (extract(day FROM period) = 1),
    number             text NOT NULL UNIQUE CHECK (number LIKE 'UE-%'),
    kind               text NOT NULL CHECK (kind IN ('invoice', 'final')),
    sealed_on          date NOT NULL,
    prices             text NOT NULL CHECK (prices IN ('gross', 'net')),
    net                numeric NOT NULL,
    vat                numeric NOT NULL,
    gross              numeric NOT NULL,
    content            jsonb NOT NULL,
    sha256             text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    UNIQUE (billing_account_id, period)
);
CREATE INDEX IF NOT EXISTS bills_account_number ON bills (billing_account_id, number);

CREATE TABLE IF NOT EXISTS bill_charges (
    bill_id         uuid NOT NULL REFERENCES bills (id),
    subscription_id uuid NOT NULL REFERENCES subscriptions (id),
    month           date NOT NULL,
    kind            text NOT NULL CHECK (kind IN ('advance', 'correction', 'usage')),
    key             text NOT NULL,
    amount          numeric NOT NULL,
    charge          jsonb NOT NULL
);
CREATE INDEX IF NOT EXISTS bill_charges_by_month ON bill_charges (subscription_id, month);

DROP TRIGGER IF EXISTS bills_append_only ON bills;
CREATE TRIGGER bills_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON bills
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS bill_charges_append_only ON bill_charges;
CREATE TRIGGER bill_charges_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON bill_charges
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Inputs from the same composition that produced the sealed charges and totals.
CREATE TABLE IF NOT EXISTS bill_replays (
    bill_id uuid PRIMARY KEY REFERENCES bills (id),
    facts jsonb NOT NULL
);
DROP TRIGGER IF EXISTS bill_replays_append_only ON bill_replays;
CREATE TRIGGER bill_replays_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON bill_replays
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- What goes to the system that issues the invoices and keeps the accounts, as its signed
-- batch; for a recipient only which version of the account to state, never the name itself.
-- Only the delivery's state changes.
CREATE TABLE IF NOT EXISTS handoffs (
    seq                bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    id                 uuid PRIMARY KEY,
    billing_account_id uuid NOT NULL REFERENCES accounts (id),
    -- `holder`: who the account's bills go to; `reference`: what a prepaid balance is topped
    -- up under; the others: lines to invoice.
    kind               text NOT NULL CHECK (kind IN ('holder', 'reference', 'month', 'prepaid', 'credit', 'compensation')),
    reference          text NOT NULL UNIQUE,
    bill_id            uuid UNIQUE REFERENCES bills (id),
    lines              jsonb NOT NULL,
    batch              jsonb NOT NULL,
    net                numeric NOT NULL,
    vat                numeric NOT NULL,
    gross              numeric NOT NULL,
    created_on         date NOT NULL,
    state              text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'accepted', 'refused')),
    attempts           integer NOT NULL DEFAULT 0,
    reason             text CHECK (length(reason) <= 500),
    accepted_on        date,
    CHECK ((state = 'accepted') = (accepted_on IS NOT NULL)),
    CHECK (state <> 'refused' OR reason IS NOT NULL),
    CHECK ((bill_id IS NOT NULL) = (kind = 'month'))
);
CREATE INDEX IF NOT EXISTS handoffs_holders ON handoffs (billing_account_id, seq) WHERE kind = 'holder';
CREATE INDEX IF NOT EXISTS handoffs_open ON handoffs (billing_account_id, seq) WHERE state <> 'accepted';

CREATE OR REPLACE FUNCTION handoff_delivery_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.state = 'accepted'
       OR (NEW.seq, NEW.id, NEW.billing_account_id, NEW.kind, NEW.reference, NEW.bill_id, NEW.lines,
           NEW.batch, NEW.net, NEW.vat, NEW.gross, NEW.created_on)
          IS DISTINCT FROM
          (OLD.seq, OLD.id, OLD.billing_account_id, OLD.kind, OLD.reference, OLD.bill_id, OLD.lines,
           OLD.batch, OLD.net, OLD.vat, OLD.gross, OLD.created_on) THEN
        RAISE EXCEPTION 'a handover changes only by its delivery, and not after it was accepted';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS handoff_delivery_only ON handoffs;
CREATE TRIGGER handoff_delivery_only BEFORE UPDATE ON handoffs
    FOR EACH ROW EXECUTE FUNCTION handoff_delivery_only();
DROP TRIGGER IF EXISTS handoffs_retained ON handoffs;
CREATE TRIGGER handoffs_retained BEFORE DELETE OR TRUNCATE ON handoffs
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- billd emits only bill types.
ALTER TABLE events DROP CONSTRAINT IF EXISTS events_type_owned;
ALTER TABLE events ADD CONSTRAINT events_type_owned CHECK (type ~ '^de\.telco\.bill\.[a-z-]+$');

-- Webhook delivery learns of new events when the inserting transaction commits.
CREATE OR REPLACE FUNCTION events_notify() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('billd_events', '');
    RETURN NULL;
END;
$$;
DROP TRIGGER IF EXISTS events_notify ON events;
CREATE TRIGGER events_notify AFTER INSERT ON events
    FOR EACH STATEMENT EXECUTE FUNCTION events_notify();

-- Delivery outcomes commit in the same transaction as the corresponding usage.
CREATE TABLE IF NOT EXISTS classified_voice_deliveries (
    id uuid PRIMARY KEY,
    fingerprint bytea NOT NULL,
    receipt jsonb NOT NULL
);

-- Fixed-line replays expire when the first underlying call expires. The immutable
-- replay row for such an invoice contains only a retention marker.
CREATE TABLE IF NOT EXISTS voice_replays (
    bill_id uuid PRIMARY KEY REFERENCES bills(id), facts jsonb NOT NULL
);
CREATE OR REPLACE VIEW available_bill_replays AS
SELECT bill_id, facts FROM bill_replays WHERE NOT (facts ? 'voice_retention')
UNION ALL SELECT bill_id, facts FROM voice_replays;

-- Fixed-line feeder copies without a CHF reference cannot match a report. Keep their
-- number alongside the other reconciliation metrics without attributed call details.
CREATE TABLE IF NOT EXISTS voice_online_unmatched (
    month date PRIMARY KEY, total bigint NOT NULL CHECK(total>0)
);
-- No customer, invoice, usage date, tariff kind or quantity is retained here.
CREATE TABLE IF NOT EXISTS voice_dedup (
    record text PRIMARY KEY, fingerprint bytea NOT NULL
);
CREATE INDEX IF NOT EXISTS usage_voice_by_bill ON usage(bill_id,usage_id) WHERE usage_id LIKE 'voice:%';
-- The dispatch receipt is independent of sealing or opening a document.
-- Stable through restarts and restores. Independent installations get distinct scopes.
CREATE TABLE IF NOT EXISTS billing_estate (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    id uuid NOT NULL DEFAULT gen_random_uuid()
);
INSERT INTO billing_estate(singleton) VALUES (true) ON CONFLICT DO NOTHING;
CREATE INDEX IF NOT EXISTS bills_sealed_on_id ON bills(sealed_on, id);

CREATE TABLE IF NOT EXISTS invoice_dispatches (
    bill uuid PRIMARY KEY REFERENCES bills(id),
    dispatched_on date NOT NULL,
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 256)
);

-- Exact marginal cents in each sealed line. A call can span several tariff tiers.
CREATE TABLE IF NOT EXISTS voice_line_shares (
    bill uuid NOT NULL REFERENCES bills(id),
    record text NOT NULL,
    line integer NOT NULL,
    billed_units bigint NOT NULL CHECK (billed_units >= 0),
    amount numeric NOT NULL,
    PRIMARY KEY(bill,record,line)
);
-- A switch may never reassign an already billed call to another subscription.
CREATE UNIQUE INDEX IF NOT EXISTS voice_call_identity ON usage(usage_id)
    WHERE usage_id LIKE 'voice:%';

-- A pilot cutover starts on an empty estate. A persisted hold survives a coordinator
-- restart. Counters, opening rating history and release of the hold commit together.
CREATE TABLE IF NOT EXISTS migration_cutover (
    singleton boolean PRIMARY KEY CHECK (singleton),
    digest text NOT NULL CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    approval jsonb NOT NULL CHECK ((
        approval->>'format' = 'telco.cutover-approval.v3'
        AND approval->>'snapshot_digest' = digest
        AND approval->>'register_digest' ~ '^sha256:[0-9a-f]{64}$'
    ) IS TRUE),
    package_hash text NOT NULL CHECK (package_hash ~ '^[0-9a-f]{64}$'),
    first_live date NOT NULL CHECK (extract(day FROM first_live) = 1),
    ready boolean NOT NULL DEFAULT false,
    started_by text NOT NULL DEFAULT session_user,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_by text,
    finished_at timestamptz,
    CHECK (ready = (finished_at IS NOT NULL) AND ready = (finished_by IS NOT NULL))
);
CREATE TABLE IF NOT EXISTS migration_accounts (
    account uuid PRIMARY KEY REFERENCES accounts(id),
    first_live date NOT NULL
);
CREATE TABLE IF NOT EXISTS migration_charges (
    subscription uuid NOT NULL REFERENCES subscriptions(id),
    month date NOT NULL,
    source_id text NOT NULL,
    charge jsonb NOT NULL,
    PRIMARY KEY(subscription,month,source_id)
);

-- Once accepted, a snapshot can only advance from held to ready.
CREATE OR REPLACE FUNCTION migration_release_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.ready OR NOT NEW.ready
       OR (NEW.singleton,NEW.digest,NEW.package_hash,NEW.approval,NEW.first_live,NEW.started_by,NEW.started_at)
          IS DISTINCT FROM
          (OLD.singleton,OLD.digest,OLD.package_hash,OLD.approval,OLD.first_live,OLD.started_by,OLD.started_at) THEN
        RAISE EXCEPTION 'a cutover can only release its original approval';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS migration_release_only ON migration_cutover;
CREATE TRIGGER migration_release_only BEFORE UPDATE ON migration_cutover
    FOR EACH ROW EXECUTE FUNCTION migration_release_only();
DROP TRIGGER IF EXISTS migration_cutover_retained ON migration_cutover;
CREATE TRIGGER migration_cutover_retained BEFORE DELETE OR TRUNCATE ON migration_cutover
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- A review sheet identifies the actual destination even if another estate uses the same database name.
CREATE TABLE IF NOT EXISTS migration_destination (
    singleton boolean PRIMARY KEY CHECK (singleton),
    id uuid NOT NULL DEFAULT gen_random_uuid()
);
INSERT INTO migration_destination(singleton) VALUES(true) ON CONFLICT DO NOTHING;
DROP TRIGGER IF EXISTS migration_destination_retained ON migration_destination;
CREATE TRIGGER migration_destination_retained BEFORE UPDATE OR DELETE OR TRUNCATE ON migration_destination
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- These hashes apply to imported accounts even when another service instance later
-- reopens their invoices using a different tariff directory.
CREATE TABLE IF NOT EXISTS migration_tariffs (
    reference text PRIMARY KEY,
    sha256 text NOT NULL CHECK (sha256 ~ '^sha256:[0-9a-f]{64}$')
);

-- Each final source record contributes its child quantities once. The immutable
-- fingerprint includes the complete record, including its declared parent total.
CREATE TABLE IF NOT EXISTS mobile_records (
    source text NOT NULL, record_id uuid NOT NULL, fingerprint bytea NOT NULL,
    PRIMARY KEY(source,record_id)
);
CREATE TABLE IF NOT EXISTS mobile_usage (
    id uuid PRIMARY KEY, source text NOT NULL, record_id uuid NOT NULL,
    subscription_id uuid NOT NULL, used_on date NOT NULL, received_on date NOT NULL,
    rating_group bigint NOT NULL, unit text NOT NULL CHECK(unit IN ('bytes','seconds','messages')),
    quantity bigint NOT NULL CHECK(quantity >= 0), network jsonb NOT NULL,
    online_report uuid,
    status text NOT NULL CHECK(status IN ('accepted','held','excluded','reconciliation')), reason text NOT NULL,
    usage_id text, kind text, zone text, revision text, book_version text, book_hash text,
    plan text, mapping_id uuid,
    FOREIGN KEY(source,record_id) REFERENCES mobile_records(source,record_id),
    UNIQUE(source,record_id,rating_group),
    FOREIGN KEY(subscription_id,usage_id) REFERENCES usage(subscription_id,usage_id)
);
CREATE INDEX IF NOT EXISTS mobile_usage_account_period ON mobile_usage(subscription_id,used_on,id);
CREATE INDEX IF NOT EXISTS mobile_usage_cohort ON mobile_usage(received_on,source,status);
CREATE TABLE IF NOT EXISTS mobile_batches (
    source text NOT NULL, id uuid NOT NULL, fingerprint bytea NOT NULL, receipt jsonb NOT NULL,
    PRIMARY KEY(source,id)
);
CREATE TABLE IF NOT EXISTS mobile_mappings (
    id uuid PRIMARY KEY, source text NOT NULL, rating_group bigint NOT NULL, unit text NOT NULL,
    valid_from date NOT NULL, kind text NOT NULL, operator text NOT NULL,
    UNIQUE(source,rating_group,unit,valid_from)
);
CREATE TABLE IF NOT EXISTS mobile_dispositions (
    usage uuid PRIMARY KEY REFERENCES mobile_usage(id), evidence uuid NOT NULL,
    outcome text NOT NULL CHECK(outcome IN ('invalid-source','confirmed-duplicate','externally-settled')),
    operator text NOT NULL, decided_on date NOT NULL
);
CREATE TABLE IF NOT EXISTS mobile_retries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, usage uuid NOT NULL REFERENCES mobile_usage(id),
    operator text NOT NULL, processed_on date NOT NULL, outcome text NOT NULL
);

-- The free notice preference is independent of abnormal-consumption warnings.
CREATE TABLE IF NOT EXISTS mobile_meter_preferences (
    subscription_id uuid PRIMARY KEY REFERENCES subscriptions(id),
    enabled boolean NOT NULL
);
CREATE TABLE IF NOT EXISTS mobile_warning_policy (
    unit text NOT NULL CHECK (unit IN ('bytes','seconds','messages')),
    effective_on date NOT NULL CHECK(extract(day FROM effective_on)=1),
    threshold bigint NOT NULL CHECK (threshold > 0),
    PRIMARY KEY(unit,effective_on)
);
-- Reference operator policy: one month, measured before tariff rounding.
INSERT INTO mobile_warning_policy(unit,effective_on,threshold) VALUES
 ('bytes','2026-01-01',100000000000),('seconds','2026-01-01',72000),
 ('messages','2026-01-01',2000) ON CONFLICT DO NOTHING;
CREATE TABLE IF NOT EXISTS mobile_warnings (
    id uuid PRIMARY KEY,
    subscription_id uuid NOT NULL REFERENCES subscriptions(id),
    period date NOT NULL,
    decision_key text NOT NULL,
    kind text NOT NULL CHECK(kind IN ('allowance','excessive')),
    rule text NOT NULL,
    message text NOT NULL,
    decided_on date NOT NULL,
    state text NOT NULL CHECK(state IN ('pending','failed','delivered','suppressed')),
    UNIQUE(subscription_id,period,decision_key)
);
CREATE INDEX IF NOT EXISTS mobile_warning_queue ON mobile_warnings(state,id);
CREATE TABLE IF NOT EXISTS mobile_warning_deliveries (
    warning_id uuid NOT NULL REFERENCES mobile_warnings(id),
    reference text NOT NULL CHECK(length(reference) BETWEEN 1 AND 128),
    outcome text NOT NULL CHECK(outcome IN ('failed','delivered')),
    actor text NOT NULL,
    recorded_on date NOT NULL,
    PRIMARY KEY(warning_id, reference)
);

-- A network integration can supply spending receipts only after the operator
-- witnesses alert, cutoff and explicit customer continuation on that network.
CREATE TABLE IF NOT EXISTS mobile_roaming_controls (
    id uuid PRIMARY KEY,
    source text NOT NULL,
    valid_from date NOT NULL,
    valid_through date NOT NULL CHECK (valid_through >= valid_from),
    tests jsonb NOT NULL,
    book_hash text NOT NULL,
    plan text NOT NULL,
    approved_by text NOT NULL,
    approved_on date NOT NULL CHECK (approved_on <= valid_from)
);

CREATE TABLE IF NOT EXISTS mobile_roaming_spend_receipts (
    source text NOT NULL,
    receipt uuid NOT NULL,
    control_id uuid NOT NULL REFERENCES mobile_roaming_controls(id),
    subscription_id uuid NOT NULL REFERENCES subscriptions(id),
    record_id text NOT NULL,
    used_on date NOT NULL,
    evidence jsonb NOT NULL,
    PRIMARY KEY (source,receipt)
);
CREATE TABLE IF NOT EXISTS mobile_meter_coverage (
    subscription_id uuid NOT NULL REFERENCES subscriptions(id),
    day date NOT NULL,
    reference text NOT NULL,
    operator text NOT NULL,
    recorded_on date NOT NULL CHECK(day <= recorded_on),
    record_count bigint NOT NULL CHECK(record_count >= 0),
    PRIMARY KEY(subscription_id,day,reference),
    UNIQUE(subscription_id,day,record_count)
);
CREATE INDEX IF NOT EXISTS usage_by_day ON usage(subscription_id,used_on);
DROP TRIGGER IF EXISTS mobile_meter_coverage_append_only ON mobile_meter_coverage;
CREATE TRIGGER mobile_meter_coverage_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON mobile_meter_coverage
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS mobile_warning_deliveries_append_only ON mobile_warning_deliveries;
CREATE TRIGGER mobile_warning_deliveries_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON mobile_warning_deliveries
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Enrolment and rating share the same account lock as usage intake and sealing.
CREATE TABLE IF NOT EXISTS prepaid_enrollments (
    account uuid PRIMARY KEY REFERENCES accounts(id),
    subscriptions uuid[] NOT NULL,
    cap_cents bigint NOT NULL CHECK(cap_cents >= 0),
    enrolled_on date NOT NULL
);
CREATE TABLE IF NOT EXISTS prepaid_subscriptions (
    subscription uuid PRIMARY KEY REFERENCES subscriptions(id),
    account uuid NOT NULL REFERENCES prepaid_enrollments(account),
    first_month date NOT NULL
);
CREATE TABLE IF NOT EXISTS prepaid_ratings (
    id uuid PRIMARY KEY,
    subscription uuid NOT NULL REFERENCES prepaid_subscriptions(subscription),
    month date NOT NULL,
    revision bigint NOT NULL CHECK(revision > 0),
    rated_cents bigint NOT NULL CHECK(rated_cents >= 0),
    evidence jsonb NOT NULL,
    new_usage jsonb NOT NULL,
    received_on date NOT NULL,
    last_service_date date NOT NULL,
    UNIQUE(subscription,month,revision)
);
CREATE TABLE IF NOT EXISTS prepaid_delivery (
    sequence bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account uuid NOT NULL REFERENCES prepaid_enrollments(account),
    -- A rating to charge, a payment to add, a payment to take back, or none: the balance
    -- itself.
    rating uuid UNIQUE REFERENCES prepaid_ratings(id),
    payment text UNIQUE,
    returned text UNIQUE,
    body jsonb NOT NULL,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    posted_at timestamptz,
    attempts integer NOT NULL DEFAULT 0,
    next_attempt timestamptz NOT NULL DEFAULT clock_timestamp(),
    receipt jsonb,
    error text,
    CHECK (num_nonnulls(rating, payment, returned) <= 1)
);
-- How far the account system's feed of booked payments was read.
CREATE TABLE IF NOT EXISTS payment_feed (
    one boolean PRIMARY KEY DEFAULT true CHECK (one),
    next bigint NOT NULL CHECK (next >= 0)
);
INSERT INTO payment_feed (next) VALUES (0) ON CONFLICT DO NOTHING;
CREATE INDEX IF NOT EXISTS prepaid_delivery_pending ON prepaid_delivery(account,sequence) WHERE posted_at IS NULL;
DROP TRIGGER IF EXISTS prepaid_ratings_append_only ON prepaid_ratings;
CREATE TRIGGER prepaid_ratings_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON prepaid_ratings
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Each answer cites one immutable snapshot belonging to the same billing account.
CREATE TABLE IF NOT EXISTS agent_evidence (
    id uuid PRIMARY KEY, account uuid NOT NULL REFERENCES accounts(id),
    body jsonb NOT NULL, UNIQUE (account,id)
);
CREATE TABLE IF NOT EXISTS agent_answers (
    id uuid PRIMARY KEY, account uuid NOT NULL, evidence uuid NOT NULL,
    contact_id uuid NOT NULL, body jsonb NOT NULL,
    FOREIGN KEY (account,contact_id) REFERENCES agent_contacts(account,id),
    FOREIGN KEY (account,evidence) REFERENCES agent_evidence(account,id)
);
CREATE INDEX IF NOT EXISTS agent_answers_contact ON agent_answers(account,contact_id);
DROP TRIGGER IF EXISTS agent_evidence_append_only ON agent_evidence;
CREATE TRIGGER agent_evidence_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON agent_evidence
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS agent_answers_append_only ON agent_answers;
CREATE TRIGGER agent_answers_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON agent_answers
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

CREATE TABLE IF NOT EXISTS agent_proposals (
    id uuid PRIMARY KEY, account uuid NOT NULL REFERENCES accounts(id), contact_id uuid NOT NULL,
    action jsonb NOT NULL, reason text NOT NULL, proposer text NOT NULL, evidence jsonb NOT NULL,
    created_on date NOT NULL, expires_on date NOT NULL,
    status text NOT NULL CHECK(status IN ('pending','expired','rejected','stale','approved','completed','failed')),
    decision jsonb, decider text, decided_on date, receipt jsonb,
    handed_off_on date, retry_at timestamptz NOT NULL DEFAULT '-infinity',
    FOREIGN KEY(account,contact_id) REFERENCES agent_contacts(account,id)
);
CREATE INDEX IF NOT EXISTS agent_proposals_delivery ON agent_proposals(retry_at,id) WHERE status='approved';

-- The same account lock serializes the first online grant with all usage intake.
CREATE TABLE IF NOT EXISTS online_months (
    subscription uuid NOT NULL REFERENCES prepaid_subscriptions(subscription),
    month date NOT NULL,
    PRIMARY KEY(subscription,month)
);
CREATE TABLE IF NOT EXISTS online_reports (
    id uuid PRIMARY KEY,
    subscription uuid NOT NULL,
    month date NOT NULL,
    used_on date NOT NULL,
    kind text NOT NULL CHECK(length(kind) BETWEEN 1 AND 64),
    quantity bigint NOT NULL CHECK(quantity > 0),
    channel text NOT NULL CHECK(channel IN ('data','api','other')),
    FOREIGN KEY(subscription,month) REFERENCES online_months(subscription,month)
);
CREATE INDEX IF NOT EXISTS online_reports_by_month ON online_reports(month);
CREATE TABLE IF NOT EXISTS online_copies (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    subscription uuid NOT NULL,
    month date NOT NULL,
    used_on date NOT NULL,
    source text NOT NULL,
    record_key text NOT NULL CHECK(length(record_key) BETWEEN 1 AND 128),
    report uuid,
    kind text NOT NULL CHECK(length(kind) BETWEEN 1 AND 64),
    quantity bigint NOT NULL CHECK(quantity >= 0),
    channel text NOT NULL CHECK(channel IN ('data','api','other')),
    FOREIGN KEY(subscription,month) REFERENCES online_months(subscription,month),
    UNIQUE(subscription,source,record_key)
);
CREATE INDEX IF NOT EXISTS online_copies_month ON online_copies(month,id);
CREATE INDEX IF NOT EXISTS online_copies_report ON online_copies(subscription,report);
CREATE OR REPLACE VIEW online_reconciliation AS
SELECT c.*, CASE
    WHEN c.report IS NULL THEN 'unmatched'
    WHEN r.id IS NULL THEN 'pending_reports'
    WHEN (c.used_on,c.kind,c.quantity) <> (r.used_on,r.kind,r.quantity)
        OR EXISTS(SELECT FROM online_copies other WHERE other.report=c.report
                  AND other.subscription=c.subscription AND other.id<>c.id) THEN 'conflicting'
    ELSE 'matched' END AS status
FROM online_copies c LEFT JOIN online_reports r ON r.id=c.report AND r.subscription=c.subscription;

-- Customer receipts identify one immutable position on one sealed document.
CREATE TABLE IF NOT EXISTS bill_objections (
    id uuid PRIMARY KEY, bill uuid NOT NULL REFERENCES bills(id), line integer NOT NULL CHECK(line>=0),
    reason text NOT NULL CHECK(length(reason) BETWEEN 1 AND 2000), received_on date NOT NULL
);
CREATE TABLE IF NOT EXISTS bill_objection_answers (
    objection uuid PRIMARY KEY REFERENCES bill_objections(id), answer text NOT NULL CHECK(length(answer) BETWEEN 1 AND 2000),
    answered_on date NOT NULL, credit uuid REFERENCES agent_proposals(id)
);
CREATE TABLE IF NOT EXISTS bill_objection_resolutions (
    objection uuid PRIMARY KEY REFERENCES bill_objections(id),
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 256),
    resolved_on date NOT NULL
);
-- A covered call may share a printed usage line with charged calls. A flat with
-- no printed usage line conservatively follows objections on its subscription.
CREATE OR REPLACE VIEW voice_open_objections AS
SELECT u.bill_id AS bill,u.usage_id AS record,min(o.received_on) AS open_on
FROM bill_objections o JOIN bills b ON b.id=o.bill JOIN usage u ON u.bill_id=b.id
WHERE u.usage_id LIKE 'voice:%' AND NOT EXISTS(SELECT FROM bill_objection_resolutions r WHERE r.objection=o.id)
AND (EXISTS(SELECT FROM voice_line_shares l WHERE l.bill=b.id AND l.record=u.usage_id AND l.line=o.line)
 OR (NOT EXISTS(SELECT FROM voice_line_shares l WHERE l.bill=b.id AND l.record=u.usage_id)
 AND EXISTS(SELECT FROM bill_charges c WHERE c.bill_id=b.id AND c.subscription_id=u.subscription_id
 AND (b.content->'totals'->'lines'->o.line->'charges') ? (c.charge->'charge'->>'id'))))
GROUP BY u.bill_id,u.usage_id;
CREATE TABLE IF NOT EXISTS bill_mail_reads (
    account uuid NOT NULL REFERENCES accounts(id), document uuid NOT NULL, version text NOT NULL CHECK(version IN ('issued','received','answered')), read_on date NOT NULL,
    PRIMARY KEY(account,document,version)
);
CREATE TABLE IF NOT EXISTS bill_verification_links (
    digest bytea PRIMARY KEY, bill uuid NOT NULL REFERENCES bills(id), expires_on date NOT NULL,
    remaining integer NOT NULL CHECK(remaining>=0)
);
CREATE INDEX IF NOT EXISTS bill_verification_by_bill ON bill_verification_links(bill);
CREATE INDEX IF NOT EXISTS bill_objections_by_bill ON bill_objections(bill);
