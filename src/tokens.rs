//! Token contributions for one observation. None is unknown, including on
//! either side of a running-total delta. Zero is a real measurement.
mod constraints;
use crate::provider::{Exclusion, Failure, Key, key};
pub(crate) use constraints::CounterFloor;
use constraints::Remainders;
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    pub input: Option<u64>,
    pub input_inclusive: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub output: Option<u64>,
    pub output_inclusive: Option<u64>,
    pub reasoning: Option<u64>,
    // Gemini tool-use prompts are live OTLP points only. Historical
    // payloads and their fingerprints retain the existing wire format.
    #[serde(skip)]
    pub tool_input: Option<u64>,
    pub reported: Option<u64>,
    pub unclassified: Option<u64>,
}

impl Tokens {
    pub fn has_codex_parents(&self) -> bool {
        (self.input_inclusive.is_some() || (self.input.is_some() && self.cache_read.is_some()))
            && (self.output_inclusive.is_some()
                || (self.output.is_some() && self.reasoning.is_some()))
    }

    pub fn classified(&self) -> [(&'static str, Option<u64>); 8] {
        [
            ("input", self.input),
            ("input_inclusive", self.input_inclusive),
            ("cache_read", self.cache_read),
            ("cache_write", self.cache_write),
            ("output", self.output),
            ("output_inclusive", self.output_inclusive),
            ("reasoning", self.reasoning),
            ("tool_input", self.tool_input),
        ]
    }

    // Count each class once, including any verified residual. A provider's
    // reported total may cover only a subset of the classes.
    pub fn accounted(&self) -> u64 {
        self.classified()
            .into_iter()
            .filter_map(|(_, n)| n)
            .chain(self.unclassified)
            .sum()
    }

    pub fn evidence(&self, secret: &Key, model: &str) -> Key {
        // Preserve existing fingerprints for output-only observations. A new
        // breakdown of an old request is a conflict, never additional credit.
        let output = self
            .output
            .or(self.output_inclusive)
            .unwrap_or(u64::MAX)
            .to_le_bytes();
        let reasoning = self.reasoning.unwrap_or(u64::MAX).to_le_bytes();
        let inclusive = [u8::from(self.output_inclusive.is_some())];
        let extra = [
            self.input,
            self.input_inclusive,
            self.cache_read,
            self.cache_write,
            self.reported,
            self.unclassified,
        ];
        if extra.iter().all(Option::is_none) {
            return key(secret, &[model.as_bytes(), &output, &reasoning, &inclusive]);
        }
        let fields = extra.map(|n| n.unwrap_or(u64::MAX).to_le_bytes());
        key(
            secret,
            &[
                model.as_bytes(),
                &output,
                &reasoning,
                &inclusive,
                fields.as_flattened(),
            ],
        )
    }

    pub fn claude_field(&mut self, kind: &str) -> Option<&mut Option<u64>> {
        match kind {
            "input" => Some(&mut self.input),
            "output" => Some(&mut self.output),
            "cacheRead" => Some(&mut self.cache_read),
            "cacheCreation" => Some(&mut self.cache_write),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[expect(
    clippy::struct_field_names,
    reason = "Keep the provider and checkpoint token field names verbatim"
)]
pub struct ClaudeUsage {
    input_tokens: Option<u32>,
    cache_read_input_tokens: Option<u32>,
    cache_creation_input_tokens: Option<u32>,
    output_tokens: u32,
}

impl From<ClaudeUsage> for Tokens {
    fn from(value: ClaudeUsage) -> Self {
        // The cache creation subtotal already covers both TTLs.
        Self {
            input: value.input_tokens.map(u64::from),
            cache_read: value.cache_read_input_tokens.map(u64::from),
            cache_write: value.cache_creation_input_tokens.map(u64::from),
            output: Some(value.output_tokens.into()),
            ..Self::default()
        }
    }
}

// Field names also match the original two-field SQLite checkpoint.
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq)]
#[expect(
    clippy::struct_field_names,
    reason = "Keep the provider and checkpoint token field names verbatim"
)]
pub struct Totals {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

// The last snapshot defines which fields can be subtracted. A separate high
// water mark prevents a missing field from permitting a later regression.
// Flattening the snapshot keeps old output-only checkpoints readable.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Baseline {
    #[serde(default)]
    pub observed: Option<i64>,
    // Legacy checkpoints only stored Unix seconds.
    #[serde(default)]
    nanos: u32,
    // An undated observation breaks interval attribution but must not
    // allow a subsequent dated copy to move backwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_dated: Option<(i64, u32)>,
    #[serde(flatten)]
    pub last: Totals,
    #[serde(default)]
    high: Totals,
    #[serde(default, skip_serializing_if = "Remainders::is_empty")]
    remainders: Remainders,
}

