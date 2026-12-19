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
        self.minimum_remainders(self)
    }

    // A lower bound on a parent minus an observed child is a safe lower
    // bound. Subtracting an inferred child could overstate the remainder.
    fn minimum_remainders(self, high: Self) -> [Option<u64>; 10] {
        let remainder = |whole: Option<u64>, part: Option<u64>| whole?.checked_sub(part?);
        let mut values = [None; 10];
        values[0] = remainder(
            self.input_tokens.or(high.input_tokens),
            self.cached_input_tokens,
        );
        values[1] = remainder(
            self.output_tokens.or(high.output_tokens),
            self.reasoning_output_tokens,
        );
        let included = subsets(
            self.input_tokens,
            self.cached_input_tokens,
            self.output_tokens,
            self.reasoning_output_tokens,
        );
        let total = self.total_tokens.or(high.total_tokens);
        values[2..].copy_from_slice(&included.map(|n| remainder(total, n)));
        values
    }
}

impl Remainders {
    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn include(&mut self, last: Totals, high: Totals) {
        let values = last.minimum_remainders(high);
        self.uncached = self.uncached.max(values[0].unwrap_or(0));
        self.visible = self.visible.max(values[1].unwrap_or(0));
        for (floor, value) in self.outside.iter_mut().zip(&values[2..]) {
            *floor = (*floor).max(value.unwrap_or(0));
        }
    }

    // A returning child can raise a known parent's minimum even with
    // no consecutive readings. Carry that increase across further gaps.
    pub(super) fn constrain(self, next: Totals, mut high: Totals) -> Result<Totals, Failure> {
        let cache = high.cached_input_tokens.unwrap_or(0);
        let reasoning = high.reasoning_output_tokens.unwrap_or(0);
        let input = high
            .input_tokens
            .unwrap_or(0)
            .max(cache.checked_add(self.uncached).ok_or(INVALID)?);
        let output = high
            .output_tokens
            .unwrap_or(0)
            .max(reasoning.checked_add(self.visible).ok_or(INVALID)?);
        if next.input_tokens.is_some_and(|n| n < input)
            || next.output_tokens.is_some_and(|n| n < output)
            || input > i64::MAX as u64
            || output > i64::MAX as u64
        {
            return Err(INVALID);
        }
        if let Some(n) = &mut high.input_tokens {
            *n = input;
        }
        if let Some(n) = &mut high.output_tokens {
            *n = output;
        }
        if let Some(total) = &mut high.total_tokens {
            let included = subsets(Some(input), Some(cache), Some(output), Some(reasoning));
            for (floor, used) in self.outside.into_iter().zip(included) {
                let minimum = used.and_then(|n| n.checked_add(floor)).ok_or(INVALID)?;
                *total = (*total).max(minimum);
            }
            if next.total_tokens.is_some_and(|n| n < *total) || *total > i64::MAX as u64 {
                return Err(INVALID);
            }
        }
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
        floor.remainders.include(start, base);
        let next = base.advance_floor(start, end, &end.difference(start)?)?;
        floor.high = floor.remainders.constrain(end, next)?;
        floor.remainders.include(end, floor.high);
        Ok(floor)
    }

    /// Test complementary counters from independently imported segments.
    /// An input-only endpoint must still leave room for all earlier output.
    pub(crate) fn fits_after(&self, prior: [Option<u64>; super::COUNTERS]) -> bool {
        let mut floor = Remainders::default();
        floor.include_bounds(prior);
        let fields = self.endpoints();
        [fields.map(|(a, _)| a), fields.map(|(_, b)| b)]
            .into_iter()
            .all(|values| {
                let point = Totals::from_coordinates(values);
                let high = Totals {
                    output_tokens: point.output_tokens.max(prior[1]),
                    input_tokens: point.input_tokens.max(prior[2]),
                    cached_input_tokens: point.cached_input_tokens.max(prior[3]),
                    reasoning_output_tokens: point.reasoning_output_tokens.max(prior[5]),
                    ..point
                };
                floor.constrain(point, high).is_ok()
            })
    }
}
