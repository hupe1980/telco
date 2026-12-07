-- contractd's schema, applied by contractd_owner with search_path = contractd after
-- the shared facts and events (telco_service::db::SHARED_SQL). The runtime role gets DML
-- only, on this schema only. Unreleased: edited in place.
-- Business dates come from the service's clock as bind parameters; the only
-- database-side time is clock_timestamp() for when a row was recorded.

CREATE EXTENSION IF NOT EXISTS btree_gist SCHEMA public;
CREATE EXTENSION IF NOT EXISTS pg_trgm SCHEMA public;

-- An erased customer keeps its id, country, kind and form of address; name and address
-- are gone (erased_on says when, the erasures table why).
CREATE TABLE IF NOT EXISTS customers (
    id          uuid PRIMARY KEY,
    name        text CHECK (length(trim(name)) > 0),
    street      text,
    postcode    text,
    city        text,
    country     text NOT NULL DEFAULT 'DE' CHECK (country ~ '^[A-Z]{2}$'),
    consumer    boolean NOT NULL,
    salutation  text NOT NULL CHECK (salutation IN ('sie', 'du')),
    created_on  date NOT NULL,
    erased_on   date,
    CHECK (erased_on IS NOT NULL
           OR (name IS NOT NULL AND street IS NOT NULL AND postcode IS NOT NULL AND city IS NOT NULL)),
    CHECK (erased_on IS NULL
           OR (name IS NULL AND street IS NULL AND postcode IS NULL AND city IS NULL))
);

