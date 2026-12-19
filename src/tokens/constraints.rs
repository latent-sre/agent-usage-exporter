//! Lower bounds survive missing observations. These values can rule out an
//! impossible continuation but never earn credit or fill a missing quantity.
use super::{Exclusion, Failure, Totals};
use serde::{Deserialize, Serialize};

const INVALID: Failure = Failure::Excluded(Exclusion::InvalidTotal);

// Input contains cache reads and output contains reasoning. A reported total
// may also cover other tokens. Subtracting any known disjoint subset gives
// another cumulative counter, even when its exact constituents are unknown.
fn subsets(
    input: Option<u64>,
    cache: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
) -> [Option<u64>; 8] {
    let both = |a: Option<u64>, b: Option<u64>| a?.checked_add(b?);
    [
        input,
        cache,
        output,
        reasoning,
        both(input, output),
        both(input, reasoning),
        both(cache, output),
        both(cache, reasoning),
    ]
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
pub(super) struct Remainders {
    uncached: u64,
    visible: u64,
    // A lower bound on uncached input plus visible output can survive
    // even when neither component has a positive minimum on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uncached_and_visible: Option<u64>,
    outside: [u64; 8],
}

// Retain both kinds of evidence while folding ordered reservations. Unlike
// the raw endpoints, these minima cannot identify an event or earn credit.
#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct CounterFloor {
    high: Totals,
    remainders: Remainders,
}

impl Totals {
    pub(super) fn remainders(self) -> [Option<u64>; 10] {
        let remainder = |whole: Option<u64>, part: Option<u64>| whole?.checked_sub(part?);
        let mut values = [None; 10];
        values[0] = remainder(self.input_tokens, self.cached_input_tokens);
        values[1] = remainder(self.output_tokens, self.reasoning_output_tokens);
        let included = subsets(
            self.input_tokens,
            self.cached_input_tokens,
            self.output_tokens,
            self.reasoning_output_tokens,
        );
        values[2..].copy_from_slice(&included.map(|n| remainder(self.total_tokens, n)));
        values
    }
}

// Each observed counter fixes both ends of a range for this snapshot.
// An omitted counter keeps its minimum and can still grow. Only minima
// survive to the next snapshot. None of these ranges identify a credit.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Range {
    min: u64,
    max: u64,
}

impl Range {
    // Two representable maxima always fit when added as u64.
    const MAX: u64 = i64::MAX as u64;

    fn at_least(min: u64) -> Self {
        Self {
            min,
            max: Self::MAX,
        }
    }

    fn reading(seen: Option<u64>, high: Option<u64>) -> Self {
        Self {
            min: high.max(seen).unwrap_or(0),
            max: seen.map_or(Self::MAX, |n| n.min(Self::MAX)),
        }
    }

    fn narrow(&mut self, min: u64, max: u64) -> Result<(), Failure> {
        self.min = self.min.max(min);
        self.max = self.max.min(max);
        if self.min > self.max {
            return Err(INVALID);
        }
        Ok(())
    }

    // Whole = left + right. To bound a missing part from below, subtract
    // the largest possible sibling. A negative lower bound adds no evidence.
    fn split(&mut self, left: &mut Self, right: &mut Self) -> Result<(), Failure> {
        self.narrow(
            left.min.checked_add(right.min).ok_or(INVALID)?,
            left.max + right.max,
        )?;
        left.narrow(self.min.saturating_sub(right.max), self.max - right.min)?;
        right.narrow(self.min.saturating_sub(left.max), self.max - left.min)
    }

