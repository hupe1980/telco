CREATE TABLE IF NOT EXISTS documents (
    id uuid PRIMARY KEY, account uuid NOT NULL, number text NOT NULL UNIQUE,
    cites uuid UNIQUE REFERENCES documents(id), gross numeric NOT NULL, rf text UNIQUE, booking jsonb NOT NULL
);
CREATE INDEX IF NOT EXISTS documents_account ON documents(account);
CREATE TABLE IF NOT EXISTS receipts (
    seq bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    id text PRIMARY KEY, bank_ref text NOT NULL, amount numeric NOT NULL CHECK (amount > 0),
    imported_by text NOT NULL, booked_on date NOT NULL, rf text, reason text NOT NULL, invoice uuid REFERENCES documents(id)
);
CREATE INDEX IF NOT EXISTS review_receipts ON receipts(seq DESC) WHERE invoice IS NULL;
CREATE INDEX IF NOT EXISTS receipts_invoice ON receipts(invoice);
CREATE TABLE IF NOT EXISTS postings (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    draft jsonb NOT NULL, journal_entry uuid
);
CREATE INDEX IF NOT EXISTS pending_postings ON postings(seq) WHERE journal_entry IS NULL;
CREATE TABLE IF NOT EXISTS agent_credits (
    id uuid PRIMARY KEY, bill uuid NOT NULL REFERENCES documents(id), line integer NOT NULL,
    amount numeric NOT NULL CHECK(amount > 0), command jsonb NOT NULL,
    posting bigint NOT NULL UNIQUE REFERENCES postings(seq)
);
CREATE INDEX IF NOT EXISTS agent_credit_lines ON agent_credits(bill,line);
DROP TRIGGER IF EXISTS agent_credits_append_only ON agent_credits;
CREATE TRIGGER agent_credits_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON agent_credits
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
CREATE OR REPLACE VIEW settlement AS
 SELECT d.id, d.account, d.number, d.gross,
        COALESCE((SELECT sum(c.gross) FROM documents c WHERE c.cites=d.id),0) - COALESCE((SELECT sum(g.amount) FROM agent_credits g WHERE g.bill=d.id),0) AS credits,
        COALESCE((SELECT sum(r.amount) FROM receipts r WHERE r.invoice=d.id),0) AS paid
 FROM documents d WHERE d.cites IS NULL;

DROP TRIGGER IF EXISTS documents_append_only ON documents;
CREATE TRIGGER documents_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON documents
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

DROP TRIGGER IF EXISTS receipts_append_only ON receipts;
CREATE TRIGGER receipts_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON receipts
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- A case has one immutable approved credit. Its command and the journal outbox
-- row commit together. Only a posted outbox row constitutes a journal receipt.
CREATE TABLE IF NOT EXISTS compensation_credits (
    kind text NOT NULL CHECK (kind IN ('appointment', 'outage')),
    id uuid NOT NULL,
    award jsonb NOT NULL,
    posting bigint NOT NULL UNIQUE REFERENCES postings(seq),
    PRIMARY KEY (kind, id)
);
DROP TRIGGER IF EXISTS compensation_credits_append_only ON compensation_credits;
CREATE TRIGGER compensation_credits_append_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON compensation_credits
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- The journal receives only each account's control total. Imported open items
-- enter the settlement subledger as documents without further journal postings.
CREATE TABLE IF NOT EXISTS migration_receipt (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
    digest text NOT NULL UNIQUE,
    fingerprint bytea NOT NULL
);
CREATE TABLE IF NOT EXISTS migration_openings (
    source_id text PRIMARY KEY, account uuid NOT NULL UNIQUE,
    amount numeric NOT NULL, residual numeric NOT NULL
);
CREATE TABLE IF NOT EXISTS migration_open_items (
    source_id text PRIMARY KEY, document uuid NOT NULL UNIQUE REFERENCES documents(id),
    dunning_level smallint NOT NULL CHECK(dunning_level BETWEEN 0 AND 255)
);
CREATE TABLE IF NOT EXISTS migration_reconciled (
    digest text PRIMARY KEY REFERENCES migration_receipt(digest)
);
DROP TRIGGER IF EXISTS migration_receipt_append_only ON migration_receipt;
CREATE TRIGGER migration_receipt_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON migration_receipt
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS migration_openings_append_only ON migration_openings;
CREATE TRIGGER migration_openings_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON migration_openings
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS migration_open_items_append_only ON migration_open_items;
CREATE TRIGGER migration_open_items_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON migration_open_items
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS migration_reconciled_append_only ON migration_reconciled;
CREATE TRIGGER migration_reconciled_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON migration_reconciled
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

