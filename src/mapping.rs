//! Positive lists at the protocol boundary. Never let a sender choose an agent.
use crate::{
    provider::{Agent, Key, Model, key},
    tokens::Tokens,
};
use opentelemetry_proto::tonic::{
    common::v1::{KeyValue, any_value::Value::StringValue},
    metrics::v1::{
        AggregationTemporality, HistogramDataPoint, NumberDataPoint, number_data_point::Value,
    },
};
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Default, PartialEq, clap::ValueEnum, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Mapping {
    #[default]
    Claude,
    /// Claude tokens plus provider-reported active seconds.
    ClaudeActivity,
    Codex,
    GenaiClaude,
    GenaiCodex,
    GenaiAgy,
    Gemini,
}

/// Bound retained state to at most 129 bucket counts per native stream.
const MAX_HISTOGRAM_BOUNDS: usize = 128;

#[derive(PartialEq, Eq)]
struct Distribution {
    bounds_digest: Key,
    count: u64,
    buckets: Box<[u64]>,
}

impl Distribution {
    fn new(bounds: &[f64], buckets: Vec<u64>, count: u64) -> Option<Self> {
        if bounds.len() > MAX_HISTOGRAM_BOUNDS
            || bounds.iter().any(|b| !b.is_finite())
            || bounds.windows(2).any(|b| b[0] >= b[1])
        {
            return None;
        }
        // OTLP also permits a histogram with just the population and sum.
        if buckets.is_empty() {
            if !bounds.is_empty() {
                return None;
            }
        } else if buckets.len() != bounds.len() + 1
            || buckets.iter().copied().try_fold(0_u64, u64::checked_add)? != count
        {
            return None;
        }
        let mut digest = blake3::Hasher::new();
        for bound in bounds {
            digest.update(&bound.to_le_bytes());
        }
        Some(Self {
            bounds_digest: *digest.finalize().as_bytes(),
            count,
            buckets: buckets.into_boxed_slice(),
        })
    }

    fn extends(&self, previous: &Self, token_delta: u64) -> bool {
        // Observations cannot move between buckets. Zero-token observations
        // can raise the count, but the sum cannot rise without a new observation.
        self.bounds_digest == previous.bounds_digest
            && self.buckets.len() == previous.buckets.len()
            && (self.count > previous.count || self.count == previous.count && token_delta == 0)
            && self
                .buckets
                .iter()
                .zip(&previous.buckets)
                .all(|(new, old)| new >= old)
    }
}

#[derive(PartialEq, Eq)]
pub struct Interval {
    pub start: u64,
    pub end: u64,
    pub value: u64,
    pub temporality: AggregationTemporality,
    distribution: Option<Distribution>,
}

impl Interval {
    /// Compare two points with the same cumulative start.
    pub fn cumulative_delta(&self, previous: &Self) -> Option<u64> {
        let delta = self.value.checked_sub(previous.value)?;
        match (&previous.distribution, &self.distribution) {
            (None, None) => Some(delta),
            (Some(old), Some(new)) => new.extends(old, delta).then_some(delta),
            _ => None,
        }
    }
}

