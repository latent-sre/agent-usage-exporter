//! Only the adapter sees raw rows. Stable keys and approved values cross this boundary.
use crate::tokens::{Baseline, ClaudeUsage, Tokens, Totals};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Codex,
    Agy,
    #[value(skip)] // Only --opencode-db, never a file alias or watch root.
    Opencode,
    #[value(skip)] // Explicit native OTLP mapping only.
    Gemini,
}
impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Opencode => "opencode",
            Self::Gemini => "gemini",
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
    Fable52,
    Opus55,
    Sonnet55,
    Haiku55,
    Astra62,
    Astra63,
    Sol62,
    Terra61,
    Gemini4HydrogenHigh,
    Gemini4NeonHigh,
    Gemini4NeonMedium,
    Gemini4NeonXhigh,
    Gemini4CarbonMedium,
    Flash25,
    Pro25,
    Pro3Preview,
    Flash3Preview,
    Pro31Preview,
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
            Some("claude-fable-5-2") => Self::Fable52,
            Some("claude-opus-5-5") => Self::Opus55,
            Some("claude-sonnet-5-5") => Self::Sonnet55,
            Some("claude-haiku-5-5") => Self::Haiku55,
            Some("gpt-6.2-astra") => Self::Astra62,
            Some("gpt-6.3-astra") => Self::Astra63,
            Some("gpt-6.2-sol") => Self::Sol62,
            Some("gpt-6.1-terra") => Self::Terra61,
            Some("gemini-4-hydrogen-high") => Self::Gemini4HydrogenHigh,
            Some("gemini-4-neon-high") => Self::Gemini4NeonHigh,
            Some("gemini-4-neon-medium") => Self::Gemini4NeonMedium,
            Some("gemini-4-neon-xhigh") => Self::Gemini4NeonXhigh,
            Some("gemini-4-carbon-medium") => Self::Gemini4CarbonMedium,
            Some("gemini-2.5-flash") => Self::Flash25,
            Some("gemini-2.5-pro") => Self::Pro25,
            Some("gemini-3-pro-preview") => Self::Pro3Preview,
            Some("gemini-3-flash-preview") => Self::Flash3Preview,
            Some("gemini-3.1-pro-preview") => Self::Pro31Preview,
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
            Self::Fable52 => "claude-fable-5-2",
            Self::Opus55 => "claude-opus-5-5",
            Self::Sonnet55 => "claude-sonnet-5-5",
            Self::Haiku55 => "claude-haiku-5-5",
            Self::Astra62 => "gpt-6.2-astra",
            Self::Astra63 => "gpt-6.3-astra",
            Self::Sol62 => "gpt-6.2-sol",
            Self::Terra61 => "gpt-6.1-terra",
            Self::Gemini4HydrogenHigh => "gemini-4-hydrogen-high",
            Self::Gemini4NeonHigh => "gemini-4-neon-high",
            Self::Gemini4NeonMedium => "gemini-4-neon-medium",
            Self::Gemini4NeonXhigh => "gemini-4-neon-xhigh",
            Self::Gemini4CarbonMedium => "gemini-4-carbon-medium",
            Self::Flash25 => "gemini-2.5-flash",
            Self::Pro25 => "gemini-2.5-pro",
            Self::Pro3Preview => "gemini-3-pro-preview",
            Self::Flash3Preview => "gemini-3-flash-preview",
            Self::Pro31Preview => "gemini-3.1-pro-preview",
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<Service>,
    model: Model,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model_at: Option<(i64, u32)>,
    pub session: Option<Key>,
    pub previous: Option<Baseline>,
    // Proven zero origin for a root or a verified first-generation spawn.
    // Header and first usage are read in separate transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root_started: Option<(i64, u32)>,
    // A new history file may start before a different file's last sample.
    // Keep that session checkpoint intact while following the older file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frontier: Option<Baseline>,
    fork: bool,
    #[serde(default)]
    child_after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subagent_start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copied: Option<CopiedPrefix>,
    #[serde(default)]
    pub version: Option<String>,
}
// Materialized Codex subagents carry a second, inherited session header.
// Keep the expected parent keyed across read batches, never its raw ID.
#[derive(Clone, Copy, Serialize, Deserialize)]
enum CopiedPrefix {
    AwaitingParent(Key),
    Confirmed,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Workload {
    Fork,
    Sidechain,
    Interactive,
    Headless,
}

/// Recorded route only. Never persist an arbitrary endpoint or custom name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Openai,
    Openrouter,
    Anthropic,
    Google,
    Opencode,
    Unknown,
}
impl Service {
    // Missing metadata can be filled in. Explicit incompatible evidence is sticky.
    pub fn merge(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (None, p) | (p, None) => p,
            (a, b) if a == b => a,
            _ => Some(Self::Unknown),
        }
    }

    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("openai") => Self::Openai,
            Some("openrouter") => Self::Openrouter,
            Some("anthropic") => Self::Anthropic,
            Some("google") => Self::Google,
            Some("opencode") => Self::Opencode,
            _ => Self::Unknown,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Openrouter => "openrouter",
            Self::Anthropic => "anthropic",
            Self::Google => "google",
            Self::Opencode => "opencode",
            Self::Unknown => "unknown",
        }
    }
}

