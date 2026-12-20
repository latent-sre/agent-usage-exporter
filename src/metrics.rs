use crate::{
    now,
    provider::{Agent, Exclusion, Model, Usage},
    quota::Quota,
    reader::Credit,
};
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Gauge, Meter},
};

/// Largest integer distinguishable from both adjacent counts by an OTLP double or JavaScript.
pub(crate) const MAX_EXACT_COUNT: u64 = (1_u64 << 53) - 1;

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "The inclusive limit is representable exactly and the guard requires a nonnegative integer"
)]
pub(crate) fn exact_count(value: f64) -> Option<u64> {
    if (0.0..=MAX_EXACT_COUNT as f64).contains(&value) && value.fract() == 0.0 {
        Some(value as u64)
    } else {
        None
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "Only the live dollar counter is approximate. Historical prices use exact nanodollars"
)]
fn dollars(nano: u64) -> f64 {
    nano as f64 / 1e9
}

#[derive(Clone, Copy)]
pub enum Activity {
    Session,
    Turn,
}

// Reader availability temporarily masks these checks. It must not replace
// the last observation, especially a quota validation failure.
#[derive(Default)]
struct CodexChecks {
    sessions: bool,
    turns: bool,
    quota: Option<bool>,
}

pub struct Metrics {
    codex: std::sync::Mutex<CodexChecks>,
    pub quota: Option<Quota>,
    enabled: Gauge<u64>,
    quota_rejections: Counter<u64>,
    capability: Gauge<u64>,
    feature_up: Gauge<u64>,
    tracked: Gauge<u64>,
    discovered: Gauge<u64>,
    sessions: Counter<u64>,
    turns: Counter<u64>,
    agent_build: Gauge<u64>,
    versions: std::sync::Mutex<Vec<String>>,
    prices: Option<crate::prices::Book>,
    estimated: Counter<f64>,
    unpriced: Counter<u64>,
    tokens: Counter<u64>,
    provider_tokens: Counter<u64>,
    recovered: Counter<u64>,
    recovery_records: Counter<u64>,
    input_complete: Gauge<u64>,
    reported: Counter<u64>,
    unclassified: Counter<u64>,
    unclassified_records: Counter<u64>,
    up: Gauge<u64>,
    success: Gauge<u64>,
    event: Gauge<u64>,
    latest: std::sync::Mutex<[u64; 5]>,
    rows: Counter<u64>,
    invalid: Counter<u64>,
    duplicates: Counter<u64>,
    ambiguous: Counter<u64>,
    exclusions: Counter<u64>,
    unknown: Counter<u64>,
    sent: Counter<u64>,
    errors: Counter<u64>,
    dropped: Counter<u64>,
    delivered: Gauge<u64>,
    retries: Counter<u64>,
    queued: Gauge<u64>,
    capacity: Gauge<u64>,
    snapshot_points: Gauge<u64>,
}
impl Metrics {
    pub fn new(m: &Meter, quota: Option<Quota>, prices: Option<crate::prices::Book>) -> Self {
        let counter = |name, unit| m.u64_counter(name).with_unit(unit).build();
        let gauge = |name, unit| m.u64_gauge(name).with_unit(unit).build();
        gauge("ai_exporter_start_time_seconds", "s").record(now(), &[]);
        gauge("ai_exporter_build_info", "1")
            .record(1, &[KeyValue::new("version", env!("CARGO_PKG_VERSION"))]);
        Self {
            codex: std::sync::Mutex::default(),
            quota,
            quota_rejections: counter("ai_collector_quota_rejections", "{observation}"),
            enabled: gauge("ai_collector_feature_enabled", "1"),
            capability: gauge("ai_collector_capability", "1"),
            feature_up: gauge("ai_collector_feature_up", "1"),
            tracked: gauge("ai_collector_files_tracked", "{file}"),
            discovered: gauge("ai_collector_files_discovered", "{file}"),
            sessions: counter("ai_sessions_started", "{session}"),
            turns: counter("ai_turns", "{turn}"),
            agent_build: gauge("ai_agent_build_info", "1"),
            versions: std::sync::Mutex::default(),
            prices,
            estimated: m
                .f64_counter("ai_estimated_cost_usd")
                .with_unit("USD")
                .build(),
            unpriced: counter("ai_unpriced_tokens", "{token}"),
            tokens: counter("ai_tokens", "{token}"),
            provider_tokens: counter("ai_provider_tokens", "{token}"),
            recovered: counter("ai_recovered_tokens", "{token}"),
            recovery_records: counter("ai_collector_recovery_records", "{record}"),
            input_complete: gauge("ai_input_breakdown_complete", "1"),
            reported: counter("ai_reported_tokens", "{token}"),
            unclassified: counter("ai_unclassified_tokens", "{token}"),
            unclassified_records: counter("ai_collector_unclassified_records", "{record}"),
            up: gauge("ai_collector_up", "1"),
            success: gauge("ai_collector_last_success_timestamp_seconds", "s"),
            latest: std::sync::Mutex::default(),
            event: gauge("ai_collector_last_event_timestamp_seconds", "s"),
            rows: counter("ai_collector_records_processed", "{record}"),
            invalid: counter("ai_collector_parse_errors", "{record}"),
            duplicates: counter("ai_collector_duplicates_suppressed", "{record}"),
            ambiguous: counter("ai_collector_accounting_discrepancies", "{record}"),
            exclusions: counter("ai_collector_accounting_exclusions", "{record}"),
            unknown: counter("ai_collector_unknown_models", "{record}"),
            sent: counter("ai_exporter_metrics_sent", "{point}"),
            errors: counter("ai_exporter_export_errors", "{attempt}"),
            dropped: counter("ai_exporter_metrics_dropped", "{point}"),
            retries: counter("ai_exporter_export_retries", "{attempt}"),
            queued: gauge("ai_exporter_queue_size", "{point}"),
            capacity: gauge("ai_exporter_queue_capacity", "{point}"),
            snapshot_points: gauge("ai_exporter_snapshot_points", "{point}"),
            delivered: gauge("ai_exporter_last_success_timestamp_seconds", "s"),
        }
    }
    pub fn enable_source(&self, agent: Agent, native: bool, file: bool) {
        let labels = [KeyValue::new("agent", agent.name())];
        let enabled = |feature: &'static str, on| {
            self.enabled.record(
                u64::from(on),
                &[labels[0].clone(), KeyValue::new("feature", feature)],
            );
        };
        // Native counters are independent streams without per-request alignment.
        if agent == Agent::Claude {
            self.input_complete
                .record(u64::from(file && !native), &labels);
        }
        if file && !native {
            self.recovered.add(0, &labels);
            for result in ["recovered", "undated", "outside_window"] {
                self.recovery_records
                    .add(0, &[labels[0].clone(), KeyValue::new("result", result)]);
            }
        }
        enabled("tokens", file || native);
        enabled("account_attribution", false);
        enabled(
            "quota",
            self.quota.as_ref().is_some_and(|q| q.enabled(agent)),
        );
        enabled("sessions", file && agent == Agent::Codex);
        enabled("turns", file && agent == Agent::Codex);
        enabled("native_otlp", native);
        if file && agent == Agent::Codex {
            self.sessions.add(0, &labels);
            self.turns.add(0, &labels);
        }
    }
    pub fn quota_rejected(&self, agent: Agent, reason: &'static str) {
        self.quota_rejections.add(
            1,
            &[
                KeyValue::new("agent", agent.name()),
                KeyValue::new("reason", reason),
            ],
        );
    }
    pub fn feature(&self, agent: Agent, name: &'static str, up: bool) {
        self.feature_up.record(
            u64::from(up),
            &[
                KeyValue::new("agent", agent.name()),
                KeyValue::new("feature", name),
            ],
        );
    }
    pub fn supported(&self, agent: Agent, name: &'static str) {
        self.capability.record(
            1,
            &[
                KeyValue::new("agent", agent.name()),
                KeyValue::new("feature", name),
            ],
        );
    }
    pub fn activity(&self, agent: Agent, event: Activity) {
        let labels = [KeyValue::new("agent", agent.name())];
        let (counter, name) = match event {
            Activity::Session => (&self.sessions, "sessions"),
            Activity::Turn => (&self.turns, "turns"),
        };
        counter.add(1, &labels);
        self.supported(agent, name);
        if let Ok(mut checks) = self.codex.lock() {
            match event {
                Activity::Session => checks.sessions = true,
                Activity::Turn => checks.turns = true,
            }
        }
    }
    pub fn quota_check(&self, valid: bool) {
        if let Ok(mut checks) = self.codex.lock() {
            checks.quota = Some(valid);
        }
    }
    pub fn version(&self, agent: Agent, version: &str) {
        if let Ok(mut seen) = self.versions.lock()
            && seen.len() < 8
            && !seen.iter().any(|s| s == version)
        {
            seen.push(version.to_owned());
            self.agent_build.record(
                1,
                &[
                    KeyValue::new("agent", agent.name()),
                    KeyValue::new("version", version.to_owned()),
                ],
            );
        }
    }
    pub fn health(
        &self,
        agent: Agent,
        up: bool,
        valid: bool,
        discovered: u64,
        tracked: u64,
        native: bool,
    ) {
        let labels = [KeyValue::new("agent", agent.name())];
        self.tracked.record(tracked, &labels);
        self.discovered.record(discovered, &labels);
        if !native {
            self.feature(agent, "tokens", up && valid);
        }
        if agent == Agent::Codex
            && let Ok(checks) = self.codex.lock()
        {
            if checks.sessions {
                self.feature(agent, "sessions", up);
            }
            if checks.turns {
                self.feature(agent, "turns", up);
            }
            if let Some(valid) = checks.quota {
                self.feature(agent, "quota", up && valid);
            }
        }
        self.up.record(u64::from(up), &labels);
        if up {
            self.success.record(now(), &labels);
        }
    }
    pub fn scan(
        &self,
        agent: Agent,
        rows: u64,
        invalid: u64,
        huge: u64,
        duplicates: u64,
        exclusions: &std::collections::BTreeMap<Exclusion, u64>,
    ) {
        let labels = [KeyValue::new("agent", agent.name())];
        self.rows.add(rows, &labels);
        self.unclassified_records.add(0, &labels);
        self.duplicates.add(duplicates, &labels);
        self.ambiguous.add(exclusions.values().sum(), &labels);
        for (reason, count) in exclusions {
            self.exclusions.add(
                *count,
                &[labels[0].clone(), KeyValue::new("reason", reason.label())],
            );
        }
        for (reason, count) in [("schema", invalid), ("oversize", huge)] {
            self.invalid
                .add(count, &[labels[0].clone(), KeyValue::new("reason", reason)]);
        }
    }
    pub fn usage(&self, agent: Agent, u: &Usage, credit: Credit) {
        let live = credit == Credit::Live;
        let provider = u.provider.map(super::provider::Service::name);
        let label = KeyValue::new("agent", agent.name());
        // Once an input class is missing, the cumulative denominator stays
        // incomplete until these counters reset, even if later rows are complete.
        if live
            && agent == Agent::Claude
            && (u.tokens.input.is_none()
                || u.tokens.cache_read.is_none()
                || u.tokens.cache_write.is_none())
        {
            self.input_complete.record(0, std::slice::from_ref(&label));
        }
        if u.model == Model::Unknown {
            self.unknown.add(1, std::slice::from_ref(&label));
        }
        if live
            && let Some(time) = u.time.and_then(|t| u64::try_from(t).ok())
            && let Ok(mut latest) = self.latest.lock()
        {
            let last = match agent {
                Agent::Claude => &mut latest[0],
                Agent::Codex => &mut latest[1],
                Agent::Agy => &mut latest[2],
                Agent::Opencode => &mut latest[3],
                Agent::Gemini => &mut latest[4],
            };
            *last = (*last).max(time);
            self.event.record(*last, std::slice::from_ref(&label));
        }
        let model = KeyValue::new("model", u.model.name());
        let rate = self
            .prices
            .as_ref()
            .and_then(|b| b.rate(agent, u.model, u.provider, u.time));
        let mut unpriced = u.tokens.unclassified.unwrap_or(0);
        for (kind, n) in u.tokens.classified() {
            if let Some(n) = n {
                let labels = [label.clone(), model.clone(), KeyValue::new("type", kind)];
                let value = if live { n } else { 0 };
                self.tokens.add(value, &labels);
                match rate.and_then(|r| r.estimate(kind, n)) {
                    Some(nano) => self
                        .estimated
                        .add(if live { dollars(nano) } else { 0.0 }, &labels),
                    None => unpriced += n,
                }
                if let Some(provider) = provider {
                    let [agent, model, kind] = labels;
                    self.provider_tokens.add(
                        value,
                        &[agent, model, kind, KeyValue::new("provider", provider)],
                    );
                }
            }
        }
        if live && u.tokens.unclassified.is_some_and(|n| n > 0) {
            self.unclassified_records
                .add(1, std::slice::from_ref(&label));
        }
        let labels = [label, model];
        if self.prices.is_some() && live && unpriced > 0 {
            self.unpriced.add(unpriced, &labels);
        }
        if let Some(n) = u.tokens.reported {
            self.reported.add(if live { n } else { 0 }, &labels);
        }
        if let Some(n) = u.tokens.unclassified {
            self.unclassified.add(if live { n } else { 0 }, &labels);
        }
        // Publish recovery status from the same credit decision. Neither
        // file reader can accidentally publish a recovered row as live.
        let result = match credit {
            Credit::Live | Credit::Baseline => return,
            Credit::Undated => "undated",
            Credit::OutsideWindow => "outside_window",
            Credit::Recovered => {
                let n = u.tokens.accounted();
                self.recovered
                    .add(n, &[KeyValue::new("agent", agent.name())]);
                "recovered"
            }
        };
        self.recovery_records.add(
            1,
            &[
                KeyValue::new("agent", agent.name()),
                KeyValue::new("result", result),
            ],
        );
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
        for reason in [
            "rejected",
            "queue_full",
            "snapshot_too_large",
            "retry_exhausted",
            "unknown",
        ] {
            self.drop_points(name, reason, 0);
        }
    }
    pub fn snapshot_points(&self, name: &'static str, points: usize) {
        self.snapshot_points
            .record(points as u64, &[KeyValue::new("destination", name)]);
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