impl Baseline {
    pub fn new(last: Totals, time: Option<time::OffsetDateTime>) -> Self {
        Self {
            last,
            high: last,
            remainders: Remainders::default(),
            observed: time.map(time::OffsetDateTime::unix_timestamp),
            nanos: time.map_or(0, time::OffsetDateTime::nanosecond),
            last_dated: None,
        }
    }

    pub fn timestamp(&self) -> Option<(i64, u32)> {
        self.observed.map(|s| (s, self.nanos)).or(self.last_dated)
    }

    pub fn repeat(&mut self, time: Option<time::OffsetDateTime>) {
        let Some(t) = time else {
            // An undated repeat breaks attribution just like an increment.
            self.last_dated = self.timestamp();
            self.observed = None;
            self.nanos = 0;
            return;
        };
        if Some((t.unix_timestamp(), t.nanosecond())) > self.timestamp() {
            self.observed = Some(t.unix_timestamp());
            self.nanos = t.nanosecond();
            self.last_dated = None;
        }
    }

    pub fn advance(
        &mut self,
        next: Totals,
        time: Option<time::OffsetDateTime>,
    ) -> Result<Tokens, Failure> {
        // Reject stale copies before they can change the breakdown.
        if time
            .zip(self.timestamp())
            .is_some_and(|(new, old)| (new.unix_timestamp(), new.nanosecond()) < old)
        {
            return Err(Failure::Excluded(Exclusion::OutOfOrder));
        }
        let increment = next.difference(self.last)?;
        let mut remainders = self.remainders;
        // The first snapshot and older checkpoints can still need their
        // last observation folded into the retained bounds.
        let prior = remainders.constrain(self.last, self.high)?;
        let high = prior.advance_floor(self.last, next, &increment)?;
        let high = remainders.constrain(next, high)?;
        let tokens = increment.classify(next.cache_write_input_tokens)?;
        *self = Self {
            high,
            remainders,
            last_dated: if time.is_none() {
                self.timestamp()
            } else {
                None
            },
            ..Self::new(next, time)
        };
        Ok(tokens)
    }
}

fn delta(old: Option<u64>, new: Option<u64>) -> Result<Option<u64>, Failure> {
    old.zip(new)
        .map(|(a, b)| {
            let n = b
                .checked_sub(a)
                .ok_or(Failure::Excluded(Exclusion::CounterRegression))?;
            u32::try_from(n)
                .map(u64::from)
                .map_err(|_| Failure::Excluded(Exclusion::InvalidTotal))
        })
        .transpose()
}

// Only differences between adjacent readings can earn credit. Totals and
// validation floors share the same field names but are never classifiable.
struct Increment(Totals);

enum Breakdown {
    Missing,
    Inclusive(u64),
    Split { remainder: u64, part: u64 },
}

impl Breakdown {
    fn new(whole: Option<u64>, part: Option<u64>) -> Result<Self, Failure> {
        match (whole, part) {
            (None, _) => Ok(Self::Missing),
            (Some(n), None) => Ok(Self::Inclusive(n)),
            (Some(n), Some(part)) => Ok(Self::Split {
                remainder: n
                    .checked_sub(part)
                    .ok_or(Failure::Excluded(Exclusion::InvalidTotal))?,
                part,
            }),
        }
    }
}