pub struct Observation {
    pub id: Key,
    pub interval: Interval,
    pub model: Model,
    pub kind: Kind,
}
pub enum Kind {
    Active(&'static str),
    Claude(&'static str),
    Input,
    Output,
    Reported,
    Candidate,
    Thought,
    ToolInput,
    Subtotal(&'static str),
}
impl Kind {
    pub fn tokens(&self, n: u64) -> Tokens {
        let mut t = Tokens::default();
        match self {
            Self::Claude(k) => {
                if let Some(field) = t.claude_field(k) {
                    *field = Some(n);
                }
            }
            Self::Input => t.input_inclusive = Some(n),
            Self::Output => t.output_inclusive = Some(n),
            Self::Candidate => t.output = Some(n),
            Self::Thought => t.reasoning = Some(n),
            Self::ToolInput => t.tool_input = Some(n),
            Self::Reported => t.reported = Some(n),
            Self::Active(_) | Self::Subtotal(_) => {}
        }
        t
    }
}
fn fields<'a, const N: usize>(
    attrs: &'a [KeyValue],
    keys: [&str; N],
) -> Option<[Option<&'a str>; N]> {
    if attrs.len() > 32 {
        return None;
    }
    let mut values = [None; N];
    for attr in attrs {
        let Some(i) = keys.iter().position(|k| *k == attr.key) else {
            continue;
        };
        let StringValue(s) = attr.value.as_ref()?.value.as_ref()? else {
            return None;
        };
        if s.trim().is_empty() || s.len() > 256 || values[i].replace(s.as_str()).is_some() {
            return None;
        }
    }
    Some(values)
}
fn stream<const N: usize>(secret: &Key, name: &str, fields: [Option<&str>; N]) -> Key {
    let tags = key(secret, &fields.map(|s| s.unwrap_or("").as_bytes()));
    key(secret, &[name.as_bytes(), &tags])
}

fn genai_kind(name: &str) -> Option<Kind> {
    match name.strip_prefix("gen_ai.client.inference.usage.")? {
        "input_tokens" => Some(Kind::Input),
        "output_tokens" => Some(Kind::Output),
        "cache_read.input_tokens" => Some(Kind::Subtotal("cache_read")),
        "cache_write.input_tokens" => Some(Kind::Subtotal("cache_write")),
        "reasoning.output_tokens" => Some(Kind::Subtotal("reasoning")),
        _ => None,
    }
}

pub const ACTIVE_TIME: &str = "claude_code.active_time.total";

fn active(
    secret: &Key,
    point: &NumberDataPoint,
    unit: &str,
    temporality: AggregationTemporality,
) -> Option<Observation> {
    if unit != "s" {
        return None;
    }
    let tags = fields(&point.attributes, ["session.id", "type"])?;
    tags[0]?;
    let kind = match tags[1]? {
        "user" => "user",
        "cli" => "cli",
        _ => return None,
    };
    // Preserve fractional seconds through the existing integer interval checks.
    let duration = match point.value? {
        Value::AsInt(s) => std::time::Duration::from_secs(s.try_into().ok()?),
        Value::AsDouble(s) => std::time::Duration::try_from_secs_f64(s).ok()?,
    };
    Some(Observation {
        id: stream(secret, ACTIVE_TIME, tags),
        model: Model::Unknown,
        kind: Kind::Active(kind),
        interval: Interval {
            start: point.start_time_unix_nano,
            end: point.time_unix_nano,
            temporality,
            value: duration.as_nanos().try_into().ok()?,
            distribution: None,
        },
    })
}

impl Mapping {
    pub fn recognizes(self, name: &str) -> bool {
        match self {
            Self::Gemini => name == "gemini_cli.token.usage",
            Self::Claude => name == "claude_code.token.usage",
            Self::ClaudeActivity => name == ACTIVE_TIME || Self::Claude.recognizes(name),
            Self::Codex => name == "codex.turn.token_usage",
            Self::GenaiClaude | Self::GenaiCodex | Self::GenaiAgy => genai_kind(name).is_some(),
        }
    }

    pub fn agent(self) -> Agent {
        match self {
            Self::Claude | Self::GenaiClaude | Self::ClaudeActivity => Agent::Claude,
            Self::Codex | Self::GenaiCodex => Agent::Codex,
            Self::GenaiAgy => Agent::Agy,
            Self::Gemini => Agent::Gemini,
        }
    }

    pub fn sum(
        self,
        secret: &Key,
        name: &str,
        unit: &str,
        p: &NumberDataPoint,
        temporality: AggregationTemporality,
    ) -> Option<Observation> {
        if p.flags != 0 {
            return None;
        }
        if self == Self::ClaudeActivity {
            return if name == ACTIVE_TIME {
                active(secret, p, unit, temporality)
            } else {
                Self::Claude.sum(secret, name, unit, p, temporality)
            };
        }
        let value = match p.value? {
            Value::AsInt(v) => u64::try_from(v).ok()?,
            Value::AsDouble(v) => crate::metrics::exact_count(v)?,
        };
        let interval = Interval {
            start: p.start_time_unix_nano,
            end: p.time_unix_nano,
            value,
            temporality,
            distribution: None,
        };
        let (id, model, kind) = match self {
            Self::Gemini if self.recognizes(name) && unit.is_empty() => {
                let tags = fields(
                    &p.attributes,
                    ["session.id", "installation.id", "model", "type"],
                )?;
                tags[0]?;
                tags[2]?;
                // Gemini's prompt count includes the cache. Tool-use prompts,
                // thoughts and candidate output are separate quantities.
                let kind = match tags[3]? {
                    "input" => Kind::Input,
                    "cache" => Kind::Subtotal("cache_read"),
                    "output" => Kind::Candidate,
                    "thought" => Kind::Thought,
                    "tool" => Kind::ToolInput,
                    _ => return None,
                };
                (stream(secret, name, tags), tags[2], kind)
            }
            Self::Claude if self.recognizes(name) && unit == "tokens" => {
                let tags = fields(
                    &p.attributes,
                    ["session.id", "model", "type", "query_source", "effort"],
                )?;
                tags[0]?;
                let kind = ["input", "output", "cacheRead", "cacheCreation"]
                    .into_iter()
                    .find(|k| Some(*k) == tags[2])?;
                (stream(secret, name, tags), tags[1], Kind::Claude(kind))
            }
            Self::GenaiClaude | Self::GenaiCodex | Self::GenaiAgy if unit == "{token}" => {
                let tags = fields(
                    &p.attributes,
                    [
                        "gen_ai.response.model",
                        "gen_ai.request.model",
                        "gen_ai.operation.name",
                        "gen_ai.provider.name",
                    ],
                )?;
                let kind = genai_kind(name)?;
                (stream(secret, name, tags), tags[0].or(tags[1]), kind)
            }
            _ => return None,
        };
        Some(Observation {
            id,
            interval,
            model: Model::parse(model),
            kind,
        })
    }

    pub fn histogram(
        self,
        secret: &Key,
        name: &str,
        unit: &str,
        p: HistogramDataPoint,
        temporality: AggregationTemporality,
    ) -> Option<Observation> {
        if self != Self::Codex || !self.recognizes(name) || !unit.is_empty() || p.flags != 0 {
            return None;
        }
        let value = crate::metrics::exact_count(p.sum?)?;
        // An explicit empty cumulative baseline lets us count the first turn.
        if p.count == 0 && (value != 0 || temporality != AggregationTemporality::Cumulative) {
            return None;
        }
        let tags = fields(
            &p.attributes,
            [
                "model",
                "token_type",
                "tmp_mem_enabled",
                "auth_mode",
                "session_source",
                "originator",
                "service_name",
                "app.version",
            ],
        )?;
        let kind = match tags[1]? {
            "total" => Kind::Reported,
            "input" => Kind::Input,
            "output" => Kind::Output,
            "cached_input" => Kind::Subtotal("cache_read"),
            "cache_write_input" => Kind::Subtotal("cache_write"),
            "reasoning_output" => Kind::Subtotal("reasoning"),
            _ => return None,
        };
        let interval = Interval {
            start: p.start_time_unix_nano,
            end: p.time_unix_nano,
            value,
            temporality,
            distribution: Some(Distribution::new(
                &p.explicit_bounds,
                p.bucket_counts,
                p.count,
            )?),
        };
        Some(Observation {
            id: stream(secret, name, tags),
            interval,
            model: Model::parse(tags[0]),
            kind,
        })
    }
}
