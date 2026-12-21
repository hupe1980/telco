CREATE TABLE IF NOT EXISTS bindings (
    subscription uuid NOT NULL, account uuid NOT NULL, consumer text NOT NULL, subscriber text NOT NULL,
    rating_group bigint NOT NULL, kind text NOT NULL, unit text NOT NULL CHECK(unit IN ('bytes','count')),
    PRIMARY KEY(consumer,subscriber,rating_group), UNIQUE(subscription,rating_group)
);
CREATE TABLE IF NOT EXISTS sessions (
    id uuid PRIMARY KEY, consumer text NOT NULL, subscriber text NOT NULL, charging_id bigint NOT NULL,
    subscription uuid NOT NULL, account uuid NOT NULL, rating_group bigint NOT NULL,
    kind text NOT NULL, unit text NOT NULL, day date NOT NULL, pool_id uuid NOT NULL, tariff jsonb NOT NULL,
    sequence bigint NOT NULL DEFAULT -1,
    status text NOT NULL DEFAULT 'opening', used_units bigint NOT NULL DEFAULT 0,
    reported_units bigint NOT NULL DEFAULT 0, granted_units bigint NOT NULL DEFAULT 0, held_cents bigint NOT NULL DEFAULT 0,
    valid_until bigint NOT NULL, grace_until bigint NOT NULL,
    UNIQUE(consumer,subscriber,charging_id)
);
CREATE INDEX IF NOT EXISTS sessions_period ON sessions(subscription,day);
CREATE INDEX IF NOT EXISTS sessions_pool ON sessions(pool_id,day,id);
CREATE INDEX IF NOT EXISTS sessions_expiry ON sessions(grace_until) WHERE status='open';
CREATE TABLE IF NOT EXISTS invocations (
    session uuid NOT NULL REFERENCES sessions(id), sequence bigint NOT NULL,
    operation text NOT NULL, request jsonb NOT NULL, response jsonb NOT NULL,
    used_units bigint NOT NULL, granted_units bigint NOT NULL, settled_cents bigint NOT NULL,
    held_cents bigint NOT NULL, funded_cents bigint NOT NULL, excess_cents bigint NOT NULL,
    report_id uuid UNIQUE, duration_ms bigint NOT NULL,
    PRIMARY KEY(session,sequence)
);
CREATE TABLE IF NOT EXISTS reports (
    id uuid PRIMARY KEY REFERENCES invocations(report_id), subscription uuid NOT NULL,
    day date NOT NULL, kind text NOT NULL, quantity bigint NOT NULL, delivered boolean NOT NULL DEFAULT false, retry_at bigint NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS pools (id uuid PRIMARY KEY, sequence bigint NOT NULL DEFAULT 0);
-- Daily latency histogram for client-visible attempts. Keys contain no subscriber data.
CREATE TABLE IF NOT EXISTS decision_counts (
    day date NOT NULL, channel text NOT NULL, operation text NOT NULL,
    latency_ms bigint NOT NULL, refused boolean NOT NULL, attempts bigint NOT NULL,
    PRIMARY KEY(day,channel,operation,latency_ms,refused)
);

-- The prepaid balance.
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
    -- What billd has taken over for the account system.
    billed_cents bigint NOT NULL DEFAULT 0 CHECK (billed_cents >= 0),
    PRIMARY KEY (account, month)
);
CREATE INDEX IF NOT EXISTS prepaid_months_unbilled ON prepaid_months(month, account)
    WHERE spent_cents <> billed_cents;
-- What the balance promises to a pool of running sessions.
CREATE TABLE IF NOT EXISTS prepaid_online_positions (
    session uuid PRIMARY KEY,
    account uuid NOT NULL REFERENCES prepaid_wallets,
    subscription uuid NOT NULL,
    month date NOT NULL CHECK (extract(day FROM month) = 1),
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
    exposure_cents bigint NOT NULL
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
