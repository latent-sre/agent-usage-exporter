//! Publish one coherent context per model, never a sum of concurrent limits.
use super::{Context, FILE, History};
use crate::{Result, now, reader};
use opentelemetry::KeyValue;
use opentelemetry_proto::{
    tonic::metrics::v1::{Gauge, Metric, NumberDataPoint, metric::Data, number_data_point::Value},
    transform::common::tonic::Attributes,
};
use prometheus::{
    GaugeVec, Opts, Registry,
    core::{Collector, Desc},
    proto::MetricFamily,
};
use std::{
    collections::BTreeMap,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

type Models = BTreeMap<&'static str, Context>;
#[derive(Default)]
pub struct Gauges {
    pub values: Published,
    stamp: Option<(u64, u64, i64, i64)>,
    latest: Vec<(u64, &'static str, Context)>,
}

// One lock per collection. Four SDK observable callbacks could each see a
// different session when a discovery pass overlaps a scrape or export.
#[derive(Clone, Default)]
pub struct Published(Arc<Mutex<Models>>);

struct Series {
    name: &'static str,
    unit: &'static str,
    value: fn(Context) -> f64,
}

const SERIES: [Series; 4] = [
    Series {
        name: "ai_context_window_tokens",
        unit: "{token}",
        value: |c| f64::from(c.limit),
    },
    Series {
        name: "ai_context_used_tokens",
        unit: "{token}",
        value: |c| f64::from(c.used),
    },
    Series {
        name: "ai_context_remaining_tokens",
        unit: "{token}",
        value: |c| f64::from(c.limit - c.used),
    },
    Series {
        name: "ai_context_utilization_ratio",
        unit: "1",
        value: |c| f64::from(c.used) / f64::from(c.limit),
    },
];

struct Scrape {
    values: Published,
    gauges: Vec<GaugeVec>,
}

impl Collector for Scrape {
    fn desc(&self) -> Vec<&Desc> {
        self.gauges.iter().flat_map(Collector::desc).collect()
    }

    fn collect(&self) -> Vec<MetricFamily> {
        let Ok(values) = self.values.0.lock() else {
            return Vec::new();
        };
        if values.is_empty() {
            return Vec::new();
        }
        let mut families = Vec::with_capacity(SERIES.len());
        for (gauge, series) in self.gauges.iter().zip(&SERIES) {
            gauge.reset();
            for (&model, &context) in values.iter() {
                let Ok(point) = gauge.get_metric_with_label_values(&["claude", model]) else {
                    return Vec::new();
                };
                point.set((series.value)(context));
            }
            families.extend(gauge.collect());
        }
        families
    }
}

impl Published {
    pub fn append(&self, metrics: &mut Vec<Metric>) {
        let Ok(values) = self.0.lock() else { return };
        if values.is_empty() {
            return;
        }
        let Some(time_unix_nano) = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|t| u64::try_from(t.as_nanos()).ok())
        else {
            return;
        };
        for series in &SERIES {
            let data_points = values
                .iter()
                .map(|(&model, &context)| NumberDataPoint {
                    attributes: Attributes::from([
                        KeyValue::new("agent", "claude"),
                        KeyValue::new("model", model),
                    ])
                    .0,
                    time_unix_nano,
                    value: Some(Value::AsDouble((series.value)(context))),
                    ..Default::default()
                })
                .collect();
            metrics.push(Metric {
                name: series.name.into(),
                unit: series.unit.into(),
                data: Some(Data::Gauge(Gauge { data_points })),
                ..Default::default()
            });
        }
    }
}

impl Gauges {
    pub fn configure(
        registry: &Registry,
        directory: Option<PathBuf>,
    ) -> Result<Option<(PathBuf, Self)>> {
        directory
            .map(|dir| Self::register(registry).map(|g| (dir, g)))
            .transpose()
    }

    fn register(registry: &Registry) -> Result<Self> {
        let contexts = Self::default();
        let gauges = SERIES
            .iter()
            .map(|s| GaugeVec::new(Opts::new(s.name, s.name), &["agent", "model"]))
            .collect::<prometheus::Result<_>>()?;
        registry.register(Box::new(Scrape {
            values: contexts.values.clone(),
            gauges,
        }))?;
        Ok(contexts)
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
        let Ok(mut published) = self.values.0.lock() else {
            return false;
        };
        *published = values.unwrap_or_default();
        healthy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(sample: &BTreeMap<&str, f64>) {
        if sample.is_empty() {
            return;
        }
        assert_eq!(sample.len(), 4);
        let limit = sample["ai_context_window_tokens"];
        let used = sample["ai_context_used_tokens"];
        assert!(matches!((limit, used), (100.0, 65.0) | (200.0, 80.0)));
        assert_eq!(used + sample["ai_context_remaining_tokens"], limit);
        assert!((sample["ai_context_utilization_ratio"] - used / limit).abs() < f64::EPSILON);
    }

    #[test]
    fn a_collection_never_mixes_sessions_or_partially_expires() {
        let registry = Registry::new();
        let gauges = Gauges::register(&registry).unwrap();
        let context = |used, limit| Models::from([("demo", Context { used, limit })]);
        let states = [context(65, 100), context(80, 200), Models::new()];
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for next in states.iter().cycle().take(10_000) {
                    *gauges.values.0.lock().unwrap() = next.clone();
                    std::thread::yield_now();
                }
            });
            for _ in 0..1000 {
                let families = registry.gather();
                check(
                    &families
                        .iter()
                        .map(|f| (f.name(), f.get_metric()[0].get_gauge().get_value()))
                        .collect(),
                );
                let mut metrics = Vec::new();
                gauges.values.append(&mut metrics);
                check(
                    &metrics
                        .iter()
                        .map(|m| {
                            let Some(Data::Gauge(gauge)) = &m.data else {
                                panic!()
                            };
                            let Some(Value::AsDouble(value)) = gauge.data_points[0].value else {
                                panic!()
                            };
                            (m.name.as_str(), value)
                        })
                        .collect(),
                );
            }
        });
        assert_eq!(registry.gather().len(), 4);
        gauges.values.0.lock().unwrap().clear();
        assert_eq!(registry.gather(), Vec::<MetricFamily>::new());
        let mut metrics = Vec::new();
        gauges.values.append(&mut metrics);
        assert_eq!(metrics, Vec::<Metric>::new());
    }
}
