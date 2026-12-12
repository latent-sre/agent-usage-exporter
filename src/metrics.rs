use crate::{
    now,
    provider::{Agent, Model, Usage},
};
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Gauge, Meter},
};

pub struct Metrics {
    tokens: Counter<u64>,
    reported: Counter<u64>,
    unclassified: Counter<u64>,
    unclassified_records: Counter<u64>,
    up: Gauge<u64>,
    success: Gauge<u64>,
    event: Gauge<u64>,
    rows: Counter<u64>,
    invalid: Counter<u64>,
    duplicates: Counter<u64>,
    ambiguous: Counter<u64>,
    unknown: Counter<u64>,
    sent: Counter<u64>,
    errors: Counter<u64>,
    dropped: Counter<u64>,
    delivered: Gauge<u64>,
    retries: Counter<u64>,
    queued: Gauge<u64>,
    capacity: Gauge<u64>,
}
impl Metrics {
    pub fn new(m: &Meter) -> Self {
        let counter = |name, unit| m.u64_counter(name).with_unit(unit).build();
        let gauge = |name, unit| m.u64_gauge(name).with_unit(unit).build();
        Self {
            tokens: counter("ai_tokens", "{token}"),
            reported: counter("ai_reported_tokens", "{token}"),
            unclassified: counter("ai_unclassified_tokens", "{token}"),
            unclassified_records: counter("ai_collector_unclassified_records", "{record}"),
            up: gauge("ai_collector_up", "1"),
            success: gauge("ai_collector_last_success_timestamp_seconds", "s"),
            event: gauge("ai_collector_last_event_timestamp_seconds", "s"),
            rows: counter("ai_collector_records_processed", "{record}"),
            invalid: counter("ai_collector_parse_errors", "{record}"),
            duplicates: counter("ai_collector_duplicates_suppressed", "{record}"),
            ambiguous: counter("ai_collector_accounting_discrepancies", "{record}"),
            unknown: counter("ai_collector_unknown_models", "{record}"),
            sent: counter("ai_exporter_metrics_sent", "{point}"),
            errors: counter("ai_exporter_export_errors", "{attempt}"),
            dropped: counter("ai_exporter_metrics_dropped", "{point}"),
            retries: counter("ai_exporter_export_retries", "{attempt}"),
            queued: gauge("ai_exporter_queue_size", "{point}"),
            capacity: gauge("ai_exporter_queue_capacity", "{point}"),
            delivered: gauge("ai_exporter_last_success_timestamp_seconds", "s"),
        }
    }
    pub fn health(&self, agent: Agent, up: bool) {
        let labels = [KeyValue::new("agent", agent.name())];
        self.up.record(up as u64, &labels);
        if up {
            self.success.record(now(), &labels)
        }
    }
    pub fn scan(
        &self,
        agent: Agent,
        rows: u64,
        invalid: u64,
        huge: u64,
        duplicates: u64,
        ambiguous: u64,
    ) {
        let labels = [KeyValue::new("agent", agent.name())];
        self.rows.add(rows, &labels);
        self.unclassified_records.add(0, &labels);
        self.duplicates.add(duplicates, &labels);
        self.ambiguous.add(ambiguous, &labels);
        for (reason, count) in [("schema", invalid), ("oversize", huge)] {
            self.invalid
                .add(count, &[labels[0].clone(), KeyValue::new("reason", reason)]);
        }
    }
    pub fn usage(&self, agent: Agent, u: &Usage, live: bool) {
        let label = KeyValue::new("agent", agent.name());
        if u.model == Model::Unknown {
            self.unknown.add(1, std::slice::from_ref(&label));
        }
        if let Some(time) = u.time.filter(|t| live && *t >= 0) {
            self.event.record(time as u64, std::slice::from_ref(&label))
        }
        let model = KeyValue::new("model", u.model.name());
        for (kind, n) in u.tokens.classified() {
            if let Some(n) = n {
                self.tokens.add(
                    if live { n } else { 0 },
                    &[label.clone(), model.clone(), KeyValue::new("type", kind)],
                );
            }
        }
        if live && u.tokens.unclassified.is_some_and(|n| n > 0) {
            self.unclassified_records
                .add(1, std::slice::from_ref(&label));
        }
        let labels = [label, model];
        if let Some(n) = u.tokens.reported {
            self.reported.add(if live { n } else { 0 }, &labels);
        }
        if let Some(n) = u.tokens.unclassified {
            self.unclassified.add(if live { n } else { 0 }, &labels);
        }
    }
    pub fn enable_destination(&self, name: &'static str, capacity: u32) {
        let labels = [KeyValue::new("destination", name)];
        self.sent.add(0, &labels);
        self.retries.add(0, &labels);
        self.queued.record(0, &labels);
        self.capacity.record(capacity.into(), &labels);
        for reason in [
            "transport",
            "timeout",
            "retryable",
            "partial",
            "protocol",
            "rejected",
        ] {
            self.errors
                .add(0, &[labels[0].clone(), KeyValue::new("reason", reason)]);
        }
        for reason in ["rejected", "queue_full", "retry_exhausted", "unknown"] {
            self.drop_points(name, reason, 0);
        }
    }
    pub fn backlog(&self, name: &'static str, points: usize) {
        self.queued
            .record(points as u64, &[KeyValue::new("destination", name)]);
    }
    pub fn retry(&self, name: &'static str) {
        self.retries.add(1, &[KeyValue::new("destination", name)]);
    }
    pub fn delivery_error(&self, name: &'static str, reason: &'static str) {
        self.errors.add(
            1,
            &[
                KeyValue::new("destination", name),
                KeyValue::new("reason", reason),
            ],
        );
    }
    pub fn drop_points(&self, name: &'static str, reason: &'static str, n: u64) {
        self.dropped.add(
            n,
            &[
                KeyValue::new("destination", name),
                KeyValue::new("reason", reason),
            ],
        );
    }
    pub fn delivery(&self, name: &'static str, sent: u64, rejected: u64) {
        let dest = KeyValue::new("destination", name);
        self.sent.add(sent, std::slice::from_ref(&dest));
        if rejected > 0 {
            self.delivery_error(name, "partial");
            self.drop_points(name, "rejected", rejected);
        } else {
            self.delivered.record(now(), &[dest]);
        }
    }
}
