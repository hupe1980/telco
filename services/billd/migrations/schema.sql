-- billd's schema, applied by billd_owner with search_path = billd after the shared
-- facts and events (telco_service::db::SHARED_SQL). The runtime role gets DML only, on
-- this schema only. Unreleased: edited in place.
-- Business dates come from the service's clock as bind parameters; the only
-- database-side time is clock_timestamp() for when a row was recorded.

CREATE EXTENSION IF NOT EXISTS btree_gist SCHEMA public;

-- ---------------------------------------------------------------- the projection
-- What billd bills from: replaced whole from the source's current reads (the inbox),
-- never written by billd's own API. Column names follow contractd's reads. The IBAN is
-- held only masked: the bill never prints more.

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
    payment_terms_days integer NOT NULL CHECK (payment_terms_days BETWEEN 0 AND 90),
    vat_id             text,
    buyer_reference    text,
    peppol_id          text,
    invoice_email      text,
    payment_method     text NOT NULL CHECK (payment_method IN ('transfer', 'direct-debit')),
    mandate_reference  text CHECK (mandate_reference IS NULL OR length(mandate_reference) BETWEEN 1 AND 35),
    mandate_signed_on  date,
    iban_masked        text CHECK (iban_masked IS NULL OR iban_masked ~ '^[A-Z]{2}…[A-Z0-9]{4}$'),
    source_event       uuid NOT NULL
);
CREATE INDEX IF NOT EXISTS accounts_by_customer ON accounts (customer_id);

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
    source_event             uuid NOT NULL
);

CREATE TABLE IF NOT EXISTS subscriptions (
    id           uuid PRIMARY KEY,
    contract_id  uuid NOT NULL REFERENCES contracts (id),
    product      text NOT NULL,
    state        text NOT NULL,
    active_from  date,
    ends_on      date,
    source_event uuid NOT NULL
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
    received_on     date NOT NULL,
    PRIMARY KEY (subscription_id, usage_id)
);
CREATE INDEX IF NOT EXISTS usage_unbilled ON usage (subscription_id, used_on) WHERE bill_id IS NULL;

-- Gapless document numbers: one row per series and year, incremented inside the seal
-- transaction after the bill was composed, so a rollback returns the number.
CREATE TABLE IF NOT EXISTS number_series (
    series text PRIMARY KEY CHECK (series ~ '^(RE|ST)-[0-9]{4}$'),
    last   bigint NOT NULL CHECK (last >= 0)
);

CREATE TABLE IF NOT EXISTS bills (
    id                 uuid PRIMARY KEY,
    billing_account_id uuid NOT NULL REFERENCES accounts (id),
    period             date NOT NULL CHECK (extract(day FROM period) = 1),
    number             text NOT NULL UNIQUE,
    kind               text NOT NULL CHECK (kind IN ('invoice', 'final', 'credit-note')),
    cites              uuid UNIQUE REFERENCES bills (id),
    reason             text,
    sealed_on          date NOT NULL,
    prices             text NOT NULL CHECK (prices IN ('gross', 'net')),
    net                numeric NOT NULL,
    vat                numeric NOT NULL,
    gross              numeric NOT NULL,
    content            jsonb NOT NULL,
    sha256             text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    CHECK ((kind = 'credit-note') = (cites IS NOT NULL)),
    CHECK (kind <> 'credit-note' OR reason IS NOT NULL)
);
CREATE UNIQUE INDEX IF NOT EXISTS bills_one_per_month ON bills (billing_account_id, period)
    WHERE kind <> 'credit-note';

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

-- A bill's files as first rendered: the PDF a customer received and, for business
-- bills, the e-invoice XML. Written once, never changed (GoBD).
CREATE TABLE IF NOT EXISTS bill_files (
    bill_id    uuid NOT NULL REFERENCES bills (id),
    format     text NOT NULL CHECK (format IN ('pdf', 'xml')),
    media_type text NOT NULL,
    bytes      bytea NOT NULL,
    sha256     text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    created_on date NOT NULL,
    PRIMARY KEY (bill_id, format)
);
DROP TRIGGER IF EXISTS bill_files_append_only ON bill_files;
CREATE TRIGGER bill_files_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON bill_files
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- What the seal hands to the ledger. Only `state`, `attempts` and `reason` change.
CREATE TABLE IF NOT EXISTS booking_drafts (
    id          uuid PRIMARY KEY,
    bill_id     uuid NOT NULL UNIQUE REFERENCES bills (id),
    entry       jsonb NOT NULL,
    state       text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'posted', 'parked')),
    attempts    integer NOT NULL DEFAULT 0,
    reason      text,
    created_on  date NOT NULL
);
CREATE INDEX IF NOT EXISTS booking_drafts_open ON booking_drafts (created_on) WHERE state = 'open';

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
