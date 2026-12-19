-- A local accelerator only. Older SQLite writers also invalidate it, even
-- when they change a projection without touching its original reservation.
CREATE TABLE IF NOT EXISTS aue_append_cache(
    scope TEXT PRIMARY KEY, payload TEXT NOT NULL, digest TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS aue_cache_event_insert AFTER INSERT ON aue_events
BEGIN DELETE FROM aue_append_cache WHERE scope=NEW.scope; END;
CREATE TRIGGER IF NOT EXISTS aue_cache_event_delete AFTER DELETE ON aue_events
BEGIN DELETE FROM aue_append_cache WHERE scope=OLD.scope; END;
CREATE TRIGGER IF NOT EXISTS aue_cache_event_update AFTER UPDATE ON aue_events
BEGIN DELETE FROM aue_append_cache WHERE scope IN (OLD.scope, NEW.scope); END;
CREATE TRIGGER IF NOT EXISTS aue_cache_span_insert AFTER INSERT ON aue_spans
BEGIN DELETE FROM aue_append_cache WHERE scope=NEW.scope; END;
CREATE TRIGGER IF NOT EXISTS aue_cache_span_delete AFTER DELETE ON aue_spans
BEGIN DELETE FROM aue_append_cache WHERE scope=OLD.scope; END;
CREATE TRIGGER IF NOT EXISTS aue_cache_span_update AFTER UPDATE ON aue_spans
BEGIN DELETE FROM aue_append_cache WHERE scope IN (OLD.scope, NEW.scope); END;