pub struct Usage {
    pub provider: Option<Service>,
    pub interval_start: Option<i64>,
    pub workload: Option<Workload>,
    pub id: Key,
    pub model: Model,
    pub tokens: Tokens,
    pub time: Option<i64>,
    pub span: Option<Box<crate::tokens::Span>>,
}
pub enum Failure {
    Invalid,
    Excluded(Exclusion),
}

/// Only these fixed, non-identifying values cross the adapter boundary.
/// Quota failures, schema errors and exact repeats have their own counters.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exclusion {
    ConflictingEvidence,
    CounterRegression,
    InvalidTotal,
    OutOfOrder,
    FutureTimestamp,
    AmbiguousInheritance,
    SessionMismatch,
    MissingIdentity,
    UnsuccessfulResult,
}

impl Exclusion {
    pub fn label(self) -> &'static str {
        match self {
            Self::ConflictingEvidence => "conflicting_evidence",
            Self::CounterRegression => "counter_regression",
            Self::InvalidTotal => "invalid_total",
            Self::OutOfOrder => "out_of_order",
            Self::FutureTimestamp => "future_timestamp",
            Self::AmbiguousInheritance => "ambiguous_inheritance",
            Self::SessionMismatch => "session_mismatch",
            Self::MissingIdentity => "missing_identity",
            Self::UnsuccessfulResult => "unsuccessful_result",
        }
    }
}

pub enum Record {
    Ignore,
    SessionStart {
        time: Option<i64>,
        version: Option<String>,
        start: Option<Key>,
    },
    Turn {
        time: Option<i64>,
        id: Key,
    },
    Baseline,
    Repeat,
    Usage(Usage),
}

#[derive(Deserialize)]
struct Claude {
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "requestId")]
    request: Option<String>,
    message: Message,
}
#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: ClaudeUsage,
}
#[derive(Deserialize)]
struct Agy {
    step_index: u64,
    source: String,
    status: String,
    model: Option<String>,
    input_tokens: Option<u32>,
    cache_read_tokens: Option<u32>,
    output_tokens: u32,
}
#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Kind {
    r#type: String,
}

// A bounded prefix can prove a non-header without decoding the content body.
fn oversized_header(prefix: &[u8]) -> Option<(Header, &[u8])> {
    const PAYLOAD: &[u8] = br#""payload""#;
    let end = prefix.windows(PAYLOAD.len()).position(|w| w == PAYLOAD)?;
    let mut header = prefix[..end].trim_ascii_end().strip_suffix(b",")?.to_vec();
    header.push(b'}');
    let payload = prefix[end + PAYLOAD.len()..]
        .trim_ascii_start()
        .strip_prefix(b":")?;
    Some((decode(&header).ok()?, payload.trim_ascii_start()))
}

