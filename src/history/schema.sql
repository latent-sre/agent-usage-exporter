CREATE TABLE IF NOT EXISTS aue_schema(version BIGINT PRIMARY KEY);
INSERT INTO aue_schema SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM aue_schema) ON CONFLICT DO NOTHING;
CREATE TABLE IF NOT EXISTS aue_scopes(
    scope TEXT PRIMARY KEY, generation BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS aue_events(
    scope TEXT NOT NULL, event_id TEXT NOT NULL, revision BIGINT NOT NULL,
    digest TEXT NOT NULL, happened BIGINT, payload TEXT NOT NULL,
    conflicted BIGINT NOT NULL, deleted BIGINT NOT NULL,
    PRIMARY KEY(scope,event_id)
);
CREATE INDEX IF NOT EXISTS aue_time ON aue_events(scope,happened);
CREATE TABLE IF NOT EXISTS aue_revisions(
    scope TEXT NOT NULL, event_id TEXT NOT NULL, revision BIGINT NOT NULL,
    digest TEXT NOT NULL, payload TEXT NOT NULL, observed BIGINT NOT NULL,
    PRIMARY KEY(scope,event_id,revision,digest)
);
CREATE TABLE IF NOT EXISTS aue_sources(
    scope TEXT NOT NULL, source TEXT NOT NULL, checkpoint TEXT NOT NULL,
    scanned BIGINT NOT NULL, invalid BIGINT NOT NULL, ambiguous BIGINT NOT NULL,
    repeats BIGINT NOT NULL, baselines BIGINT NOT NULL, updated BIGINT NOT NULL,
    PRIMARY KEY(scope,source)
);
CREATE TABLE IF NOT EXISTS aue_outbox(
    scope TEXT NOT NULL, installation TEXT NOT NULL, seq BIGINT NOT NULL,
    event_id TEXT NOT NULL, revision BIGINT NOT NULL, digest TEXT NOT NULL, created BIGINT NOT NULL,
    PRIMARY KEY(scope,installation,seq)
);
CREATE INDEX IF NOT EXISTS aue_outbox_event ON aue_outbox(scope,event_id);
CREATE TABLE IF NOT EXISTS aue_delivery_epochs(
    scope TEXT NOT NULL, installation TEXT NOT NULL, delivery TEXT NOT NULL,
    PRIMARY KEY(scope,installation)
);
CREATE TABLE IF NOT EXISTS aue_receipts(
    scope TEXT NOT NULL, installation TEXT NOT NULL, seq BIGINT NOT NULL,
    digest TEXT NOT NULL, received BIGINT NOT NULL, PRIMARY KEY(scope,installation,seq)
);
CREATE TABLE IF NOT EXISTS aue_protocol(version BIGINT PRIMARY KEY);
INSERT INTO aue_protocol SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM aue_protocol) ON CONFLICT DO NOTHING;
CREATE TABLE IF NOT EXISTS aue_streams(
    scope TEXT NOT NULL, session_id TEXT NOT NULL, totals TEXT NOT NULL,
    PRIMARY KEY(scope,session_id)
);
CREATE TABLE IF NOT EXISTS aue_spans(
    scope TEXT NOT NULL, session_id TEXT NOT NULL, basis BIGINT NOT NULL,
    begin_at BIGINT NOT NULL, finish BIGINT NOT NULL, event_id TEXT NOT NULL,
    PRIMARY KEY(scope,session_id,basis,finish)
);
