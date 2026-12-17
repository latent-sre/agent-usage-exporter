//! Token contributions for one observation. None is unknown, including on
//! either side of a running-total delta. Zero is a real measurement.
use crate::provider::{Exclusion, Failure, Key, key};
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
    pub reported: Option<u64>,
    pub unclassified: Option<u64>,
}

impl Tokens {
    pub fn has_codex_parents(&self) -> bool {
        (self.input_inclusive.is_some() || (self.input.is_some() && self.cache_read.is_some()))
            && (self.output_inclusive.is_some()
                || (self.output.is_some() && self.reasoning.is_some()))
    }

    pub fn classified(&self) -> [(&'static str, Option<u64>); 7] {
        [
            ("input", self.input),
            ("input_inclusive", self.input_inclusive),
            ("cache_read", self.cache_read),
            ("cache_write", self.cache_write),
            ("output", self.output),
            ("output_inclusive", self.output_inclusive),
            ("reasoning", self.reasoning),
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
}

impl Baseline {
    pub fn new(last: Totals, time: Option<time::OffsetDateTime>) -> Self {
        Self {
            last,
            high: last,
            observed: time.map(|t| t.unix_timestamp()),
            nanos: time.map_or(0, |t| t.nanosecond()),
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
        let watermark = |previous: Option<u64>, current: Option<u64>| {
            if current.zip(previous).is_some_and(|(n, old)| n < old) {
                Err(Failure::Excluded(Exclusion::CounterRegression))
            } else {
                Ok(current.or(previous))
            }
        };
        let h = self.high;
        let high = Totals {
            input_tokens: watermark(h.input_tokens, next.input_tokens)?,
            cached_input_tokens: watermark(h.cached_input_tokens, next.cached_input_tokens)?,
            cache_write_input_tokens: watermark(
                h.cache_write_input_tokens,
                next.cache_write_input_tokens,
            )?,
            output_tokens: watermark(
                h.output_tokens.or(self.last.output_tokens),
                next.output_tokens,
            )?,
            reasoning_output_tokens: watermark(
                h.reasoning_output_tokens
                    .or(self.last.reasoning_output_tokens),
                next.reasoning_output_tokens,
            )?,
            total_tokens: watermark(h.total_tokens, next.total_tokens)?,
        };
        let tokens = next.difference(self.last)?;
        *self = Self {
            high,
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

#[derive(Default)]
struct Split {
    remainder: Option<u64>,
    part: Option<u64>,
    inclusive: Option<u64>,
}

fn split(whole: Option<u64>, part: Option<u64>) -> Result<Split, Failure> {
    match (whole, part) {
        (Some(n), Some(p)) => Ok(Split {
            remainder: Some(
                n.checked_sub(p)
                    .ok_or(Failure::Excluded(Exclusion::InvalidTotal))?,
            ),
            part: Some(p),
            inclusive: None,
        }),
        _ => Ok(Split {
            inclusive: whole,
            ..Split::default()
        }),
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
impl Span {
    // Same field order as Totals::span. Incomplete copies may together
    // supply both endpoints of a counter that neither could subtract.
    pub fn endpoints(&self) -> [(i64, i64); 6] {
        let mut fields = [(-1, -1); 6];
        for (field, start, end) in std::iter::once((self.basis, self.start, self.end))
            .chain(self.comparable.iter().copied())
        {
            if let Some(entry) = fields.get_mut(field as usize) {
                *entry = (start, end);
            }
        }
        fields
    }

    pub fn validate(&self) -> Result<(), Failure> {
        let fields = self.endpoints();
        let start = Totals::from_coordinates(fields.map(|(n, _)| n));
        let end = Totals::from_coordinates(fields.map(|(_, n)| n));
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
            total_tokens,
            output_tokens,
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            reasoning_output_tokens,
        }
    }

    // Only infer zero for the complete, additive root shape seen in Codex.
    // A partial snapshot still needs an explicit baseline for later deltas.
    pub fn root_baseline(self, (seconds, nanos): (i64, u32)) -> Option<Baseline> {
        let total = self.total_tokens?;
        if self.input_tokens?.checked_add(self.output_tokens?)? != total
            || !(1..=u32::MAX as u64).contains(&total)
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

    fn difference(self, old: Self) -> Result<Tokens, Failure> {
        let input = delta(old.input_tokens, self.input_tokens)?;
        let cached = delta(old.cached_input_tokens, self.cached_input_tokens)?;
        let writes = delta(old.cache_write_input_tokens, self.cache_write_input_tokens)?;
        let output = delta(old.output_tokens, self.output_tokens)?;
        let reasoning = delta(old.reasoning_output_tokens, self.reasoning_output_tokens)?;
        let reported = delta(old.total_tokens, self.total_tokens)?;
        Self {
            input_tokens: input,
            output_tokens: output,
            cached_input_tokens: cached,
            cache_write_input_tokens: writes,
            reasoning_output_tokens: reasoning,
            total_tokens: reported,
        }
        .validate_parts()?;
        // Cache writes have no verified subdivision but cannot grow at a fixed total.
        if reported == Some(0) && writes.is_some_and(|n| n > 0) {
            return Err(Failure::Excluded(Exclusion::InvalidTotal));
        }
        // Nonzero cache writes have no verified subdivision in this mapping.
        let reads = if writes.is_some_and(|w| w > 0)
            || (writes.is_none() && self.cache_write_input_tokens.unwrap_or(0) > 0)
        {
            None
        } else {
            cached
        };
        let input = split(input, reads)?;
        let output = split(output, reasoning)?;
        let mut tokens = Tokens {
            input: input.remainder,
            cache_read: input.part,
            input_inclusive: input.inclusive,
            output: output.remainder,
            reasoning: output.part,
            output_inclusive: output.inclusive,
            reported,
            ..Tokens::default()
        };
        // Only subtract disjoint contributions measured across the same endpoints.
        // A total-only snapshot breaks the class baselines on both sides.
        let classified: u64 = tokens.classified().iter().filter_map(|(_, n)| *n).sum();
        if let Some(total) = reported {
            tokens.unclassified = Some(
                total
                    .checked_sub(classified)
                    .ok_or(Failure::Excluded(Exclusion::InvalidTotal))?,
            );
        }
        Ok(tokens)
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
