-- contractd's schema, applied by contractd_owner with search_path = contractd after
-- the shared facts and events (telco_service::db::SHARED_SQL). The runtime role gets DML
-- only, on this schema only. Unreleased: edited in place.
-- Business dates come from the service's clock as bind parameters; the only
-- database-side time is clock_timestamp() for when a row was recorded.

CREATE EXTENSION IF NOT EXISTS btree_gist SCHEMA public;

CREATE TABLE IF NOT EXISTS customers (
    id          uuid PRIMARY KEY,
    name        text NOT NULL CHECK (length(trim(name)) > 0),
    street      text NOT NULL,
    postcode    text NOT NULL,
    city        text NOT NULL,
    country     text NOT NULL DEFAULT 'DE' CHECK (country ~ '^[A-Z]{2}$'),
    consumer    boolean NOT NULL,
    salutation  text NOT NULL CHECK (salutation IN ('sie', 'du')),
    created_on  date NOT NULL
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
    CHECK (type ~ '^de\.telco\.(customer|billing-account|contract|subscription)\.[a-z-]+$');

-- Listeners learn of new events when the inserting transaction commits.
CREATE OR REPLACE FUNCTION events_notify() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('contractd_events', '');
    RETURN NULL;
END;
$$;
-- Every event of a contract that came through the signup call names the order: the
-- signup's transaction says so (SET LOCAL telco.orderref, so even the customer's
-- event carries it), later events find it through their subject.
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
    RETURN NEW;
END;
$$;
DROP TRIGGER IF EXISTS events_orderref ON events;
CREATE TRIGGER events_orderref BEFORE INSERT ON events
    FOR EACH ROW EXECUTE FUNCTION events_orderref();

CREATE TABLE IF NOT EXISTS signups (
    order_reference text PRIMARY KEY,
    request         bytea NOT NULL,
    answer          jsonb NOT NULL,
    created_on      date NOT NULL
);

DROP TRIGGER IF EXISTS events_notify ON events;
CREATE TRIGGER events_notify AFTER INSERT ON events
    FOR EACH STATEMENT EXECUTE FUNCTION events_notify();
