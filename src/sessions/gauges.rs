//! Publish one coherent context per model, never a sum of concurrent limits.
use super::{Context, FILE, History};
use crate::{Result, now, reader};
use opentelemetry::{KeyValue, metrics::Meter};
use std::{
    collections::BTreeMap,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{Arc, Mutex},
};

type Models = BTreeMap<&'static str, Context>;
#[derive(Default)]
pub struct Gauges {
    values: Arc<Mutex<Models>>,
    stamp: Option<(u64, u64, i64, i64)>,
    latest: Vec<(u64, &'static str, Context)>,
}

impl Gauges {
    pub fn register(meter: &Meter) -> Self {
        let gauges = Self::default();
        let register = |name, unit, value: fn(Context) -> f64| {
            let state = gauges.values.clone();
            meter
                .f64_observable_gauge(name)
                .with_unit(unit)
                .with_callback(move |observer| {
                    if let Ok(contexts) = state.lock() {
                        for (&model, &context) in contexts.iter() {
                            observer.observe(
                                value(context),
                                &[
                                    KeyValue::new("agent", "claude"),
                                    KeyValue::new("model", model),
                                ],
                            );
                        }
                    }
                })
                .build();
        };
        register("ai_context_window_tokens", "{token}", |c| {
            f64::from(c.limit)
        });
        register("ai_context_used_tokens", "{token}", |c| f64::from(c.used));
        register("ai_context_remaining_tokens", "{token}", |c| {
            f64::from(c.limit - c.used)
        });
        register("ai_context_utilization_ratio", "1", |c| {
            f64::from(c.used) / f64::from(c.limit)
        });
        gauges
    }

    fn update(&mut self, dir: &Path, ttl: u64) -> Result<Models> {
        History::private(dir)?;
        let meta = reader::metadata(&dir.join(FILE))?;
        let stamp = (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec());
        if self.stamp != Some(stamp) {
            let history = History::load(dir)?;
            self.latest = history
                .latest
                .into_values()
                .filter_map(|s| Some((s.at, s.reading.model.name(), s.reading.context?)))
                .collect();
            self.stamp = Some(stamp);
        }
        let mut busiest = Models::new();
        let time = now();
        for &(at, model, candidate) in &self.latest {
            if time.checked_sub(at).is_some_and(|age| age < ttl) {
                let current = busiest.entry(model).or_insert(candidate);
                if candidate.busier(*current) {
                    *current = candidate;
                }
            }
        }
        Ok(busiest)
    }

    pub fn poll(&mut self, dir: &Path, ttl: u64) -> bool {
        let values = self.update(dir, ttl);
        let healthy = values.is_ok();
        if let Ok(mut published) = self.values.lock() {
            *published = values.unwrap_or_default();
        }
        healthy
    }
}
