//! Only the adapter sees raw rows. Stable keys and approved values cross this boundary.
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Agy,
}
impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum Model {
    Demo,
    Sonnet,
    Opus,
    Gpt5,
    Gpt54,
    Flash,
    #[default]
    Unknown,
}
impl Model {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("demo") => Self::Demo,
            Some("claude-sonnet-4-6") => Self::Sonnet,
            Some("claude-opus-4-6") => Self::Opus,
            Some("gpt-5") => Self::Gpt5,
            Some("gpt-5.4") => Self::Gpt54,
            Some("gemini-3-flash") => Self::Flash,
            _ => Self::Unknown,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Demo => "demo",
            Self::Sonnet => "claude-sonnet-4-6",
            Self::Opus => "claude-opus-4-6",
            Self::Gpt5 => "gpt-5",
            Self::Gpt54 => "gpt-5.4",
            Self::Flash => "gemini-3-flash",
            Self::Unknown => "unknown",
        }
    }
}

pub type Key = [u8; 32];
pub fn key(secret: &Key, parts: &[&[u8]]) -> Key {
    let mut h = blake3::Hasher::new_keyed(secret);
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
    }
    *h.finalize().as_bytes()
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Context {
    model: Model,
    pub session: Option<Key>,
    pub previous: Option<Totals>,
    fork: bool,
}
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
pub struct Totals {
    output_tokens: u64,
    reasoning_output_tokens: Option<u64>,
}
pub struct Usage {
    pub id: Key,
    pub model: Model,
    pub output: u64,
    pub reasoning: Option<u64>,
    pub inclusive: bool,
    pub time: Option<i64>,
}
pub enum Record {
    Ignore,
    SessionStart,
    Invalid,
    Ambiguous,
    Repeat,
    Usage(Usage),
}

#[derive(Deserialize)]
struct Claude {
    #[serde(rename = "requestId")]
    request: Option<String>,
    message: Message,
}
#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Totals,
}
#[derive(Deserialize)]
struct Agy {
    step_index: u64,
    source: String,
    status: String,
    model: Option<String>,
    output_tokens: u64,
}
#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    created_at: Option<String>,
}

fn identity(s: Option<&str>) -> Option<&[u8]> {
    s.filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .map(str::as_bytes)
}
fn decode<'a, T: Deserialize<'a>>(row: &'a [u8]) -> Result<T, Record> {
    serde_json::from_slice(row).map_err(|_| Record::Invalid)
}

impl Context {
    pub fn parse(&mut self, agent: Agent, secret: &Key, scope: &Key, row: &[u8]) -> Record {
        self.read(agent, secret, scope, row).unwrap_or_else(|r| r)
    }
    fn read(
        &mut self,
        agent: Agent,
        secret: &Key,
        scope: &Key,
        row: &[u8],
    ) -> Result<Record, Record> {
        let header: Header = decode(row)?;
        let time = header
            .timestamp
            .or(header.created_at)
            .map(|s| OffsetDateTime::parse(&s, &Rfc3339).map(|t| t.unix_timestamp()))
            .transpose()
            .map_err(|_| Record::Invalid)?;
        let usage = match (agent, header.kind.as_str()) {
            (Agent::Claude, "assistant") => {
                let c: Claude = decode(row)?;
                let request = identity(c.request.as_deref()).ok_or(Record::Ambiguous)?;
                let message = identity(c.message.id.as_deref()).ok_or(Record::Ambiguous)?;
                Usage {
                    id: key(secret, &[b"claude", request, message]),
                    model: Model::parse(c.message.model.as_deref()),
                    output: c.message.usage.output_tokens,
                    reasoning: None,
                    inclusive: false,
                    time,
                }
            }
            (Agent::Agy, "PLANNER_RESPONSE") => {
                let a: Agy = decode(row)?;
                if a.source != "MODEL" || a.status != "DONE" {
                    return Ok(Record::Ignore);
                }
                Usage {
                    id: key(secret, &[b"agy", scope, &a.step_index.to_le_bytes()]),
                    model: Model::parse(a.model.as_deref()),
                    output: a.output_tokens,
                    reasoning: None,
                    inclusive: true,
                    time,
                }
            }
            (Agent::Codex, "session_meta" | "turn_context" | "event_msg") => {
                return self.codex(secret, row, &header.kind, time);
            }
            _ => return Ok(Record::Ignore),
        };
        if usage.output > u32::MAX.into() {
            return Err(Record::Invalid);
        }
        Ok(Record::Usage(usage))
    }

    fn codex(
        &mut self,
        secret: &Key,
        row: &[u8],
        kind: &str,
        time: Option<i64>,
    ) -> Result<Record, Record> {
        #[derive(Deserialize)]
        struct Event {
            payload: Payload,
        }
        #[derive(Deserialize)]
        struct Payload {
            id: Option<String>,
            forked_from_id: Option<String>,
            model: Option<String>,
            r#type: Option<String>,
            info: Option<Info>,
        }
        #[derive(Deserialize)]
        struct Info {
            total_token_usage: Totals,
        }
        let p = decode::<Event>(row)?.payload;
        match kind {
            "session_meta" => {
                let id = identity(p.id.as_deref()).ok_or(Record::Ambiguous)?;
                let session = key(secret, &[b"codex", id]);
                if self.session.is_some() && self.session != Some(session) {
                    self.fork = true;
                    return Err(Record::Ambiguous);
                }
                if self.session != Some(session) {
                    *self = Self {
                        session: Some(session),
                        fork: p.forked_from_id.is_some(),
                        ..Self::default()
                    };
                    return Ok(Record::SessionStart);
                }
                self.fork |= p.forked_from_id.is_some();
                return Ok(Record::Ignore);
            }
            "turn_context" => {
                self.model = Model::parse(p.model.as_deref());
                return Ok(Record::Ignore);
            }
            _ if p.r#type.as_deref() != Some("token_count") => return Ok(Record::Ignore),
            _ => {}
        }
        let session = self.session.ok_or(Record::Ambiguous)?;
        if self.fork {
            return Err(Record::Ambiguous);
        }
        let total = p.info.ok_or(Record::Invalid)?.total_token_usage;
        if total
            .reasoning_output_tokens
            .is_some_and(|n| n > total.output_tokens)
        {
            return Err(Record::Ambiguous);
        }
        let Some(old) = self.previous else {
            self.previous = Some(total);
            return Ok(Record::Ignore);
        };
        if old == total {
            return Ok(Record::Repeat);
        }
        // A falling total could be an old snapshot. Lowering the high-water mark would
        // turn its replay into fresh consumption. Require a new session instead.
        let delta = total
            .output_tokens
            .checked_sub(old.output_tokens)
            .filter(|d| *d > 0 && *d <= u32::MAX.into())
            .ok_or(Record::Ambiguous)?;
        let reasoning = match (old.reasoning_output_tokens, total.reasoning_output_tokens) {
            (Some(a), Some(b)) => Some(
                b.checked_sub(a)
                    .filter(|n| *n <= delta)
                    .ok_or(Record::Ambiguous)?,
            ),
            _ => None,
        };
        self.previous = Some(total);
        Ok(Record::Usage(Usage {
            id: key(secret, &[&session, &total.output_tokens.to_le_bytes()]),
            model: self.model,
            output: delta - reasoning.unwrap_or(0),
            inclusive: reasoning.is_none(),
            reasoning,
            time,
        }))
    }
}