-- The journal name is chosen during owner bootstrap. Runtime startup and offline
-- cutover verify it before opening any ledger, including on replay.
CREATE TABLE IF NOT EXISTS journal_binding (
    singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton), ledger_id text NOT NULL
);
DROP TRIGGER IF EXISTS journal_binding_append_only ON journal_binding;
CREATE TRIGGER journal_binding_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON journal_binding
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

CREATE SEQUENCE IF NOT EXISTS prepaid_rf_seq;
CREATE TABLE IF NOT EXISTS prepaid_wallets (
    account uuid PRIMARY KEY, subscriptions uuid[] NOT NULL, rf text NOT NULL UNIQUE,
    enrolled_on date NOT NULL, enrollment jsonb NOT NULL,
    cap_cents bigint NOT NULL CHECK (cap_cents >= 0),
    available_cents bigint NOT NULL DEFAULT 0 CHECK (available_cents >= 0),
    shortfall_cents bigint NOT NULL DEFAULT 0 CHECK (shortfall_cents >= 0),
    shortfall_review uuid,
    CHECK ((shortfall_cents = 0) = (shortfall_review IS NULL))
);
CREATE TABLE IF NOT EXISTS prepaid_months (
    account uuid NOT NULL REFERENCES prepaid_wallets, month date NOT NULL,
    cap_cents bigint NOT NULL CHECK (cap_cents >= 0),
    spent_cents bigint NOT NULL DEFAULT 0 CHECK (spent_cents >= 0),
    PRIMARY KEY (account, month)
);
-- A position is the current monetary promise to a session. Its invocation receipts
-- live in the append-only wallet history, including zero-cent grants and releases.
CREATE TABLE IF NOT EXISTS prepaid_online_positions (
    session uuid PRIMARY KEY,
    account uuid NOT NULL REFERENCES prepaid_wallets,
    subscription uuid NOT NULL,
    month date NOT NULL CHECK (extract(day FROM month) = 1),
    sequence bigint NOT NULL CHECK (sequence >= 0),
    held_cents bigint NOT NULL CHECK (held_cents >= 0)
);
CREATE INDEX IF NOT EXISTS prepaid_outstanding_holds
    ON prepaid_online_positions(account, month) INCLUDE (held_cents) WHERE held_cents > 0;

CREATE TABLE IF NOT EXISTS prepaid_movements (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    key text NOT NULL UNIQUE, account uuid NOT NULL REFERENCES prepaid_wallets,
    kind text NOT NULL, business_date date NOT NULL, actor text NOT NULL,
    received_at timestamptz NOT NULL, recorded_at timestamptz NOT NULL,
    input jsonb NOT NULL, result jsonb NOT NULL, delta_cents bigint NOT NULL,
    exposure_cents bigint NOT NULL, posting bigint UNIQUE REFERENCES postings(seq)
);
CREATE INDEX IF NOT EXISTS prepaid_movements_account ON prepaid_movements(account, seq DESC);
CREATE UNIQUE INDEX IF NOT EXISTS prepaid_charge_evidence ON prepaid_movements((input->>'evidence')) WHERE kind='charge';
CREATE INDEX IF NOT EXISTS prepaid_charge_stream ON prepaid_movements(account, (input->>'subscription'), (input->>'month'),seq DESC) WHERE kind='charge';
DROP TRIGGER IF EXISTS prepaid_movements_append_only ON prepaid_movements;
CREATE TRIGGER prepaid_movements_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON prepaid_movements
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();