-- The customer number printed on bills is `KD-` and the account's `number`.
-- Direct debit needs the mandate (reference, signature date) and the debtor's IBAN.
CREATE TABLE IF NOT EXISTS billing_accounts (
    id                 uuid PRIMARY KEY,
    number             bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    customer_id        uuid NOT NULL REFERENCES customers (id),
    parent_id          uuid REFERENCES billing_accounts (id) CHECK (parent_id <> id),
    payment_terms_days integer NOT NULL DEFAULT 14 CHECK (payment_terms_days BETWEEN 0 AND 90),
    vat_id             text,
    buyer_reference    text,
    peppol_id          text,
    invoice_email      text CHECK (invoice_email IS NULL OR invoice_email ~ '^[^@\s]+@[^@\s]+\.[^@\s]+$'),
    payment_method     text NOT NULL DEFAULT 'transfer' CHECK (payment_method IN ('transfer', 'direct-debit')),
    mandate_reference  text CHECK (mandate_reference IS NULL OR length(mandate_reference) BETWEEN 1 AND 35),
    mandate_signed_on  date,
    iban               text CHECK (iban IS NULL OR iban ~ '^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$'),
    created_on         date NOT NULL,
    CHECK (payment_method <> 'direct-debit'
           OR (mandate_reference IS NOT NULL AND mandate_signed_on IS NOT NULL AND iban IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS customer_name_substring ON customers USING gin (name public.gin_trgm_ops);
CREATE INDEX IF NOT EXISTS customer_search_order ON customers (name, id);
CREATE INDEX IF NOT EXISTS account_customer_number ON billing_accounts (customer_id, number);

CREATE TABLE IF NOT EXISTS contracts (
    id                        uuid PRIMARY KEY,
    customer_id               uuid NOT NULL REFERENCES customers (id),
    billing_account_id        uuid NOT NULL REFERENCES billing_accounts (id),
    consumer                  boolean NOT NULL,
    start_on                  date NOT NULL,
    initial_months            integer NOT NULL CHECK (initial_months BETWEEN 0 AND 120),
    notice_months             integer NOT NULL CHECK (notice_months BETWEEN 0 AND 24),
    renews                    boolean NOT NULL,
    bundle_code               text,
    summary_before_conclusion boolean NOT NULL,
    approved_on               date,
    state                     text NOT NULL CHECK (state IN ('awaiting_approval', 'effective', 'ended', 'voided')),
    termination_received_on   date,
    termination_effective_on  date,
    termination_basis         text,
    ended_on                  date,
    created_on                date NOT NULL,
    -- From the signup call: the seller's order (unique), what the seller carries.
    order_reference           text UNIQUE CHECK (order_reference ~ '^[A-Za-z0-9._:/-]{1,64}$'),
    concluded_on              date,
    withdrawal_deadline       date,
    evidence_digest           text CHECK (length(evidence_digest) <= 200),
    CHECK ((termination_received_on IS NULL) = (termination_effective_on IS NULL)),
    CHECK ((termination_received_on IS NULL) = (termination_basis IS NULL)),
    CHECK (summary_before_conclusion OR state <> 'effective' OR approved_on IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS contracts_termination_due ON contracts (termination_effective_on)
    WHERE state = 'effective' AND termination_effective_on IS NOT NULL;

CREATE TABLE IF NOT EXISTS subscriptions (
    id           uuid PRIMARY KEY,
    contract_id  uuid NOT NULL REFERENCES contracts (id),
    product      text NOT NULL CHECK (length(trim(product)) > 0),
    state        text NOT NULL CHECK (state IN ('ordered', 'active', 'restricted', 'terminating', 'ended', 'voided')),
    active_from  date,
    ends_on      date,
    term_months  integer CHECK (term_months BETWEEN 1 AND 120),
    created_on   date NOT NULL
);

CREATE TABLE IF NOT EXISTS plan_assignments (
    subscription_id uuid NOT NULL REFERENCES subscriptions (id),
    plan            text NOT NULL,
    book_version    text NOT NULL,
    valid           daterange NOT NULL CHECK (NOT isempty(valid) AND lower(valid) IS NOT NULL),
    EXCLUDE USING gist (subscription_id WITH =, valid WITH &&)
);

CREATE TABLE IF NOT EXISTS identifiers (
    subscription_id uuid NOT NULL REFERENCES subscriptions (id),
    kind            text NOT NULL CHECK (kind IN ('line', 'msisdn', 'imsi', 'api-key')),
    value           text NOT NULL CHECK (length(value) BETWEEN 1 AND 128),
    valid           daterange NOT NULL CHECK (NOT isempty(valid) AND lower(valid) IS NOT NULL),
    EXCLUDE USING gist (kind WITH =, value WITH =, valid WITH &&)
);

-- contractd emits only its own aggregates' types.
ALTER TABLE events DROP CONSTRAINT IF EXISTS events_type_owned;
ALTER TABLE events ADD CONSTRAINT events_type_owned
    CHECK (type ~ '^de\.telco\.(customer|billing-account|contract|subscription|erasure|order|product)\.[a-z-]+$');

-- Listeners learn of new events when the inserting transaction commits.
CREATE OR REPLACE FUNCTION events_notify() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('contractd_events', '');
    RETURN NULL;
END;
$$;
-- Every event of a contract that came through the signup call names the order: the
-- signup's transaction says so (SET LOCAL telco.orderref, so even the customer's
-- event carries it), later events find it through their subject; an order@1 or a
-- product-lifecycle@1 names it in its data's client_reference.
CREATE OR REPLACE FUNCTION events_orderref() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    subject_id uuid;
BEGIN
    NEW.orderref := NULLIF(current_setting('telco.orderref', true), '');
    IF NEW.orderref IS NULL AND NEW.subject ~ '^(contract|subscription)/[0-9a-f-]{36}$' THEN
        subject_id := split_part(NEW.subject, '/', 2)::uuid;
        IF NEW.subject LIKE 'contract/%' THEN
            SELECT order_reference INTO NEW.orderref FROM contracts WHERE contracts.id = subject_id;
        ELSE
            SELECT c.order_reference INTO NEW.orderref FROM subscriptions s
                JOIN contracts c ON c.id = s.contract_id WHERE s.id = subject_id;
        END IF;
    END IF;
    IF NEW.orderref IS NULL AND NEW.type IN ('de.telco.order.changed', 'de.telco.product.changed') THEN
        NEW.orderref := NEW.data ->> 'client_reference';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS events_orderref ON events;
CREATE TRIGGER events_orderref BEFORE INSERT ON events
    FOR EACH ROW EXECUTE FUNCTION events_orderref();

-- `sender` is the key that handed the order over: only it may later ask, by
-- erasure@1, to erase the customer. An erasure clears `request`.
CREATE TABLE IF NOT EXISTS signups (
    order_reference text PRIMARY KEY,
    sender          text NOT NULL,
    request         bytea,
    answer          jsonb NOT NULL,
    created_on      date NOT NULL
);

DROP TRIGGER IF EXISTS events_notify ON events;
CREATE TRIGGER events_notify AFTER INSERT ON events
    FOR EACH STATEMENT EXECUTE FUNCTION events_notify();

CREATE TABLE IF NOT EXISTS carrier_orders (
    subscription uuid PRIMARY KEY REFERENCES subscriptions(id),
    carrier text NOT NULL,
    customer_number text NOT NULL,
    reference text NOT NULL,
    requested_for date NOT NULL,
    acknowledged boolean NOT NULL DEFAULT false,
    confirmed_for date,
    completed_on date,
    cancelled_on date,
    UNIQUE (carrier, customer_number, reference),
    CHECK (confirmed_for IS NULL OR acknowledged),
    CHECK (completed_on IS NULL OR (confirmed_for IS NOT NULL AND cancelled_on IS NULL))
);

CREATE TABLE IF NOT EXISTS appointment_cases (
    id uuid PRIMARY KEY,
    subscription uuid NOT NULL REFERENCES subscriptions(id),
    account uuid NOT NULL REFERENCES billing_accounts(id),
    sender text NOT NULL,
    monthly_fee numeric NOT NULL CHECK (monthly_fee >= 0),
    tariff_reference text NOT NULL,
    registered_by text NOT NULL,
    registered_on date NOT NULL
);
CREATE TABLE IF NOT EXISTS appointment_evidence (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    case_id uuid NOT NULL REFERENCES appointment_cases(id),
    actor text NOT NULL,
    source text NOT NULL,
    message_id text NOT NULL,
    -- What the case decides by; the sender's own CloudEvents type is provenance only.
    kind text NOT NULL CHECK (kind IN ('agreed','done','failed','called-off')),
    event_type text NOT NULL,
    data jsonb NOT NULL,
    recorded_on date NOT NULL,
    -- The sender's per-reference order (CloudEvents `sequence`, zero-padded digits):
    -- reports are read in this order, never by `time`; absent, in recording order after.
    sequence text CHECK (sequence ~ '^[0-9]{1,32}$'),
    UNIQUE(actor,source,message_id)
);
CREATE INDEX IF NOT EXISTS appointment_evidence_case ON appointment_evidence(case_id,seq);
CREATE TABLE IF NOT EXISTS appointment_decisions (
    case_id uuid NOT NULL REFERENCES appointment_cases(id),
    through_seq bigint NOT NULL REFERENCES appointment_evidence(seq),
    incident_on date,
    provider_responsible boolean NOT NULL,
    reason text NOT NULL,
    actor text NOT NULL,
    decided_on date NOT NULL,
    PRIMARY KEY(case_id,through_seq)
);
CREATE TABLE IF NOT EXISTS appointment_awards (
    id uuid PRIMARY KEY REFERENCES appointment_cases(id),
    amount numeric NOT NULL CHECK (amount > 0),
    rule text NOT NULL,
    approved_on date NOT NULL,
    approved_by text NOT NULL
);
CREATE OR REPLACE VIEW appointment_details AS
 SELECT c.*, COALESCE(e.evidence,'[]'::jsonb) AS evidence,
        d.decision, w.approved_on, w.approved_by, w.amount AS approved_amount, w.rule AS approved_rule
 FROM appointment_cases c
 LEFT JOIN LATERAL (
    SELECT max(seq) AS last_seq, jsonb_agg(jsonb_build_object(
        'id',message_id,'source',source,'kind',kind,'type',event_type,'data',data,'actor',actor,'recorded_on',recorded_on,
        'sequence',sequence
    ) ORDER BY sequence IS NULL, sequence COLLATE "C", seq) AS evidence FROM appointment_evidence WHERE case_id=c.id
 ) e ON true
 LEFT JOIN LATERAL (
    SELECT jsonb_build_object('provider_responsible',provider_responsible,'reason',reason,'actor',actor,'decided_on',decided_on,'incident_on',incident_on) AS decision
    FROM appointment_decisions WHERE case_id=c.id AND through_seq=e.last_seq
 ) d ON true
 LEFT JOIN appointment_awards w ON w.id=c.id;

DROP TRIGGER IF EXISTS appointment_cases_append_only ON appointment_cases;
CREATE TRIGGER appointment_cases_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON appointment_cases
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
-- Evidence is append-only, except that an erasure removes the field system's free text
-- (`performer`, `reason`) and nothing else.
CREATE OR REPLACE FUNCTION appointment_evidence_erasure() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND current_setting('telco.erasure', true) = 'on'
       AND (NEW.seq, NEW.case_id, NEW.actor, NEW.source, NEW.message_id, NEW.kind, NEW.event_type, NEW.recorded_on)
           IS NOT DISTINCT FROM
           (OLD.seq, OLD.case_id, OLD.actor, OLD.source, OLD.message_id, OLD.kind, OLD.event_type, OLD.recorded_on)
       AND NEW.data = OLD.data - 'performer' - 'reason' THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION '%.%: rows are append-only', TG_TABLE_SCHEMA, TG_TABLE_NAME
        USING ERRCODE = 'insufficient_privilege';
END;
$$;
DROP TRIGGER IF EXISTS appointment_evidence_append_only ON appointment_evidence;
CREATE TRIGGER appointment_evidence_append_only BEFORE TRUNCATE ON appointment_evidence
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS appointment_evidence_rows ON appointment_evidence;
CREATE TRIGGER appointment_evidence_rows BEFORE UPDATE OR DELETE ON appointment_evidence
    FOR EACH ROW EXECUTE FUNCTION appointment_evidence_erasure();
DROP TRIGGER IF EXISTS appointment_decisions_append_only ON appointment_decisions;
CREATE TRIGGER appointment_decisions_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON appointment_decisions
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS appointment_awards_append_only ON appointment_awards;
CREATE TRIGGER appointment_awards_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON appointment_awards
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- The first production cutover binds source identities to this previously empty estate.
CREATE TABLE IF NOT EXISTS migration_receipts (
    singleton boolean PRIMARY KEY CHECK (singleton),
    digest text NOT NULL CHECK (digest ~ '^sha256:[a-f0-9]{64}$'),
    source text NOT NULL,
    snapshot text NOT NULL,
    content_hash bytea NOT NULL CHECK (octet_length(content_hash) = 32),
    applied_on date NOT NULL,
    mappings jsonb NOT NULL
);
CREATE TABLE IF NOT EXISTS migration_mandates (
    source_id text PRIMARY KEY,
    account uuid NOT NULL REFERENCES billing_accounts(id),
    reference text UNIQUE CHECK (length(reference) BETWEEN 1 AND 35),
    signed_on date NOT NULL,
    sequence text NOT NULL CHECK (sequence IN ('FRST','RCUR','FNAL','OOFF'))
);
-- Append-only, except that an erasure removes the mandate reference.
CREATE OR REPLACE FUNCTION migration_mandates_erasure() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND current_setting('telco.erasure', true) = 'on' AND NEW.reference IS NULL
       AND (NEW.source_id, NEW.account, NEW.signed_on, NEW.sequence)
           IS NOT DISTINCT FROM (OLD.source_id, OLD.account, OLD.signed_on, OLD.sequence) THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION '%.%: rows are append-only', TG_TABLE_SCHEMA, TG_TABLE_NAME
        USING ERRCODE = 'insufficient_privilege';
END;
$$;
DROP TRIGGER IF EXISTS migration_mandates_append_only ON migration_mandates;
CREATE TRIGGER migration_mandates_append_only BEFORE TRUNCATE ON migration_mandates
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS migration_mandates_rows ON migration_mandates;
CREATE TRIGGER migration_mandates_rows BEFORE UPDATE OR DELETE ON migration_mandates
    FOR EACH ROW EXECUTE FUNCTION migration_mandates_erasure();

CREATE TABLE IF NOT EXISTS agent_plan_changes (
    id uuid PRIMARY KEY, command jsonb NOT NULL, receipt jsonb NOT NULL
);
DROP TRIGGER IF EXISTS agent_plan_changes_append_only ON agent_plan_changes;
CREATE TRIGGER agent_plan_changes_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON agent_plan_changes
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Customer declarations are retained regardless of whether a contract could be identified.
CREATE TABLE IF NOT EXISTS cancellation_declarations (
    id uuid PRIMARY KEY,
    declaration jsonb NOT NULL,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    received_on date NOT NULL,
    receipt text NOT NULL,
    decision jsonb,
    contract_id uuid REFERENCES contracts(id),
    decided_on date,
    delivery_attempts integer NOT NULL DEFAULT 0,
    next_attempt timestamptz NOT NULL DEFAULT clock_timestamp(),
    delivered_at timestamptz,
    delivery_reference text
);
CREATE INDEX IF NOT EXISTS cancellation_dispatch ON cancellation_declarations(next_attempt)
    WHERE delivered_at IS NULL;

CREATE TABLE IF NOT EXISTS service_status_facts (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id uuid UNIQUE NOT NULL,
    subscription uuid NOT NULL REFERENCES subscriptions(id),
    kind text NOT NULL,
    effective_on date NOT NULL,
    data jsonb NOT NULL,
    actor text NOT NULL
);
CREATE INDEX IF NOT EXISTS service_status_by_line ON service_status_facts(subscription,kind,effective_on,seq);

CREATE TABLE IF NOT EXISTS selective_block_requests (
    id uuid PRIMARY KEY,
    subscription uuid NOT NULL REFERENCES subscriptions(id),
    requested_on date NOT NULL,
    category text NOT NULL CHECK(category IN ('premium','international')),
    blocked boolean NOT NULL
);
CREATE TABLE IF NOT EXISTS customer_receipt_reads (
    account uuid NOT NULL REFERENCES billing_accounts(id),
    receipt uuid NOT NULL,
    kind text NOT NULL CHECK (kind IN ('block','cancellation','notice')),
    read_on date NOT NULL,
    version text NOT NULL CHECK ((kind='block' AND version IN ('requested','confirmed')) OR (kind<>'block' AND version='issued')),
    PRIMARY KEY(account,receipt,kind,version)
);

CREATE OR REPLACE VIEW customer_block_status AS
SELECT r.*,COALESCE(f.effective_on,r.requested_on) AS updated_on,
       CASE WHEN f.id IS NULL THEN 'requested' ELSE 'confirmed' END AS status
FROM selective_block_requests r LEFT JOIN LATERAL (
  SELECT id,effective_on FROM service_status_facts
  WHERE subscription=r.subscription AND kind='selective-block' AND data->>'request'=r.id::text
  ORDER BY effective_on DESC,seq DESC LIMIT 1
) f ON true;

CREATE OR REPLACE VIEW customer_service_receipts AS
SELECT c.billing_account_id AS account,b.id,'block'::text AS kind,b.updated_on AS date,b.status,
       concat_ws(E'\n','Auftrag zur selektiven Sperre','Beleg: '||b.id,'Eingang: '||b.requested_on,
         'Bereich: '||CASE b.category WHEN 'premium' THEN 'Mehrwertdienste' ELSE 'Auslandsgespräche' END,
         'Auftrag: '||CASE WHEN b.blocked THEN 'sperren' ELSE 'freigeben' END,
         CASE WHEN b.status='confirmed' THEN 'Vom Netz bestätigt: '||b.updated_on END) AS body, NULL::text AS sender,NULL::text AS dispatch_reference,NULL::date AS effective_on,b.status AS version
FROM customer_block_status b JOIN subscriptions s ON s.id=b.subscription JOIN contracts c ON c.id=s.contract_id
UNION ALL
SELECT c.billing_account_id,d.id,'cancellation',d.received_on,
       CASE WHEN (d.decision->'command'->>'accepted')::boolean THEN 'accepted' ELSE 'declined' END,
       d.receipt,NULL::text,d.delivery_reference,(d.decision->'result'->>'effective')::date,'issued'
FROM cancellation_declarations d JOIN contracts c ON c.id=d.contract_id
UNION ALL
SELECT c.billing_account_id,f.id,'notice',f.effective_on,
       CASE WHEN f.data->>'dispatch_reference' IS NULL THEN 'issued' ELSE 'dispatched' END,
       concat_ws(E'\n',f.data->>'title',f.data->>'text'),f.data->>'sender',f.data->>'dispatch_reference',NULL::date,'issued'
FROM service_status_facts f JOIN subscriptions s ON s.id=f.subscription
JOIN contracts c ON c.id=s.contract_id WHERE f.kind='notice';

-- Short-lived transport counters. Keys are hashes of the peer or confirmation address.
CREATE TABLE IF NOT EXISTS declaration_intake_limits (
    bucket bigint NOT NULL,
    key bytea NOT NULL,
    count integer NOT NULL,
    PRIMARY KEY(bucket,key)
);

DROP TRIGGER IF EXISTS service_status_facts_append_only ON service_status_facts;
CREATE TRIGGER service_status_facts_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON service_status_facts
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS selective_block_requests_append_only ON selective_block_requests;
CREATE TRIGGER selective_block_requests_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON selective_block_requests
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

CREATE OR REPLACE FUNCTION protect_declaration() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- An erasure blanks the declaration's contact and free text, in it and in its receipt.
    IF current_setting('telco.erasure', true) = 'on'
       AND NEW.declaration = OLD.declaration || '{"name":"","email":"","contract":"","reason":""}'::jsonb
       AND (NEW.id, NEW.received_at, NEW.received_on, NEW.decision, NEW.contract_id, NEW.decided_on,
            NEW.delivery_attempts, NEW.next_attempt, NEW.delivered_at, NEW.delivery_reference)
           IS NOT DISTINCT FROM
           (OLD.id, OLD.received_at, OLD.received_on, OLD.decision, OLD.contract_id, OLD.decided_on,
            OLD.delivery_attempts, OLD.next_attempt, OLD.delivered_at, OLD.delivery_reference) THEN
        RETURN NEW;
    END IF;
    IF (NEW.id, NEW.declaration, NEW.received_at, NEW.received_on, NEW.receipt) IS DISTINCT FROM
       (OLD.id, OLD.declaration, OLD.received_at, OLD.received_on, OLD.receipt)
       OR (OLD.decision IS NOT NULL AND (NEW.decision, NEW.contract_id, NEW.decided_on)
          IS DISTINCT FROM (OLD.decision, OLD.contract_id, OLD.decided_on))
       OR (OLD.delivered_at IS NOT NULL AND (NEW.delivery_reference, NEW.delivered_at)
          IS DISTINCT FROM (OLD.delivery_reference, OLD.delivered_at)) THEN
        RAISE EXCEPTION 'retained declaration or decision cannot change';
    END IF;
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS declaration_immutable ON cancellation_declarations;
CREATE TRIGGER declaration_immutable BEFORE UPDATE ON cancellation_declarations
    FOR EACH ROW EXECUTE FUNCTION protect_declaration();

-- Each provider incident retains its first line and sender binding. The owning
-- subscription row serializes economic decisions across overlapping incidents.
CREATE TABLE IF NOT EXISTS outage_cases (
    id uuid PRIMARY KEY,
    subscription uuid NOT NULL REFERENCES subscriptions(id),
    account uuid NOT NULL REFERENCES billing_accounts(id),
    sender text NOT NULL
);
CREATE INDEX IF NOT EXISTS outage_cases_line ON outage_cases(subscription);
CREATE TABLE IF NOT EXISTS outage_observations (
    id uuid PRIMARY KEY REFERENCES service_status_facts(id),
    case_id uuid NOT NULL REFERENCES outage_cases(id),
    status text NOT NULL CHECK(status IN ('reported','fixed')),
    observed_at timestamptz NOT NULL,
    reported_on date NOT NULL
);
CREATE INDEX IF NOT EXISTS outage_observations_case ON outage_observations(case_id);
CREATE TABLE IF NOT EXISTS outage_claims (
    id uuid PRIMARY KEY,
    case_id uuid NOT NULL REFERENCES outage_cases(id),
    actor text NOT NULL,
    command jsonb NOT NULL,
    received_at timestamptz NOT NULL,
    received_on date NOT NULL
);
CREATE INDEX IF NOT EXISTS outage_claims_case ON outage_claims(case_id);
CREATE TABLE IF NOT EXISTS outage_reviews (
    case_id uuid NOT NULL REFERENCES outage_cases(id),
    revision bigint NOT NULL,
    actor text NOT NULL,
    reviewed_on date NOT NULL,
    command jsonb NOT NULL,
    outcome text NOT NULL CHECK(outcome IN ('proposed','review','external','zero')),
    breakdown jsonb,
    PRIMARY KEY(case_id,revision)
);
CREATE UNIQUE INDEX IF NOT EXISTS outage_external_settlement ON outage_reviews(case_id)
    WHERE (command->>'settlement_complete')::boolean IS TRUE;
CREATE TABLE IF NOT EXISTS outage_awards (
    id uuid PRIMARY KEY REFERENCES outage_cases(id),
    revision bigint NOT NULL,
    cents bigint NOT NULL CHECK(cents>0),
    approved_on date NOT NULL,
    approved_by text NOT NULL,
    rule text NOT NULL,
    FOREIGN KEY(id,revision) REFERENCES outage_reviews(case_id,revision)
);
CREATE OR REPLACE VIEW outage_claim_receipts AS
SELECT c.*, jsonb_build_object('id',id,'channel',command->>'channel',
           'received_on',received_on,'received_at',received_at) AS receipt
FROM outage_claims c;

CREATE OR REPLACE VIEW outage_case_facts AS
SELECT c.*, obs.reported_at, obs.repaired_at, obs.reported_on, obs.latest_repair,
       (obs.repaired_at AT TIME ZONE 'Europe/Berlin')::date AS repaired_on,
       obs.evidence_conflict, rev.revision,
       r.revision AS reviewed_revision, r.command AS review, r.outcome, r.breakdown,
       a.revision AS awarded_revision, a.cents AS approved_cents, a.approved_on, a.rule,
       r.actor AS reviewed_by, r.reviewed_on, a.approved_by, prior.external_settled,
       CASE WHEN a.id IS NOT NULL THEN 'pending'
            WHEN prior.external_settled THEN 'external'
            WHEN r.revision=rev.revision THEN r.outcome
            WHEN r.revision IS NOT NULL OR obs.evidence_conflict THEN 'review'
            WHEN EXISTS(SELECT FROM outage_claims cl WHERE cl.case_id=c.id) THEN 'received'
            ELSE 'reported' END AS state,
       COALESCE((fr.breakdown->>'reported_on')::date,
           CASE WHEN r.revision=rev.revision THEN (r.breakdown->>'reported_on')::date END,
           obs.reported_on) AS display_reported_on
FROM outage_cases c
CROSS JOIN LATERAL (
    SELECT min(observed_at) FILTER(WHERE status='reported') AS reported_at,
           min(observed_at) FILTER(WHERE status='fixed') AS repaired_at,
           max(observed_at) FILTER(WHERE status='fixed') AS latest_repair,
           min(reported_on) AS reported_on,count(*) AS observations,
           count(DISTINCT reported_on)>1 OR
           count(DISTINCT observed_at) FILTER(WHERE status='reported')<>1 OR
           count(DISTINCT observed_at) FILTER(WHERE status='fixed')>1 AS evidence_conflict
    FROM outage_observations WHERE case_id=c.id
) obs
CROSS JOIN LATERAL (SELECT count(*) AS total FROM outage_reviews WHERE case_id=c.id) review_count
LEFT JOIN LATERAL (SELECT * FROM outage_reviews WHERE case_id=c.id ORDER BY revision DESC LIMIT 1) r ON true
LEFT JOIN outage_awards a ON a.id=c.id
LEFT JOIN outage_reviews fr ON fr.case_id=c.id AND fr.revision=a.revision
CROSS JOIN LATERAL (SELECT obs.observations + review_count.total AS revision) rev
CROSS JOIN LATERAL (
    SELECT EXISTS(SELECT FROM outage_reviews payment WHERE payment.case_id=c.id
                  AND (payment.command->>'settlement_complete')::boolean IS TRUE) AS external_settled
) prior;

CREATE OR REPLACE VIEW outage_details AS
SELECT f.id,f.subscription,f.account,f.sender,f.reported_at,f.repaired_at,f.reported_on,f.latest_repair,
       f.repaired_on,f.evidence_conflict,f.revision,f.reviewed_revision,f.review,f.outcome,f.breakdown,
       f.awarded_revision,f.approved_cents,f.approved_on,f.rule,
       (SELECT jsonb_build_object('revision',fr.revision,'reviewed_by',fr.actor,'reviewed_on',fr.reviewed_on,'evidence',fr.command,'breakdown',fr.breakdown)
         FROM outage_reviews fr WHERE fr.case_id=f.id AND fr.revision=f.awarded_revision) AS frozen_review,
       (SELECT jsonb_build_object('reference',er.command->>'settlement_reference','cents',er.command->'settlement_cents','complete',er.command->'settlement_complete','reviewed_by',er.actor,'reviewed_on',er.reviewed_on)
         FROM outage_reviews er WHERE er.case_id=f.id AND er.command->>'settlement_reference' IS NOT NULL ORDER BY er.revision DESC LIMIT 1) AS external_resolution,
       cl.receipt AS claim,cl.claims,f.reviewed_by,f.reviewed_on,f.approved_by,f.external_settled,
       COALESCE((SELECT jsonb_agg(to_jsonb(o) ORDER BY o.observed_at DESC,o.id) FROM
           (SELECT id,status,observed_at,reported_on FROM outage_observations WHERE case_id=f.id ORDER BY observed_at DESC,id LIMIT 100) o),'[]'::jsonb) AS observations_log,
       f.state,f.display_reported_on
FROM outage_case_facts f
LEFT JOIN LATERAL (
    SELECT (array_agg(receipt ORDER BY received_at,id))[1] AS receipt,
           COALESCE(jsonb_agg(receipt ORDER BY received_at,id),'[]'::jsonb) AS claims
    FROM (SELECT id,received_at,receipt FROM outage_claim_receipts
          WHERE case_id=f.id ORDER BY received_at,id LIMIT 50) receipts
) cl ON true;

DROP TRIGGER IF EXISTS outage_cases_append_only ON outage_cases;
CREATE TRIGGER outage_cases_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON outage_cases
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS outage_observations_append_only ON outage_observations;
CREATE TRIGGER outage_observations_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON outage_observations
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS outage_claims_append_only ON outage_claims;
CREATE TRIGGER outage_claims_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON outage_claims
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS outage_reviews_append_only ON outage_reviews;
CREATE TRIGGER outage_reviews_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON outage_reviews
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS outage_awards_append_only ON outage_awards;
CREATE TRIGGER outage_awards_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON outage_awards
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Erasure (Art. 17 GDPR): one record per erased customer, never changed. `names` are the
-- references the erasure@1 event named, `retained` what stays and until when.
CREATE TABLE IF NOT EXISTS erasures (
    id          uuid PRIMARY KEY,
    customer    uuid NOT NULL UNIQUE REFERENCES customers(id),
    reference   text NOT NULL CHECK (reference ~ '^[!-~]([ -~]*[!-~])?$' AND length(reference) <= 128),
    basis       text NOT NULL CHECK (basis IN ('request','retention-ended','consent-withdrawn','objection','order','other')),
    actor       text NOT NULL,
    erased_on   date NOT NULL,
    erased_at   timestamptz NOT NULL DEFAULT clock_timestamp(),
    names       jsonb NOT NULL,
    retained    jsonb NOT NULL,
    event       uuid NOT NULL
);
DROP TRIGGER IF EXISTS erasures_append_only ON erasures;
CREATE TRIGGER erasures_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON erasures
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- Another role's erasure@1, as taken at the inbox: the customers its references matched
-- among the sender's own hand-overs (none: none-held), and each answer sent. A request
-- answered `pending` gets its final answer when the last running contract ends.
CREATE TABLE IF NOT EXISTS erasure_requests (
    id          uuid PRIMARY KEY,
    sender      text NOT NULL,
    source      text NOT NULL,
    event_id    text NOT NULL,
    subject     jsonb NOT NULL,
    basis       text NOT NULL CHECK (basis IN ('request','retention-ended','consent-withdrawn','objection','order','other')),
    reference   text,            -- the request's client_reference; NULL when it named none
    customers   uuid[] NOT NULL,
    received_on date NOT NULL,
    UNIQUE (sender, source, event_id)
);
CREATE INDEX IF NOT EXISTS erasure_requests_customers ON erasure_requests USING gin (customers);
CREATE TABLE IF NOT EXISTS erasure_answers (
    request     uuid NOT NULL REFERENCES erasure_requests(id),
    outcome     text NOT NULL CHECK (outcome IN ('erased','retained','pending','none-held')),
    expected_by date CHECK ((outcome = 'pending') = (expected_by IS NOT NULL)),
    answered_on date NOT NULL,
    event       uuid NOT NULL,
    PRIMARY KEY (request, outcome)
);
DROP TRIGGER IF EXISTS erasure_requests_append_only ON erasure_requests;
CREATE TRIGGER erasure_requests_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON erasure_requests
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS erasure_answers_append_only ON erasure_answers;
CREATE TRIGGER erasure_answers_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON erasure_answers
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