impl Context {
    pub fn oversized_content(&mut self, agent: Agent, line: &[u8]) -> bool {
        if agent != Agent::Codex {
            return false;
        }
        let prefix = &line[..line.len().min(512)];
        // Invalidate ownership before committing a partial skip. The type can
        // even follow the entire oversized payload, beyond our read budget.
        let Some((header, payload)) =
            oversized_header(prefix).filter(|(header, _)| header.kind != "session_meta")
        else {
            self.fork = true;
            self.cancel_pending_root();
            return false;
        };
        match header.kind.as_str() {
            "response_item" => payload.starts_with(br#"{"type":""#),
            "event_msg" => payload.starts_with(br#"{"type":"item_completed","#),
            _ => false,
        }
    }
}

fn identity(s: Option<&str>) -> Option<&[u8]> {
    s.filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .map(str::as_bytes)
}
fn decode<'a, T: Deserialize<'a>>(row: &'a [u8]) -> Result<T, Failure> {
    serde_json::from_slice(row).map_err(|_| Failure::Invalid)
}

pub fn observed(row: &[u8]) -> Option<OffsetDateTime> {
    let header: Header = decode(row).ok()?;
    OffsetDateTime::parse(&header.timestamp.or(header.created_at)?, &Rfc3339).ok()
}

#[derive(Deserialize)]
struct CodexEvent {
    ordinal: Option<u64>,
    payload: CodexPayload,
}
#[derive(Deserialize)]
struct HistoryBase {
    thread_id: String,
    end_ordinal_exclusive: u64,
}
#[derive(Deserialize)]
struct CodexPayload {
    session_id: Option<String>,
    parent_thread_id: Option<serde::de::IgnoredAny>,
    subagent_history_start_ordinal: Option<u64>,
    attached_thread: Option<bool>,
    model_provider: Option<serde_json::Value>,
    history_mode: Option<String>,
    history_base: Option<HistoryBase>,
    forked_from_ordinal_exclusive: Option<u64>,
    id: Option<String>,
    forked_from_id: Option<String>,
    model: Option<String>,
    r#type: Option<String>,
    info: Option<CodexInfo>,
    cli_version: Option<String>,
    turn_id: Option<String>,
    rate_limits: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
struct CodexInfo {
    total_token_usage: Totals,
}
impl CodexPayload {
    fn child_after(&self, id: &[u8], ordinal: Option<u64>) -> Option<u64> {
        // A paginated child starts at the exact exclusive ordinal of
        // its referenced prefix. Reverts can point to a different base.
        match (
            self.history_mode.as_deref(),
            self.forked_from_id.as_deref(),
            self.history_base.as_ref(),
            self.forked_from_ordinal_exclusive,
        ) {
            (Some("paginated"), Some(parent), Some(base), Some(end))
                if identity(Some(parent)).is_some_and(|v| v != id)
                    && base.thread_id == parent
                    && base.end_ordinal_exclusive == end
                    && ordinal == Some(end) =>
            {
                Some(end)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    Current,
    Earlier,
    AtFrontier,
}

impl Context {
    // A fork header occupies the cutoff ordinal. A subagent's first own
    // record is at its boundary, so that boundary is inclusive.
    pub fn owns_record(&self, ordinal: Option<u64>) -> bool {
        !self.fork
            && !matches!(self.copied, Some(CopiedPrefix::AwaitingParent(_)))
            && self
                .child_after
                .is_none_or(|end| ordinal.is_some_and(|n| n > end))
            && self
                .subagent_start
                .is_none_or(|start| ordinal.is_some_and(|n| n >= start))
    }

    pub fn cancel_pending_root(&mut self) {
        self.root_started = None;
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "The checkpoint moves directly into the context on both branches"
    )]
    pub fn resume_history(&mut self, latest: Baseline) {
        if self.previous.is_none() || self.frontier.is_some() {
            self.frontier = Some(latest);
        } else {
            self.previous = Some(latest);
        }
    }

    pub fn history_checkpoint(&self) -> Option<Baseline> {
        self.frontier.or(self.previous)
    }

    pub fn parse(
        &mut self,
        agent: Agent,
        secret: &Key,
        scope: Option<&Key>,
        row: &[u8],
        live_cutoff: Option<i64>,
    ) -> Result<Record, Failure> {
        if agent == Agent::Agy && scope.is_none() {
            return headless(secret, row);
        }
        // A malformed envelope (e.g. a numeric timestamp) can hide a
        // repeated session header before we can even inspect its kind.
        let header: Header = decode(row).inspect_err(|_| {
            self.cancel_pending_root();
            if agent == Agent::Codex
                && !decode::<Kind>(row).is_ok_and(|h| h.r#type != "session_meta")
            {
                self.fork = true;
            }
        })?;
        let session_header = agent == Agent::Codex && header.kind == "session_meta";
        if session_header && !matches!(self.copied, Some(CopiedPrefix::AwaitingParent(_))) {
            self.cancel_pending_root();
        }
        let observed = header
            .timestamp
            .or(header.created_at)
            .map(|s| OffsetDateTime::parse(&s, &Rfc3339))
            .transpose()
            .map_err(|_| {
                self.fork |= session_header;
                Failure::Invalid
            })?;
        let time = observed.map(time::OffsetDateTime::unix_timestamp);
        let usage = match (agent, header.kind.as_str()) {
            (Agent::Claude, "assistant") => {
                let c: Claude = decode(row)?;
                let request = identity(c.request.as_deref())
                    .ok_or(Failure::Excluded(Exclusion::MissingIdentity))?;
                let message = identity(c.message.id.as_deref())
                    .ok_or(Failure::Excluded(Exclusion::MissingIdentity))?;
                Usage {
                    provider: None,
                    span: None,
                    interval_start: None,
                    workload: c.sidechain.filter(|v| *v).map(|_| Workload::Sidechain),
                    id: key(secret, &[b"claude", request, message]),
                    model: Model::parse(c.message.model.as_deref()),
                    tokens: c.message.usage.into(),
                    time,
                }
            }
            (Agent::Agy, "PLANNER_RESPONSE") => {
                let a: Agy = decode(row)?;
                if a.source != "MODEL" || a.status != "DONE" {
                    return Ok(Record::Ignore);
                }
                Usage {
                    provider: None,
                    span: None,
                    interval_start: None,
                    workload: Some(Workload::Interactive),
                    id: key(
                        secret,
                        &[
                            b"agy",
                            scope.ok_or(Failure::Invalid)?,
                            &a.step_index.to_le_bytes(),
                        ],
                    ),
                    model: Model::parse(a.model.as_deref()),
                    tokens: Tokens {
                        input: a.input_tokens.map(u64::from),
                        cache_read: a.cache_read_tokens.map(u64::from),
                        output_inclusive: Some(a.output_tokens.into()),
                        ..Tokens::default()
                    },
                    time,
                }
            }
            (Agent::Codex, "session_meta" | "turn_context" | "event_msg") => {
                // An invalid replacement header cannot leave the old session
                // eligible to claim its successor's usage or quota.
                return self
                    .codex(secret, row, &header.kind, observed, live_cutoff)
                    .inspect_err(|_| self.fork |= session_header);
            }
            _ => return Ok(Record::Ignore),
        };
        Ok(Record::Usage(usage))
    }

    fn codex_session(&self) -> Result<Key, Failure> {
        self.session
            .ok_or(Failure::Excluded(Exclusion::MissingIdentity))
    }

    fn codex(
        &mut self,
        secret: &Key,
        row: &[u8],
        kind: &str,
        observed: Option<OffsetDateTime>,
        live_cutoff: Option<i64>,
    ) -> Result<Record, Failure> {
        let time = observed.map(time::OffsetDateTime::unix_timestamp);
        let CodexEvent {
            payload: p,
            ordinal,
        } = decode::<CodexEvent>(row)?;
        if kind == "event_msg"
            && p.r#type.as_deref() == Some("token_count")
            && p.info.is_none()
            && p.rate_limits.is_some()
        {
            return Ok(Record::Ignore);
        }
        if kind != "session_meta" && !self.owns_record(ordinal) {
            // A verified prefix is known parent context. It cannot update
            // the child's model, turn, quota or token baseline.
            if !self.fork
                && matches!(self.copied, Some(CopiedPrefix::Confirmed))
                && ordinal
                    .zip(self.subagent_start)
                    .is_some_and(|(n, start)| n > 1 && n < start)
            {
                return Ok(Record::Ignore);
            }
            return Err(Failure::Excluded(Exclusion::AmbiguousInheritance));
        }
        match kind {
            "session_meta" => return self.start_session(secret, row, observed, ordinal, p),
            "turn_context" => {
                if let Some(t) = observed {
                    let at = (t.unix_timestamp(), t.nanosecond());
                    // The model can arrive before the first token snapshot
                    // repairs an out-of-bounds checkpoint from an older build.
                    let future = |(s, _): (i64, u32)| live_cutoff.is_some_and(|limit| s > limit);
                    let stale = |last| !future(last) && at < last;
                    if future(at) {
                        return Err(Failure::Excluded(Exclusion::FutureTimestamp));
                    }
                    if self.model_at.is_some_and(stale)
                        || self.root_started.is_some_and(stale)
                        || self.previous.and_then(|b| b.timestamp()).is_some_and(stale)
                    {
                        return Err(Failure::Excluded(Exclusion::OutOfOrder));
                    }
                    self.model_at = Some(at);
                }
                self.model = Model::parse(p.model.as_deref());
                return Ok(Record::Ignore);
            }
            _ if matches!(p.r#type.as_deref(), Some("task_complete" | "turn_complete")) => {
                let session = self.codex_session()?;
                let turn = identity(p.turn_id.as_deref())
                    .ok_or(Failure::Excluded(Exclusion::MissingIdentity))?;
                return Ok(Record::Turn {
                    time,
                    id: key(secret, &[b"turn", &session, turn]),
                });
            }
            _ if p.r#type.as_deref() != Some("token_count") => return Ok(Record::Ignore),
            _ => {}
        }
        self.codex_usage(secret, row, ordinal, observed, live_cutoff, p.info)
    }

    fn start_session(
        &mut self,
        secret: &Key,
        row: &[u8],
        observed: Option<OffsetDateTime>,
        ordinal: Option<u64>,
        p: CodexPayload,
    ) -> Result<Record, Failure> {
        let time = observed.map(OffsetDateTime::unix_timestamp);
        let id = identity(p.id.as_deref()).ok_or(Failure::Excluded(Exclusion::MissingIdentity))?;
        let session = key(secret, &[b"codex", id]);
        // Any part of a fork declaration requires a verified boundary,
        // including when the parent identifier itself is missing.
        let fork_evidence = p.forked_from_id.is_some()
            || p.forked_from_ordinal_exclusive.is_some()
            || p.history_base.is_some()
            || p.attached_thread.unwrap_or(false);
        let root = ordinal == Some(0)
            && p.history_mode.as_deref() == Some("paginated")
            && p.session_id.as_deref() == p.id.as_deref()
            && !fork_evidence
            && p.subagent_history_start_ordinal.is_none()
            && p.parent_thread_id.is_none();
        if let Some(CopiedPrefix::AwaitingParent(expected)) = self.copied
            && !self.fork
            && ordinal == Some(1)
            && expected == session
            && p.session_id.as_deref() == p.id.as_deref()
            && p.history_mode.as_deref() == Some("paginated")
            && !fork_evidence
            && p.parent_thread_id.is_none()
            && p.subagent_history_start_ordinal.is_none()
        {
            self.copied = Some(CopiedPrefix::Confirmed);
            return Ok(Record::Ignore);
        }
        if self.copied.is_some() || self.session.is_some() && self.session != Some(session) {
            self.fork = true;
            return Err(Failure::Excluded(Exclusion::SessionMismatch));
        }
        // A thread spawn is distinct from a referenced fork. An
        // attached thread, history base, or fork cutoff cannot use
        // this proof. Check the independent spawn source as well.
        let parent_id = identity(p.session_id.as_deref());
        let spawn = ordinal == Some(0)
            && p.history_mode.as_deref() == Some("paginated")
            && !p.attached_thread.unwrap_or(false)
            && p.history_base.is_none()
            && p.forked_from_ordinal_exclusive.is_none()
            && p.parent_thread_id.is_some()
            && parent_id.is_some_and(|root_id| root_id != id && spawn_matches(row, root_id));
        let copied = if spawn
            && p.subagent_history_start_ordinal.is_some_and(|n| n > 1)
            && p.forked_from_id == p.session_id
        {
            parent_id.map(|parent| CopiedPrefix::AwaitingParent(key(secret, &[b"codex", parent])))
        } else {
            None
        };
        let fresh = root
            || copied.is_some()
            || (spawn && !fork_evidence && p.subagent_history_start_ordinal.is_none());
        let child_after = p.child_after(id, ordinal);
        let provider = p.model_provider.map(|v| Service::parse(v.as_str()));
        let unresolved = fork_evidence && child_after.is_none() && copied.is_none();
        if self.session != Some(session) {
            *self = Self {
                session: Some(session),
                copied,
                provider,
                root_started: observed
                    .filter(|_| fresh)
                    .map(|t| (t.unix_timestamp(), t.nanosecond())),
                child_after,
                subagent_start: p.subagent_history_start_ordinal,
                fork: unresolved,
                ..Self::default()
            };
            self.version = p.cli_version.filter(|value| valid_version(value));
            return Ok(Record::SessionStart {
                time,
                version: self.version.clone(),
                start: (!fork_evidence).then(|| key(secret, &[b"session-start", &session])),
            });
        }
        self.provider = Service::merge(self.provider, provider);
        self.fork |= unresolved
            || self.child_after != child_after
            || self.subagent_start != p.subagent_history_start_ordinal;
        Ok(Record::Ignore)
    }

    fn check_live_time(
        &mut self,
        time: Option<i64>,
        live_cutoff: Option<i64>,
    ) -> Result<(), Failure> {
        if let Some(limit) = live_cutoff {
            // Apply the live time bound before even a baseline or repeat
            // mutates the durable session watermark.
            if time.is_some_and(|t| t > limit) {
                return Err(Failure::Excluded(Exclusion::FutureTimestamp));
            }
            // A prior build could persist a future watermark. Treat the
            // first trustworthy snapshot as a fresh baseline in that case.
            if self
                .previous
                .and_then(|b| b.timestamp())
                .is_some_and(|t| t.0 > limit)
            {
                self.previous = None;
            }
        }
        Ok(())
    }

    fn join(&self, total: Totals, observed: Option<OffsetDateTime>, has_baseline: bool) -> Join {
        let Some(latest) = self.frontier else {
            return Join::Current;
        };
        let position = total.position_against(latest.last);
        let before = position.is_some_and(std::cmp::Ordering::is_lt)
            && match (observed, latest.timestamp()) {
                (Some(t), Some(last)) => (t.unix_timestamp(), t.nanosecond()) <= last,
                (None, None) => true,
                _ => false,
            };
        // An exact join may be the only proof of usage up to a
        // baseline-only tail. Let the ledger check for prior credit.
        // A different breakdown at the same endpoint is evidence
        // for comparison, never a replacement for the shared baseline.
        if has_baseline && position == Some(std::cmp::Ordering::Equal) {
            Join::AtFrontier
        } else if before {
            Join::Earlier
        } else {
            Join::Current
        }
    }

    fn codex_usage(
        &mut self,
        secret: &Key,
        row: &[u8],
        ordinal: Option<u64>,
        observed: Option<OffsetDateTime>,
        live_cutoff: Option<i64>,
        info: Option<CodexInfo>,
    ) -> Result<Record, Failure> {
        let time = observed.map(OffsetDateTime::unix_timestamp);
        let session = self.codex_session()?;
        let root = self.root_started.take();
        let total = info.ok_or(Failure::Invalid)?.total_token_usage;
        total.validate()?;
        self.check_live_time(time, live_cutoff)?;
        // Stage the join on a copy. No invalid sample may evict the file
        // checkpoint or replace the shared session checkpoint.
        let mut base = self.previous;
        if base.is_none()
            && let Some(start) = root
            && ordinal.is_some_and(|n| n > 0)
            && observed.is_some_and(|t| (t.unix_timestamp(), t.nanosecond()) >= start)
            && matches_first_response(row, total)
        {
            base = total.root_baseline(start);
        }
        let join = self.join(total, observed, base.is_some());
        if join == Join::Current {
            base = self.frontier.or(base);
        }
        let Some(mut old) = base else {
            self.previous = Some(Baseline::new(total, observed));
            return Ok(Record::Baseline);
        };
        if old.last == total {
            old.repeat(observed);
            if join == Join::Current {
                self.frontier = None;
            }
            self.previous = Some(old);
            return Ok(Record::Repeat);
        }
        // Live collection never stores historical interval coordinates.
        let mut span = if live_cutoff.is_none() {
            total.span(old.last, session).map(Box::new)
        } else {
            None
        };
        if join != Join::Current {
            let guard = span
                .as_mut()
                .ok_or(Failure::Excluded(Exclusion::InvalidTotal))?;
            if !total.supports_recovery(old.last, guard.basis) {
                return Err(Failure::Excluded(Exclusion::InvalidTotal));
            }
            guard.recovered = true;
        }
        let interval_start = old.observed;
        let tokens = old.advance(total, observed)?;
        if join == Join::AtFrontier
            && let Some(mut latest) = self.frontier.take()
        {
            if total == latest.last {
                latest.repeat(observed);
            }
            old = latest;
        } else if join == Join::Current {
            self.frontier = None;
        }
        self.previous = Some(old);
        if tokens.classified().iter().all(|(_, n)| n.unwrap_or(0) == 0)
            && tokens.reported.unwrap_or(0) == 0
        {
            // One unchanged field cannot prove a zero increment. Require
            // a comparable total, a known zero endpoint, or both measured
            // parents when the cumulative total is absent.
            if live_cutoff.is_none()
                && tokens.reported.is_none()
                && match total.initial_total() {
                    Some(n) => n != 0,
                    None => !tokens.has_codex_parents(),
                }
            {
                return Ok(Record::Baseline);
            }
            return Ok(Record::Ignore);
        }
        Ok(Record::Usage(Usage {
            provider: self.provider,
            span,
            interval_start,
            workload: (self.child_after.is_some() || self.copied.is_some())
                .then_some(Workload::Fork),
            id: total.identity(secret, &session),
            model: self.model,
            tokens,
            time,
        }))
    }
}

// Parse only the narrow thread-spawn form on candidate headers. Other
// Codex sources can be strings or unrelated tagged objects.
fn spawn_matches(row: &[u8], parent: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Event {
        payload: Meta,
    }
    #[derive(Deserialize)]
    struct Meta {
        parent_thread_id: String,
        source: Source,
    }
    #[derive(Deserialize)]
    struct Source {
        subagent: Subagent,
    }
    #[derive(Deserialize)]
    struct Subagent {
        thread_spawn: Spawn,
    }
    #[derive(Deserialize)]
    struct Spawn {
        parent_thread_id: String,
    }
    decode::<Event>(row).is_ok_and(|e| {
        let meta = e.payload;
        meta.parent_thread_id.as_bytes() == parent
            && meta.source.subagent.thread_spawn.parent_thread_id == meta.parent_thread_id
    })
}

// Only inspect last usage for a candidate root or independent child. A malformed or missing
// optional comparison must not invalidate an otherwise usable running total.
fn matches_first_response(row: &[u8], total: Totals) -> bool {
    #[derive(Deserialize)]
    struct Event {
        payload: Payload,
    }
    #[derive(Deserialize)]
    struct Payload {
        info: Info,
    }
    #[derive(Deserialize)]
    struct Info {
        last_token_usage: Totals,
    }
    decode::<Event>(row).is_ok_and(|e| e.payload.info.last_token_usage == total)
}

pub fn valid_version(value: &str) -> bool {
    value.split('.').count() == 3
        && value
            .split('.')
            .all(|n| !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit()))
}

// Checkpoints are partial. Only a final successful envelope can contribute.
// Without a run identifier a resumed conversation cannot be disambiguated.
fn headless(secret: &Key, row: &[u8]) -> Result<Record, Failure> {
    #[derive(Deserialize)]
    struct Envelope {
        event: Option<String>,
        result: Option<Final>,
    }
    #[derive(Deserialize)]
    struct Final {
        status: String,
        conversation_id: String,
        usage: Counts,
    }
    #[derive(Deserialize)]
    #[expect(
        clippy::struct_field_names,
        reason = "Keep the upstream usage counters verbatim for deserialization"
    )]
    struct Counts {
        input_tokens: u32,
        output_tokens: u32,
        total_tokens: u32,
        cache_read_tokens: Option<u32>,
        thinking_tokens: Option<u32>,
    }
    let envelope: Envelope = decode(row)?;
    let result = match envelope.event.as_deref() {
        Some("init" | "step_update") => return Ok(Record::Ignore),
        Some("result") => envelope.result.ok_or(Failure::Invalid)?,
        None if envelope.result.is_none() => decode(row)?,
        _ => return Err(Failure::Invalid),
    };
    if result.status != "SUCCESS" {
        return Err(Failure::Excluded(Exclusion::UnsuccessfulResult));
    }
    let conversation = identity(Some(&result.conversation_id))
        .ok_or(Failure::Excluded(Exclusion::MissingIdentity))?;
    let u = result.usage;
    // The CLI excludes cache reads from both input and total. Thinking
    // is already part of output, even when the breakdown is absent.
    if u.input_tokens.checked_add(u.output_tokens) != Some(u.total_tokens)
        || u.thinking_tokens.is_some_and(|n| n > u.output_tokens)
    {
        return Err(Failure::Excluded(Exclusion::InvalidTotal));
    }
    Ok(Record::Usage(Usage {
        provider: None,
        span: None,
        interval_start: None,
        workload: Some(Workload::Headless),
        id: key(secret, &[b"agy-result", conversation]),
        model: Model::Unknown,
        time: None,
        tokens: Tokens {
            input: Some(u.input_tokens.into()),
            cache_read: u.cache_read_tokens.map(u64::from),
            output: u.thinking_tokens.map(|n| u64::from(u.output_tokens - n)),
            reasoning: u.thinking_tokens.map(u64::from),
            output_inclusive: u
                .thinking_tokens
                .is_none()
                .then_some(u.output_tokens.into()),
            reported: Some(u.total_tokens.into()),
            unclassified: Some(0),
            ..Tokens::default()
        },
    }))
}
