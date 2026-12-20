//! Project the same registry as /metrics. Join quota values on their full
//! identity and omit ambiguous values rather than picking a matching series.
use prometheus::{Registry, proto::MetricType};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
struct Reader {
    up: Option<bool>,
    tokens_up: Option<bool>,
    native_up: Option<bool>,
    quota_up: Option<bool>,
    context_up: Option<bool>,
    #[serde(skip)]
    checks: Checks,
    parse_errors: Option<u64>,
    discrepancies: Option<u64>,
    exclusions: BTreeMap<String, u64>,
    sessions_started: Option<u64>,
    turns_completed: Option<u64>,
    active_user_seconds: Option<f64>,
    active_cli_seconds: Option<f64>,
    versions: Vec<String>,
    last_success: Option<u64>,
    last_event: Option<u64>,
    recovered: Option<u64>,
}

// Keep raw feature gauges separate from the published native writer status.
#[derive(Default)]
struct Checks {
    file_registered: bool,
    tokens_enabled: Option<bool>,
    native_enabled: Option<bool>,
    transport_up: Option<bool>,
}

impl Reader {
    fn native_status(&self) -> Option<bool> {
        match (
            self.checks.native_enabled,
            self.checks.transport_up,
            self.tokens_up,
        ) {
            (Some(true), Some(false), _) | (Some(true), _, Some(false)) => Some(false),
            (Some(true), Some(true), Some(true)) => Some(true),
            _ => None,
        }
    }

    fn pending(&self) -> bool {
        if self.checks.file_registered && self.up.is_none() {
            return true;
        }
        if self.checks.native_enabled == Some(true) {
            return self.native_up.is_none();
        }
        self.up.is_none()
            && !(self.checks.tokens_enabled == Some(false)
                && (self.quota_up.is_some() || self.context_up.is_some()))
    }
}

#[derive(Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct Slot<'a> {
    agent: &'a str,
    scope: &'a str,
    bucket: &'a str,
    window: &'a str,
}

#[derive(Default, Serialize)]
struct Meter {
    available: Option<bool>,
    ratio: Option<f64>,
    units: Option<f64>,
    observed_at: Option<u64>,
    reset: Option<u64>,
    ambiguous: bool,
}

#[derive(Serialize)]
struct Reading<'a> {
    #[serde(flatten)]
    slot: Slot<'a>,
    #[serde(flatten)]
    meter: Meter,
}

#[derive(Serialize)]
struct Tokens<'a> {
    agent: &'a str,
    model: &'a str,
    kind: &'a str,
    value: u64,
}

#[derive(Serialize)]
struct Route<'a> {
    provider: &'a str,
    #[serde(flatten)]
    tokens: Tokens<'a>,
}

fn add(sum: &mut Option<u64>, n: u64) -> Option<()> {
    let total = sum.unwrap_or(0).checked_add(n)?;
    if total > crate::metrics::MAX_EXACT_COUNT {
        return None;
    }
    *sum = Some(total);
    Some(())
}

#[expect(
    clippy::float_cmp,
    reason = "Status gauges encode exact 0 and 1 values"
)]
fn is_up(value: f64) -> bool {
    value == 1.0
}

#[derive(Default)]
struct Snapshot<'a> {
    readers: BTreeMap<&'a str, Reader>,
    quotas: BTreeMap<Slot<'a>, Meter>,
    tokens: Vec<Tokens<'a>>,
    provider_tokens: Vec<Route<'a>>,
    classified: Option<u64>,
    unclassified: Option<u64>,
    forecast_recorder_up: Option<bool>,
    gaps: bool,
}

pub(super) fn snapshot(registry: &Registry) -> Option<String> {
    let families = registry.gather();
    let mut snapshot = Snapshot::default();
    for family in &families {
        for m in family.get_metric() {
            let label = |name: &str| {
                m.get_label()
                    .iter()
                    .find(|l| l.name() == name)
                    .map(prometheus::proto::LabelPair::value)
            };
            let n = match family.get_field_type() {
                MetricType::COUNTER => m.get_counter().get_value(),
                MetricType::GAUGE => m.get_gauge().get_value(),
                _ => continue,
            };
            // Recorder health is per profile, without an agent label.
            if family.name() == "ai_forecast_recorder_up" {
                snapshot.forecast_recorder_up = Some(is_up(n));
                snapshot.gaps |= n == 0.;
                continue;
            }
            let Some(agent) = label("agent") else {
                continue;
            };
            snapshot.record(agent, family.name(), n, label)?;
        }
    }
    snapshot.encode()
}

