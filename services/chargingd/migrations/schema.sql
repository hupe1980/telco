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
-- A committed intent precedes every remote write. Only the front intent for a
-- subscription may change its wallet or draw shared included units.
CREATE TABLE IF NOT EXISTS intents (
    subscription uuid PRIMARY KEY, session uuid NOT NULL REFERENCES sessions(id), command jsonb NOT NULL
);
CREATE TABLE IF NOT EXISTS invocations (
    session uuid NOT NULL REFERENCES sessions(id), sequence bigint NOT NULL,
    operation text NOT NULL, request jsonb NOT NULL, response jsonb NOT NULL,
    used_units bigint NOT NULL, granted_units bigint NOT NULL, settled_cents bigint NOT NULL,
    held_cents bigint NOT NULL, funded_cents bigint NOT NULL, excess_cents bigint NOT NULL,
    journal text, report_id uuid UNIQUE, duration_ms bigint NOT NULL,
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
