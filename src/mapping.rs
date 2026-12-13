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
    Codex,
    GenaiClaude,
    GenaiCodex,
    GenaiAgy,
}
#[derive(Clone, Copy, PartialEq)]
pub struct Interval {
    pub start: u64,
    pub end: u64,
    pub value: u64,
    pub temporality: AggregationTemporality,
    pub distribution: Option<(Key, u64)>,
}
pub struct Observation {
    pub id: Key,
    pub interval: Interval,
    pub model: Model,
    pub kind: Kind,
}
pub enum Kind {
    Claude(&'static str),
    Input,
    Output,
    Reported,
    Subtotal(&'static str),
}
impl Kind {
    pub fn tokens(&self, n: u64) -> Tokens {
        let mut t = Tokens::default();
        match self {
            Self::Claude(k) => {
                if let Some(field) = t.claude_field(k) {
                    *field = Some(n)
                }
            }
            Self::Input => t.input_inclusive = Some(n),
            Self::Output => t.output_inclusive = Some(n),
            Self::Reported => t.reported = Some(n),
            Self::Subtotal(_) => {}
        }
        t
    }
}
fn integer(v: f64) -> Option<u64> {
    // Beyond this range a double cannot distinguish adjacent token totals.
    (v >= 0. && v < (1_u64 << 53) as f64 && v.fract() == 0.).then_some(v as u64)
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

impl Mapping {
    pub fn recognizes(self, name: &str) -> bool {
        match self {
            Self::Claude => name == "claude_code.token.usage",
            Self::Codex => name == "codex.turn.token_usage",
            Self::GenaiClaude | Self::GenaiCodex | Self::GenaiAgy => genai_kind(name).is_some(),
        }
    }

    pub fn agent(self) -> Agent {
        match self {
            Self::Claude | Self::GenaiClaude => Agent::Claude,
            Self::Codex | Self::GenaiCodex => Agent::Codex,
            Self::GenaiAgy => Agent::Agy,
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
        let value = match p.value? {
            Value::AsInt(v) => u64::try_from(v).ok()?,
            Value::AsDouble(v) => integer(v)?,
        };
        let interval = Interval {
            start: p.start_time_unix_nano,
            end: p.time_unix_nano,
            value,
            temporality,
            distribution: None,
        };
        let (id, model, kind) = match self {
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
        p: &HistogramDataPoint,
        temporality: AggregationTemporality,
    ) -> Option<Observation> {
        if self != Self::Codex
            || !self.recognizes(name)
            || !unit.is_empty()
            || p.flags != 0
            || p.count == 0
            || p.explicit_bounds.len() > 128
            || p.explicit_bounds.iter().any(|b| !b.is_finite())
            || p.explicit_bounds.windows(2).any(|b| b[0] >= b[1])
            || !(p.bucket_counts.is_empty() && p.explicit_bounds.is_empty()
                || p.bucket_counts.len() == p.explicit_bounds.len() + 1
                    && p.bucket_counts
                        .iter()
                        .copied()
                        .try_fold(0_u64, u64::checked_add)
                        == Some(p.count))
        {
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
        let mut bounds = blake3::Hasher::new();
        for b in &p.explicit_bounds {
            bounds.update(&b.to_le_bytes());
        }
        let interval = Interval {
            start: p.start_time_unix_nano,
            end: p.time_unix_nano,
            value: integer(p.sum?)?,
            temporality,
            distribution: Some((*bounds.finalize().as_bytes(), p.count)),
        };
        Some(Observation {
            id: stream(secret, name, tags),
            interval,
            model: Model::parse(tags[0]),
            kind,
        })
    }
}