impl<'a> Snapshot<'a> {
    fn record(
        &mut self,
        agent: &'a str,
        name: &str,
        n: f64,
        label: impl Fn(&str) -> Option<&'a str>,
    ) -> Option<()> {
        match name {
            name @ ("ai_tokens_total" | "ai_provider_tokens_total") => {
                let value = crate::metrics::exact_count(n)?;
                let entry = Tokens {
                    agent,
                    model: label("model")?,
                    kind: label("type")?,
                    value,
                };
                if name == "ai_tokens_total" {
                    add(&mut self.classified, value)?;
                    self.tokens.push(entry);
                } else {
                    // Provider points are a subset of the main series.
                    self.provider_tokens.push(Route {
                        provider: label("provider")?,
                        tokens: entry,
                    });
                }
            }
            "ai_unclassified_tokens_total" => {
                add(&mut self.unclassified, crate::metrics::exact_count(n)?)?;
            }
            name @ ("ai_quota_available"
            | "ai_quota_remaining_ratio"
            | "ai_quota_remaining_units"
            | "ai_quota_last_observation_timestamp_seconds"
            | "ai_quota_reset_timestamp_seconds") => {
                let slot = Slot {
                    agent,
                    scope: label("scope")?,
                    bucket: label("bucket")?,
                    window: label("window")?,
                };
                let meter = self.quotas.entry(slot).or_default();
                meter.ambiguous |= match name {
                    "ai_quota_available" => meter.available.replace(is_up(n)).is_some(),
                    "ai_quota_remaining_ratio" => meter.ratio.replace(n).is_some(),
                    "ai_quota_remaining_units" => meter.units.replace(n).is_some(),
                    "ai_quota_last_observation_timestamp_seconds" => meter
                        .observed_at
                        .replace(crate::metrics::exact_count(n)?)
                        .is_some(),
                    _ => meter
                        .reset
                        .replace(crate::metrics::exact_count(n)?)
                        .is_some(),
                };
            }
            _ => self.record_reader(agent, name, n, label)?,
        }
        Some(())
    }

    fn record_reader(
        &mut self,
        agent: &'a str,
        name: &str,
        n: f64,
        label: impl Fn(&str) -> Option<&'a str>,
    ) -> Option<()> {
        match name {
            "ai_collector_up" => self.readers.entry(agent).or_default().up = Some(is_up(n)),
            // Every configured file reader registers the zero-count scan
            // before serving, even when OTLP owns this agent's tokens.
            "ai_collector_records_processed_total" => {
                self.readers
                    .entry(agent)
                    .or_default()
                    .checks
                    .file_registered = true;
            }
            name @ ("ai_collector_feature_enabled" | "ai_collector_feature_up") => {
                let reader = self.readers.entry(agent).or_default();
                let status = Some(is_up(n));
                match (name, label("feature")) {
                    ("ai_collector_feature_enabled", Some("tokens")) => {
                        reader.checks.tokens_enabled = status;
                    }
                    ("ai_collector_feature_enabled", Some("native_otlp")) => {
                        reader.checks.native_enabled = status;
                    }
                    ("ai_collector_feature_up", Some("tokens")) => reader.tokens_up = status,
                    ("ai_collector_feature_up", Some("native_otlp")) => {
                        reader.checks.transport_up = status;
                    }
                    ("ai_collector_feature_up", Some("context")) => reader.context_up = status,
                    ("ai_collector_feature_up", Some("quota")) => reader.quota_up = status,
                    _ => {}
                }
            }
            "ai_sessions_started_total" => {
                self.readers.entry(agent).or_default().sessions_started =
                    Some(crate::metrics::exact_count(n)?);
            }
            "ai_turns_total" => {
                self.readers.entry(agent).or_default().turns_completed =
                    Some(crate::metrics::exact_count(n)?);
            }
            "ai_active_time_seconds_total" => {
                let reader = self.readers.entry(agent).or_default();
                match label("type")? {
                    "user" => reader.active_user_seconds = Some(n),
                    "cli" => reader.active_cli_seconds = Some(n),
                    _ => return None,
                }
            }
            "ai_agent_build_info" if is_up(n) => {
                self.readers
                    .entry(agent)
                    .or_default()
                    .versions
                    .push(label("version")?.to_owned());
            }
            "ai_collector_last_success_timestamp_seconds" => {
                self.readers.entry(agent).or_default().last_success =
                    crate::metrics::exact_count(n);
            }
            "ai_collector_last_event_timestamp_seconds" => {
                self.readers.entry(agent).or_default().last_event = crate::metrics::exact_count(n);
            }
            "ai_recovered_tokens_total" => {
                self.readers.entry(agent).or_default().recovered = crate::metrics::exact_count(n);
            }
            "ai_collector_parse_errors_total" => {
                add(
                    &mut self.readers.entry(agent).or_default().parse_errors,
                    crate::metrics::exact_count(n)?,
                )?;
                self.gaps |= n > 0.;
            }
            "ai_collector_accounting_exclusions_total" => {
                // The bounded reason counters break down discrepancies. Do
                // not add them to that total or infer missing token volume.
                self.readers
                    .entry(agent)
                    .or_default()
                    .exclusions
                    .insert(label("reason")?.to_owned(), crate::metrics::exact_count(n)?);
                self.gaps |= n > 0.;
            }
            "ai_collector_accounting_discrepancies_total" => {
                self.readers.entry(agent).or_default().discrepancies =
                    Some(crate::metrics::exact_count(n)?);
                self.gaps |= n > 0.;
            }
            _ => {}
        }
        Some(())
    }

