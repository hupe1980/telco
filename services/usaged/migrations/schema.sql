-- The public receipt is immutable. Only an undelivered, already classified handoff
-- needs subscription and usage facts. Drop it on acknowledgement.
CREATE TABLE IF NOT EXISTS voice_batches (
    id uuid PRIMARY KEY,
    sequence bigserial UNIQUE NOT NULL,
    source text NOT NULL,
    fingerprint bytea NOT NULL,
    received_on date NOT NULL,
    plan text NOT NULL
);
CREATE TABLE IF NOT EXISTS voice_pending (
    batch uuid PRIMARY KEY REFERENCES voice_batches(id),
    retry_order bigserial NOT NULL UNIQUE,
    classified jsonb NOT NULL,
    outcomes jsonb NOT NULL
);
CREATE TABLE IF NOT EXISTS voice_receipts (
    batch uuid PRIMARY KEY REFERENCES voice_batches(id),
    receipt jsonb NOT NULL
);
CREATE INDEX IF NOT EXISTS voice_batches_source_sequence ON voice_batches(source, sequence DESC);