    // Two pair totals can imply more than either pair alone. For example,
    // (uncached + visible) + (uncached + other) - (visible + other)
    // equals twice the uncached input. Tokens are integers.
    fn overlap(&mut self, a: Self, b: Self, opposite: Self) -> Result<(), Failure> {
        self.narrow(
            (a.min + b.min).saturating_sub(opposite.max).div_ceil(2),
            (a.max + b.max).checked_sub(opposite.min).ok_or(INVALID)? / 2,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    total: Range,
    input: Range,
    output: Range,
    cache: Range,
    reasoning: Range,
    uncached: Range,
    visible: Range,
    uncached_and_visible: Range,
    outside: [Range; 8],
}

impl Snapshot {
    // Propagate changes across the 16 ranges. A bound on one branch can
    // tighten another branch on the next pass. Never accept an unresolved
    // reading or do work proportional to an incoming token count.
    fn resolve(&mut self) -> Result<(), Failure> {
        for _ in 0..16 {
            let before = *self;
            self.refine()?;
            if *self == before {
                return Ok(());
            }
        }
        Err(INVALID)
    }

    fn refine(&mut self) -> Result<(), Failure> {
        let Self {
            total,
            input,
            output,
            cache,
            reasoning,
            uncached,
            visible,
            uncached_and_visible,
            outside,
        } = self;
        // Same order as subsets(). Other is the part outside both parents.
        let [
            no_input,
            no_cache,
            no_output,
            no_reasoning,
            other,
            visible_other,
            uncached_other,
            without_subtotals,
        ] = outside;
        input.split(cache, uncached)?;
        output.split(reasoning, visible)?;
        total.split(input, no_input)?;
        total.split(output, no_output)?;
        total.split(cache, no_cache)?;
        total.split(reasoning, no_reasoning)?;

        // A previous total minus input still includes output, even if the
        // two were observed on different rows. The same applies to subtotals.
        no_input.split(output, other)?;
        no_input.split(reasoning, visible_other)?;
        no_output.split(input, other)?;
        no_output.split(cache, uncached_other)?;
        no_cache.split(uncached, no_input)?;
        no_cache.split(output, uncached_other)?;
        no_cache.split(reasoning, without_subtotals)?;
        no_reasoning.split(visible, no_output)?;
        no_reasoning.split(input, visible_other)?;
        no_reasoning.split(cache, without_subtotals)?;

        uncached_and_visible.split(uncached, visible)?;
        uncached_other.split(uncached, other)?;
        visible_other.split(visible, other)?;
        without_subtotals.split(uncached_and_visible, other)?;
        without_subtotals.split(uncached, visible_other)?;
        without_subtotals.split(visible, uncached_other)?;
        uncached.overlap(*uncached_and_visible, *uncached_other, *visible_other)?;
        visible.overlap(*uncached_and_visible, *visible_other, *uncached_other)?;
        other.overlap(*uncached_other, *visible_other, *uncached_and_visible)
    }
}

impl Remainders {
    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn constrain(&mut self, next: Totals, mut high: Totals) -> Result<Totals, Failure> {
        let mut bounds = Snapshot {
            total: Range::reading(next.total_tokens, high.total_tokens),
            input: Range::reading(next.input_tokens, high.input_tokens),
            output: Range::reading(next.output_tokens, high.output_tokens),
            cache: Range::reading(next.cached_input_tokens, high.cached_input_tokens),
            reasoning: Range::reading(next.reasoning_output_tokens, high.reasoning_output_tokens),
            uncached: Range::at_least(self.uncached),
            visible: Range::at_least(self.visible),
            uncached_and_visible: Range::at_least(self.uncached_and_visible.unwrap_or(0)),
            outside: self.outside.map(Range::at_least),
        };

        if high.total_tokens.or(next.total_tokens).is_some() {
            bounds.resolve()?;
            self.outside = bounds.outside.map(|r| r.min);
            self.uncached_and_visible = (bounds.uncached_and_visible.min
                > bounds.uncached.min + bounds.visible.min)
                .then_some(bounds.uncached_and_visible.min);
        } else {
            bounds
                .input
                .split(&mut bounds.cache, &mut bounds.uncached)?;
            bounds
                .output
                .split(&mut bounds.reasoning, &mut bounds.visible)?;
        }
        self.uncached = bounds.uncached.min;
        self.visible = bounds.visible.min;
        high.input_tokens = high.input_tokens.map(|_| bounds.input.min);
        high.output_tokens = high.output_tokens.map(|_| bounds.output.min);
        high.total_tokens = high.total_tokens.map(|_| bounds.total.min);
        Ok(high)
    }
}

// The previous high-water mark is a lower bound, not necessarily a reading.
// Add only the growth proved since the *adjacent* snapshot. A returning field
// must cover that growth but cannot charge for it again.
fn advance(
    previous: Option<u64>,
    observed: Option<u64>,
    growth: u64,
) -> Result<Option<u64>, Failure> {
    let Some(prior) = previous else {
        return Ok(observed);
    };
    if observed.is_some_and(|n| n < prior) {
        return Err(Failure::Excluded(Exclusion::CounterRegression));
    }
    let required = prior.checked_add(growth).ok_or(INVALID)?;
    if observed.is_some_and(|n| n < required) || required > i64::MAX as u64 {
        return Err(INVALID);
    }
    Ok(observed.or(Some(required)))
}

impl Totals {
    pub(super) fn advance_floor(
        self,
        last: Self,
        next: Self,
        step: &super::Increment,
    ) -> Result<Self, Failure> {
        let n = step.0;
        let input = n.input_tokens.or(n.cached_input_tokens).unwrap_or(0);
        let output = n.output_tokens.or(n.reasoning_output_tokens).unwrap_or(0);
        // Legacy checkpoints may have last observations but no high-water marks.
        Ok(Self {
            total_tokens: advance(
                self.total_tokens.or(last.total_tokens),
                next.total_tokens,
                input.checked_add(output).ok_or(INVALID)?,
            )?,
            input_tokens: advance(
                self.input_tokens.or(last.input_tokens),
                next.input_tokens,
                input,
            )?,
            output_tokens: advance(
                self.output_tokens.or(last.output_tokens),
                next.output_tokens,
                output,
            )?,
            cached_input_tokens: advance(
                self.cached_input_tokens.or(last.cached_input_tokens),
                next.cached_input_tokens,
                0,
            )?,
            reasoning_output_tokens: advance(
                self.reasoning_output_tokens
                    .or(last.reasoning_output_tokens),
                next.reasoning_output_tokens,
                0,
            )?,
            cache_write_input_tokens: advance(
                self.cache_write_input_tokens
                    .or(last.cache_write_input_tokens),
                next.cache_write_input_tokens,
                0,
            )?,
        })
    }
}

impl Remainders {
    fn include_bounds(&mut self, prior: [Option<u64>; super::COUNTERS]) {
        self.uncached = self.uncached.max(prior[6].unwrap_or(0));
        self.visible = self.visible.max(prior[7].unwrap_or(0));
        for (min, value) in self.outside.iter_mut().zip(&prior[8..]) {
            *min = (*min).max(value.unwrap_or(0));
        }
    }
}

impl super::Span {
    /// Advance only by the measured growth inside this ordered reservation.
    /// Inferred minima can rule out a later endpoint but never earn credit.
    pub(crate) fn advance_floor(
        &self,
        mut floor: CounterFloor,
        prior: [Option<u64>; super::COUNTERS],
    ) -> Result<CounterFloor, Failure> {
        let (start, end) = self.snapshots();
        floor.remainders.include_bounds(prior);
        // Gaps between reservations establish bounds, not measured deltas.
        let base = floor
            .high
            .advance_floor(start, start, &super::Increment(Totals::default()))?;
        let base = floor.remainders.constrain(start, base)?;
        let next = base.advance_floor(start, end, &end.difference(start)?)?;
        floor.high = floor.remainders.constrain(end, next)?;
        Ok(floor)
    }

    /// Test complementary counters from independently imported segments.
    /// An input-only endpoint must still leave room for all earlier output.
    pub(crate) fn fits_after(&self, prior: [Option<u64>; super::COUNTERS]) -> bool {
        let fields = self.endpoints();
        [fields.map(|(a, _)| a), fields.map(|(_, b)| b)]
            .into_iter()
            .all(|values| {
                let point = Totals::from_coordinates(values);
                let high = Totals {
                    total_tokens: point.total_tokens.max(prior[0]),
                    output_tokens: point.output_tokens.max(prior[1]),
                    input_tokens: point.input_tokens.max(prior[2]),
                    cached_input_tokens: point.cached_input_tokens.max(prior[3]),
                    reasoning_output_tokens: point.reasoning_output_tokens.max(prior[5]),
                    ..point
                };
                let mut floor = Remainders::default();
                floor.include_bounds(prior);
                floor.constrain(point, high).is_ok()
            })
    }
}