    fn encode(self) -> Option<String> {
        let Self {
            mut readers,
            quotas,
            tokens,
            provider_tokens,
            classified,
            unclassified,
            forecast_recorder_up,
            mut gaps,
        } = self;
        let readings: Vec<_> = quotas
            .into_iter()
            .map(|(slot, mut meter)| {
                meter.ambiguous |= meter.ratio.is_some() && meter.units.is_some();
                if meter.ambiguous {
                    gaps = true;
                    meter = Meter {
                        ambiguous: true,
                        ..Default::default()
                    };
                } else if meter.available == Some(true)
                    && meter.units.is_none()
                    && meter.ratio.is_none()
                {
                    // Separate callbacks can straddle expiry. A missing balance
                    // cannot support a fresh reading even if availability was 1.
                    meter.available = None;
                    meter.reset = None;
                    gaps = true;
                } else if meter.available != Some(true) {
                    meter.ratio = None;
                    meter.units = None;
                    meter.reset = None;
                }
                Reading { slot, meter }
            })
            .collect();
        let mut pending = readers.is_empty();
        for reader in readers.values_mut() {
            reader.native_up = reader.native_status();
            pending |= reader.pending();
            gaps |= [
                reader.up,
                reader.tokens_up,
                reader.native_up,
                reader.quota_up,
                reader.context_up,
            ]
            .contains(&Some(false));
        }
        let quality = if gaps {
            "partial"
        } else if pending {
            "unknown"
        } else {
            "readers_up"
        };
        let body = serde_json::json!({
            "scope":"process","observed_at":crate::now(),"quality":quality,
            "classified_tokens":classified,"unclassified_tokens":unclassified,
            "tokens":tokens,"provider_tokens":provider_tokens,"readers":readers,"meters":readings,
            "forecast_recorder_up":forecast_recorder_up,
        })
        .to_string();
        (body.len() <= 512 * 1024).then_some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prometheus::{GaugeVec, Opts};

    #[test]
    fn native_success_cannot_finish_a_pending_file_pass() {
        use crate::{metrics::Metrics, provider::Agent};
        use opentelemetry::metrics::MeterProvider;
        use opentelemetry_sdk::metrics::SdkMeterProvider;

        let registry = Registry::new();
        let exporter = opentelemetry_prometheus::exporter()
            .with_registry(registry.clone())
            .without_units()
            .without_target_info()
            .scope_info_enabled(false)
            .build()
            .unwrap();
        let provider = SdkMeterProvider::builder().with_reader(exporter).build();
        let metrics = Metrics::new(&provider.meter("trial"), None, None);
        let agent = Agent::Claude;
        metrics.enable_source(agent, true, false);
        metrics.feature(agent, "tokens", true);
        metrics.feature(agent, "native_otlp", true);
        let quality = || {
            serde_json::from_str::<serde_json::Value>(&snapshot(&registry).unwrap()).unwrap()["quality"].clone()
        };
        assert_eq!(quality(), "readers_up");
        // File registration precedes the first directory refresh and health check.
        metrics.enable_source(agent, true, true);
        metrics.scan(agent, 0, 0, 0, 0, &std::collections::BTreeMap::new());
        assert_eq!(quality(), "unknown");
        metrics.health(agent, false, true, 1, 0, true);
        assert_eq!(quality(), "partial");
        metrics.health(agent, true, true, 1, 1, true);
        assert_eq!(quality(), "readers_up");
        metrics.feature(agent, "tokens", false);
        assert_eq!(quality(), "partial");
    }

    #[test]
    fn failed_token_check_is_visible_even_if_the_file_is_readable() {
        let registry = Registry::new();
        let up = GaugeVec::new(Opts::new("ai_collector_up", "test"), &["agent"]).unwrap();
        up.with_label_values(&["claude"]).set(1.);
        let check = GaugeVec::new(
            Opts::new("ai_collector_feature_up", "test"),
            &["agent", "feature"],
        )
        .unwrap();
        check.with_label_values(&["claude", "tokens"]).set(0.);
        registry.register(Box::new(up)).unwrap();
        registry.register(Box::new(check)).unwrap();
        let result: serde_json::Value =
            serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
        assert_eq!(result["quality"], "partial");
        assert_eq!(result["readers"]["claude"]["up"], true);
        assert_eq!(result["readers"]["claude"]["tokens_up"], false);
    }

    #[test]
    fn dashboard_totals_must_remain_exact_across_series() {
        let registry = Registry::new();
        let counters = prometheus::CounterVec::new(
            Opts::new("ai_tokens_total", "test"),
            &["agent", "model", "type"],
        )
        .unwrap();
        registry.register(Box::new(counters.clone())).unwrap();
        counters
            .with_label_values(&["codex", "demo", "input"])
            .inc_by(9_007_199_254_740_990.);
        let output = counters.with_label_values(&["codex", "demo", "output"]);
        output.inc();
        let view: serde_json::Value = serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
        assert_eq!(view["classified_tokens"], 9_007_199_254_740_991_u64);

        // The two series are exact on their own, but their sum is no longer safe.
        output.inc();
        assert!(snapshot(&registry).is_none());
    }

    #[test]
    fn malformed_counts_fail_the_projection_instead_of_appearing_absent() {
        for name in [
            "ai_sessions_started_total",
            "ai_turns_total",
            "ai_collector_accounting_discrepancies_total",
        ] {
            let registry = Registry::new();
            let counter = prometheus::CounterVec::new(Opts::new(name, "test"), &["agent"]).unwrap();
            counter.with_label_values(&["codex"]).inc_by(0.5);
            registry.register(Box::new(counter)).unwrap();
            assert!(snapshot(&registry).is_none(), "{name}");
        }
    }

    #[test]
    fn standalone_quota_and_recorder_have_independent_health() {
        let registry = Registry::new();
        let feed = GaugeVec::new(
            Opts::new("ai_collector_feature_up", "test"),
            &["agent", "feature"],
        )
        .unwrap();
        let enabled = GaugeVec::new(
            Opts::new("ai_collector_feature_enabled", "test"),
            &["agent", "feature"],
        )
        .unwrap();
        enabled.with_label_values(&["opencode", "tokens"]).set(0.);
        registry.register(Box::new(enabled.clone())).unwrap();
        let recording = prometheus::Gauge::new("ai_forecast_recorder_up", "test").unwrap();
        registry.register(Box::new(feed.clone())).unwrap();
        registry.register(Box::new(recording.clone())).unwrap();
        for (up, writing, quality) in [
            (true, true, "readers_up"),
            (false, true, "partial"),
            (true, false, "partial"),
        ] {
            feed.with_label_values(&["opencode", "quota"])
                .set(f64::from(up));
            recording.set(f64::from(writing));
            let result: serde_json::Value =
                serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
            assert_eq!(result["quality"], quality);
            assert!(result["readers"]["opencode"]["up"].is_null());
            assert_eq!(result["readers"]["opencode"]["quota_up"], up);
            assert_eq!(result["forecast_recorder_up"], writing);
        }
        recording.set(1.);
        enabled.with_label_values(&["opencode", "tokens"]).set(1.);
        let result: serde_json::Value =
            serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
        assert_eq!(result["quality"], "unknown");
    }

    #[test]
    fn identical_slots_keep_separate_scopes_and_reject_ambiguous_balances() {
        let registry = Registry::new();
        let add_gauge = |name: &str| {
            let gauge = GaugeVec::new(
                Opts::new(name, "test"),
                &["agent", "scope", "bucket", "window"],
            )
            .unwrap();
            registry.register(Box::new(gauge.clone())).unwrap();
            gauge
        };
        let availability = add_gauge("ai_quota_available");
        let ratio = add_gauge("ai_quota_remaining_ratio");
        let units = add_gauge("ai_quota_remaining_units");
        for (scope, n) in [("a", 0.35), ("b", 0.), ("c", 0.5), ("d", 0.2)] {
            let labels = ["codex", scope, "primary", "weekly"];
            availability
                .with_label_values(&labels)
                .set(if scope == "c" { 0. } else { 1. });
            ratio.with_label_values(&labels).set(n);
            if scope == "d" {
                units.with_label_values(&labels).set(8.);
            }
        }
        availability
            .with_label_values(&["codex", "e", "primary", "weekly"])
            .set(1.);
        let result: serde_json::Value =
            serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
        let meters = result["meters"].as_array().unwrap();
        assert_eq!(meters.len(), 5);
        assert!(meters[4]["available"].is_null());
        assert_eq!(meters[0]["scope"], "a");
        assert_eq!(meters[0]["ratio"], 0.35);
        assert_eq!(meters[1]["scope"], "b");
        assert_eq!(meters[1]["ratio"], 0.0);
        assert_eq!(meters[2]["available"], false);
        assert!(meters[2]["ratio"].is_null());
        assert_eq!(meters[3]["ambiguous"], true);
        assert!(meters[3]["ratio"].is_null() && meters[3]["units"].is_null());
        assert_eq!(result["quality"], "partial");
    }
}
