-- Operator records the holder's text-form declaration before the billing period.
CREATE TABLE IF NOT EXISTS evn_preferences (
    subscription uuid NOT NULL,
    effective_on date NOT NULL,
    recorded_on date NOT NULL,
    mode text NOT NULL CHECK (mode IN ('off','shortened','full')),
    include_bundled boolean NOT NULL,
    declaration text NOT NULL,
    evidence_ref uuid,
    recorded_by text NOT NULL,
    PRIMARY KEY (subscription, effective_on)
);

-- Only the elected presentation travels beyond classification. A staged row becomes
-- readable in the same transaction that confirms its classified delivery to billing.
CREATE TABLE IF NOT EXISTS evn_calls (
    batch uuid NOT NULL,
    row_index integer NOT NULL,
    subscription uuid NOT NULL,
    meter text NOT NULL,
    answered_at text NOT NULL,
    seconds bigint NOT NULL CHECK(seconds > 0),
    destination text NOT NULL,
    include_bundled boolean NOT NULL,
    accepted boolean NOT NULL DEFAULT false,
    PRIMARY KEY (batch, row_index)
);
CREATE INDEX IF NOT EXISTS evn_call_meter ON evn_calls(meter);
CREATE UNIQUE INDEX IF NOT EXISTS evn_accepted_meter ON evn_calls(meter) WHERE accepted;


-- One opaque meter key prevents a later export from restaging erased details.
CREATE TABLE IF NOT EXISTS evn_erased (
    meter text PRIMARY KEY
);