impl Increment {
    fn classify(self, cumulative_writes: Option<u64>) -> Result<Tokens, Failure> {
        let n = self.0;
        // Nonzero cache writes have no verified subdivision in this mapping.
        let reads = match n.cache_write_input_tokens.or(cumulative_writes) {
            Some(1..) => None,
            _ => n.cached_input_tokens,
        };
        let mut tokens = Tokens {
            reported: n.total_tokens,
            ..Tokens::default()
        };
        match Breakdown::new(n.input_tokens, reads)? {
            Breakdown::Missing => {}
            Breakdown::Inclusive(value) => tokens.input_inclusive = Some(value),
            Breakdown::Split { remainder, part } => {
                tokens.input = Some(remainder);
                tokens.cache_read = Some(part);
            }
        }
        match Breakdown::new(n.output_tokens, n.reasoning_output_tokens)? {
            Breakdown::Missing => {}
            Breakdown::Inclusive(value) => tokens.output_inclusive = Some(value),
            Breakdown::Split { remainder, part } => {
                tokens.output = Some(remainder);
                tokens.reasoning = Some(part);
            }
        }
        // Unavailable parents earn no class credit. The independent reported
        // delta still covers any usage that could not be classified.
        if let Some(total) = n.total_tokens {
            tokens.unclassified = Some(
                total
                    .checked_sub(tokens.accounted())
                    .ok_or(Failure::Excluded(Exclusion::InvalidTotal))?,
            );
        }
        Ok(tokens)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Span {
    pub session: Key,
    pub basis: i64,
    pub start: i64,
    pub end: i64,
    // Numeric triples preserve the existing receipt encoding. A missing
    // endpoint is -1, outside the valid counter range. Only the first three
    // fields can establish an interval, but all six can contradict a join.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comparable: Vec<(i64, i64, i64)>,
    // Import hint only. The stored fact must match the same forward delta.
    #[serde(skip)]
    pub recovered: bool,
}
// Six wire fields, then the two parent remainders and eight total remainders.
pub(crate) const COUNTERS: usize = 16;
pub(crate) type Bounds = [(Option<u64>, Option<u64>); COUNTERS];

impl Span {
    // Same field order as Totals::span. Incomplete copies may together
    // supply both endpoints of a counter that neither could subtract.
    pub fn endpoints(&self) -> [(i64, i64); 6] {
        let mut fields = [(-1, -1); 6];
        for (field, start, end) in std::iter::once((self.basis, self.start, self.end))
            .chain(self.comparable.iter().copied())
        {
            if let Ok(index) = usize::try_from(field)
                && let Some(entry) = fields.get_mut(index)
            {
                *entry = (start, end);
            }
        }
        fields
    }

    /// Original receipt coordinates followed by the monotone remainders.
    /// Derived values only test consistency. They cannot identify an event.
    pub fn bounds(&self) -> Bounds {
        let raw = self.endpoints();
        let start = Totals::from_coordinates(raw.map(|(n, _)| n)).remainders();
        let end = Totals::from_coordinates(raw.map(|(_, n)| n)).remainders();
        let mut fields = [(None, None); COUNTERS];
        fields[..6]
            .copy_from_slice(&raw.map(|(a, b)| (u64::try_from(a).ok(), u64::try_from(b).ok())));
        for (slot, pair) in fields[6..].iter_mut().zip(start.into_iter().zip(end)) {
            *slot = pair;
        }
        fields
    }

    fn snapshots(&self) -> (Totals, Totals) {
        let fields = self.endpoints();
        let start = Totals::from_coordinates(fields.map(|(n, _)| n));
        let end = Totals::from_coordinates(fields.map(|(_, n)| n));
        (start, end)
    }

    pub fn validate(&self) -> Result<(), Failure> {
        let (start, end) = self.snapshots();
        start.validate()?;
        end.validate()?;
        end.difference(start)?;
        Ok(())
    }
}

impl Totals {
    // Only an explicit total or two known zero parents can prove that
    // a baseline has no missing prefix. An absent field stays unknown.
    pub fn initial_total(self) -> Option<u64> {
        self.total_tokens.or_else(|| {
            (self.input_tokens == Some(0) && self.output_tokens == Some(0)).then_some(0)
        })
    }

    fn from_coordinates(fields: [i64; 6]) -> Self {
        let [
            total_tokens,
            output_tokens,
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            reasoning_output_tokens,
        ] = fields.map(|n| u64::try_from(n).ok());
        Self {
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            reasoning_output_tokens,
            total_tokens,
        }
    }

    // Only infer zero for the complete, additive root shape seen in Codex.
    // A partial snapshot still needs an explicit baseline for later deltas.
    pub fn root_baseline(self, (seconds, nanos): (i64, u32)) -> Option<Baseline> {
        let total = self.total_tokens?;
        if self.input_tokens?.checked_add(self.output_tokens?)? != total
            || !(1..=u64::from(u32::MAX)).contains(&total)
            || self.cache_write_input_tokens != Some(0)
            || self.cached_input_tokens.is_none()
            || self.reasoning_output_tokens.is_none()
        {
            return None;
        }
        let zero = Self {
            input_tokens: Some(0),
            cached_input_tokens: Some(0),
            cache_write_input_tokens: Some(0),
            output_tokens: Some(0),
            reasoning_output_tokens: Some(0),
            total_tokens: Some(0),
        };
        Some(Baseline {
            observed: Some(seconds),
            nanos,
            ..Baseline::new(zero, None)
        })
    }

    // Only recover earlier segments on the same cumulative basis. A
    // missing breakdown must not turn an equal total into an earlier one.
    fn basis(self) -> Option<(i64, u64)> {
        self.total_tokens
            .map(|v| (0, v))
            .or_else(|| self.output_tokens.map(|v| (1, v)))
            .or_else(|| self.input_tokens.map(|v| (2, v)))
    }

    pub fn position_against(self, other: Self) -> Option<std::cmp::Ordering> {
        let (basis, n) = self.basis()?;
        let (other_basis, m) = other.basis()?;
        if basis != other_basis {
            return None;
        }
        // Without a total, two readings can have equal output but distinct
        // input. Keep the older segment separate from the shared checkpoint.
        if basis == 1
            && n == m
            && let Some((a, b)) = self.input_tokens.zip(other.input_tokens)
        {
            return Some(a.cmp(&b));
        }
        Some(n.cmp(&m))
    }

    pub fn supports_recovery(self, old: Self, basis: i64) -> bool {
        self.basis().is_some_and(|(primary, _)| {
            primary == basis
                || (primary == 1
                    && basis == 2
                    && old.total_tokens.is_none()
                    && old.output_tokens == self.output_tokens)
        })
    }

    pub fn span(self, old: Self, session: Key) -> Option<Span> {
        let fields = [
            (0, old.total_tokens, self.total_tokens),
            (1, old.output_tokens, self.output_tokens),
            (2, old.input_tokens, self.input_tokens),
            (3, old.cached_input_tokens, self.cached_input_tokens),
            (
                4,
                old.cache_write_input_tokens,
                self.cache_write_input_tokens,
            ),
            (5, old.reasoning_output_tokens, self.reasoning_output_tokens),
        ];
        let (basis, start, end) = fields[..3].iter().find_map(|&(basis, prior, current)| {
            let (start, end) = prior.zip(current)?;
            (end > start).then_some((basis, i64::try_from(start).ok()?, i64::try_from(end).ok()?))
        })?;
        let coordinate = |n: Option<u64>| n.and_then(|v| i64::try_from(v).ok()).unwrap_or(-1);
        let comparable = fields
            .into_iter()
            .filter(|(field, a, b)| *field != basis && (a.is_some() || b.is_some()))
            .map(|(field, a, b)| (field, coordinate(a), coordinate(b)))
            .collect();
        Some(Span {
            session,
            basis,
            start,
            end,
            comparable,
            recovered: false,
        })
    }

    pub fn validate(self) -> Result<(), Failure> {
        // Every credit must fit the signed SQLite and PostgreSQL guard keys.
        if [
            self.input_tokens,
            self.output_tokens,
            self.total_tokens,
            self.cached_input_tokens,
            self.cache_write_input_tokens,
            self.reasoning_output_tokens,
        ]
        .into_iter()
        .flatten()
        .any(|n| n > i64::MAX as u64)
        {
            return Err(Failure::Excluded(Exclusion::InvalidTotal));
        }
        if self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.total_tokens.is_none()
        {
            return Err(Failure::Invalid);
        }
        self.validate_parts()
    }

    // Subtotals are lower bounds for absent parents. Missing fields stay
    // unclassified, but cannot imply more usage than the reported total.
    fn validate_parts(self) -> Result<(), Failure> {
        if self
            .cached_input_tokens
            .zip(self.input_tokens)
            .is_some_and(|(n, parent)| n > parent)
            || self
                .reasoning_output_tokens
                .zip(self.output_tokens)
                .is_some_and(|(n, parent)| n > parent)
            || self
                .input_tokens
                .or(self.cached_input_tokens)
                .unwrap_or(0)
                .checked_add(
                    self.output_tokens
                        .or(self.reasoning_output_tokens)
                        .unwrap_or(0),
                )
                .is_none_or(|sum| self.total_tokens.is_some_and(|n| sum > n))
        {
            return Err(Failure::Excluded(Exclusion::InvalidTotal));
        }
        Ok(())
    }

    fn difference(self, old: Self) -> Result<Increment, Failure> {
        let amount = Self {
            input_tokens: delta(old.input_tokens, self.input_tokens)?,
            cached_input_tokens: delta(old.cached_input_tokens, self.cached_input_tokens)?,
            cache_write_input_tokens: delta(
                old.cache_write_input_tokens,
                self.cache_write_input_tokens,
            )?,
            output_tokens: delta(old.output_tokens, self.output_tokens)?,
            reasoning_output_tokens: delta(
                old.reasoning_output_tokens,
                self.reasoning_output_tokens,
            )?,
            total_tokens: delta(old.total_tokens, self.total_tokens)?,
        };
        amount.validate_parts()?;
        if amount.total_tokens == Some(0) && amount.cache_write_input_tokens.is_some_and(|n| n > 0)
        {
            return Err(Failure::Excluded(Exclusion::InvalidTotal));
        }
        Ok(Increment(amount))
    }

    pub fn identity(self, secret: &Key, session: &Key) -> Key {
        if let Some(total) = self.total_tokens {
            key(secret, &[session, b"total", &total.to_le_bytes()])
        } else if let Some(input) = self.input_tokens {
            key(
                secret,
                &[
                    session,
                    b"input",
                    &input.to_le_bytes(),
                    &self.output_tokens.unwrap_or(u64::MAX).to_le_bytes(),
                ],
            )
        } else {
            key(
                secret,
                &[
                    session,
                    &self.output_tokens.unwrap_or_default().to_le_bytes(),
                ],
            )
        }
    }
}

#[cfg(test)]
mod tests;
