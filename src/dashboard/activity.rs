//! Project the same registry as /metrics. Join quota values on their full
//! identity and omit ambiguous values rather than picking a matching series.
use prometheus::{Registry, proto::MetricType};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
struct Reader {
    up: Option<bool>,
    native_up: Option<bool>,
    quota_up: Option<bool>,
    #[serde(skip)]
    tokens_enabled: Option<bool>,
    #[serde(skip)]
    native_enabled: bool,
    #[serde(skip)]
    tokens_up: Option<bool>,
    parse_errors: Option<u64>,
    discrepancies: Option<u64>,
    sessions_started: Option<u64>,
    turns_completed: Option<u64>,
    versions: Vec<String>,
    last_success: Option<u64>,
    last_event: Option<u64>,
    recovered: Option<u64>,
}

impl Reader {
    fn checked(&self) -> bool {
        if self.native_enabled {
            return self.native_up.is_some();
        }
        self.up.is_some() || (self.tokens_enabled == Some(false) && self.quota_up.is_some())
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

fn integer(n: f64) -> Option<u64> {
    // JavaScript cannot render a larger count exactly.
    (n.fract() == 0. && (0.0..=9_007_199_254_740_991.).contains(&n)).then_some(n as u64)
}

fn add(sum: &mut Option<u64>, n: u64) -> Option<()> {
    let total = sum.unwrap_or(0).checked_add(n)?;
    *sum = Some(integer(total as f64)?);
    Some(())
}

pub(super) fn snapshot(registry: &Registry) -> Option<String> {
    let families = registry.gather();
    let mut readers = BTreeMap::<_, Reader>::new();
    let mut quotas = BTreeMap::<_, Meter>::new();
    let mut tokens = Vec::new();
    let mut provider_tokens = Vec::new();
    let mut forecast_recorder_up = None;
    let mut classified = None;
    let mut unclassified = None;
    let mut gaps = false;
    for family in &families {
        for m in family.get_metric() {
            let label = |name: &str| {
                m.get_label()
                    .iter()
                    .find(|l| l.name() == name)
                    .map(|l| l.value())
            };
            let n = match family.get_field_type() {
                MetricType::COUNTER => m.get_counter().get_value(),
                MetricType::GAUGE => m.get_gauge().get_value(),
                _ => continue,
            };
            // Recorder health is per profile, without an agent label.
            if family.name() == "ai_forecast_recorder_up" {
                forecast_recorder_up = Some(n == 1.);
                gaps |= n == 0.;
                continue;
            }
            let Some(agent) = label("agent") else {
                continue;
            };
            match family.name() {
                name @ ("ai_tokens_total" | "ai_provider_tokens_total") => {
                    let value = integer(n)?;
                    let entry = Tokens {
                        agent,
                        model: label("model")?,
                        kind: label("type")?,
                        value,
                    };
                    if name == "ai_tokens_total" {
                        add(&mut classified, value)?;
                        tokens.push(entry);
                    } else {
                        // Provider points are a subset of the main series.
                        provider_tokens.push(Route {
                            provider: label("provider")?,
                            tokens: entry,
                        });
                    }
                }
                "ai_unclassified_tokens_total" => add(&mut unclassified, integer(n)?)?,
                "ai_collector_up" => readers.entry(agent).or_default().up = Some(n == 1.),
                "ai_collector_feature_enabled" => {
                    let reader = readers.entry(agent).or_default();
                    match label("feature") {
                        Some("tokens") => reader.tokens_enabled = Some(n == 1.),
                        Some("native_otlp") => reader.native_enabled = n == 1.,
                        _ => {}
                    }
                }
                "ai_collector_feature_up" => {
                    let reader = readers.entry(agent).or_default();
                    match label("feature") {
                        Some("tokens") => reader.tokens_up = Some(n == 1.),
                        Some("native_otlp") => reader.native_up = Some(n == 1.),
                        Some("quota") => reader.quota_up = Some(n == 1.),
                        _ => {}
                    }
                }
                "ai_sessions_started_total" => {
                    readers.entry(agent).or_default().sessions_started = integer(n)
                }
                "ai_turns_total" => readers.entry(agent).or_default().turns_completed = integer(n),
                "ai_agent_build_info" if n == 1. => {
                    readers
                        .entry(agent)
                        .or_default()
                        .versions
                        .push(label("version")?.to_owned());
                }
                "ai_collector_last_success_timestamp_seconds" => {
                    readers.entry(agent).or_default().last_success = integer(n)
                }
                "ai_collector_last_event_timestamp_seconds" => {
                    readers.entry(agent).or_default().last_event = integer(n)
                }
                "ai_recovered_tokens_total" => {
                    readers.entry(agent).or_default().recovered = integer(n)
                }
                "ai_collector_parse_errors_total" => {
                    add(
                        &mut readers.entry(agent).or_default().parse_errors,
                        integer(n)?,
                    )?;
                    gaps |= n > 0.;
                }
                "ai_collector_accounting_discrepancies_total" => {
                    readers.entry(agent).or_default().discrepancies = Some(integer(n)?);
                    gaps |= n > 0.;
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
                    let meter = quotas.entry(slot).or_default();
                    meter.ambiguous |= match name {
                        "ai_quota_available" => meter.available.replace(n == 1.).is_some(),
                        "ai_quota_remaining_ratio" => meter.ratio.replace(n).is_some(),
                        "ai_quota_remaining_units" => meter.units.replace(n).is_some(),
                        "ai_quota_last_observation_timestamp_seconds" => {
                            meter.observed_at.replace(integer(n)?).is_some()
                        }
                        _ => meter.reset.replace(integer(n)?).is_some(),
                    };
                }
                _ => {}
            }
        }
    }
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
    // A native writer can coexist with a file reader and a quota feed.
    // Require both native checks before claiming success. Either can fail.
    for reader in readers.values_mut() {
        if reader.native_enabled {
            reader.native_up = match (reader.native_up, reader.tokens_up) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            };
        }
        gaps |= [reader.up, reader.native_up, reader.quota_up].contains(&Some(false));
    }
    let quality = if gaps {
        "partial"
    } else if readers.is_empty() || readers.values().any(|r| !r.checked()) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use prometheus::{GaugeVec, Opts};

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
            (1., 1., "readers_up"),
            (0., 1., "partial"),
            (1., 0., "partial"),
        ] {
            feed.with_label_values(&["opencode", "quota"]).set(up);
            recording.set(writing);
            let result: serde_json::Value =
                serde_json::from_str(&snapshot(&registry).unwrap()).unwrap();
            assert_eq!(result["quality"], quality);
            assert!(result["readers"]["opencode"]["up"].is_null());
            assert_eq!(result["readers"]["opencode"]["quota_up"], up == 1.);
            assert_eq!(result["forecast_recorder_up"], writing == 1.);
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