CREATE TABLE IF NOT EXISTS prepaid_proposals (
    id uuid PRIMARY KEY,
    account uuid NOT NULL REFERENCES prepaid_wallets(account),
    revision bigint NOT NULL CHECK (revision > 0),
    action text NOT NULL CHECK (action IN ('restrict', 'release')),
    reason text NOT NULL CHECK (reason IN ('empty','shortfall','cap','cleared')),
    scope uuid[] NOT NULL CHECK (cardinality(scope) > 0),
    business_date date NOT NULL,
    evaluated_on date NOT NULL,
    ready_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','confirmed','failed')),
    acknowledged_at timestamptz,
    acknowledged_by text,
    UNIQUE (account, revision)
);
CREATE OR REPLACE VIEW prepaid_latest_proposals AS
    SELECT DISTINCT ON (account) * FROM prepaid_proposals ORDER BY account, revision DESC;

CREATE TABLE IF NOT EXISTS prepaid_disputes (
    case_id uuid PRIMARY KEY,
    account uuid NOT NULL REFERENCES prepaid_wallets(account),
    opened_on date NOT NULL,
    actor text NOT NULL
);

CREATE OR REPLACE VIEW prepaid_proposal_status AS
    SELECT p.*, true AS emergency_exempt, h.action AS last_confirmed_action,
           h.acknowledged_at AS last_confirmed_at
    FROM prepaid_latest_proposals p
    LEFT JOIN LATERAL (
        SELECT action,acknowledged_at FROM prepaid_proposals
        WHERE account=p.account AND status='confirmed' ORDER BY revision DESC LIMIT 1
    ) h ON true;

-- File bytes, digest and entry claims commit together under the issuer's request id.
CREATE TABLE IF NOT EXISTS finance_batches (
    id uuid PRIMARY KEY, month date NOT NULL CHECK (extract(day FROM month)=1),
    preview_digest text NOT NULL, ledger_id text NOT NULL, adviser text NOT NULL, client text NOT NULL,
    receipt jsonb NOT NULL,
    -- Issuance holds the finance export lock until commit. Rollbacks may leave gaps.
    issue_seq bigint GENERATED ALWAYS AS IDENTITY CHECK (issue_seq > 0),
    -- List pages read the small summary without expanding account turnover from JSONB.
    issued_on text GENERATED ALWAYS AS (receipt->>'issued_on') STORED NOT NULL,
    profile_revision text GENERATED ALWAYS AS (receipt->>'profile_revision') STORED NOT NULL,
    entry_count integer GENERATED ALWAYS AS ((receipt->>'entries')::integer) STORED NOT NULL,
    row_count integer GENERATED ALWAYS AS ((receipt->>'rows')::integer) STORED NOT NULL,
    part_count integer GENERATED ALWAYS AS (jsonb_array_length(receipt->'files')) STORED NOT NULL,
    UNIQUE(ledger_id, adviser, client, month, issue_seq),
    UNIQUE(id, ledger_id, adviser, client)
);
CREATE TABLE IF NOT EXISTS finance_files (
    batch uuid NOT NULL REFERENCES finance_batches(id), part integer NOT NULL CHECK(part > 0),
    content bytea NOT NULL, PRIMARY KEY(batch, part)
);
CREATE TABLE IF NOT EXISTS finance_claims (
    batch uuid NOT NULL, ledger_id text NOT NULL, adviser text NOT NULL, client text NOT NULL,
    month date NOT NULL, entry uuid NOT NULL,
    FOREIGN KEY(batch, ledger_id, adviser, client) REFERENCES finance_batches(id, ledger_id, adviser, client),
    PRIMARY KEY(ledger_id, adviser, client, entry)
);
CREATE INDEX IF NOT EXISTS finance_claims_period ON finance_claims(ledger_id, adviser, client, month);
DROP TRIGGER IF EXISTS finance_batches_append_only ON finance_batches;
CREATE TRIGGER finance_batches_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON finance_batches
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS finance_files_append_only ON finance_files;
CREATE TRIGGER finance_files_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON finance_files
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS finance_claims_append_only ON finance_claims;
CREATE TRIGGER finance_claims_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON finance_claims
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
