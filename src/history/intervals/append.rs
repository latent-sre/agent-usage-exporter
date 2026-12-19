//! Shortcuts for ordered appends under the account lock. No evidence here
//! survives a transaction, a correction or a change to an earlier projection.
use super::{Span, exceeds, fixed, ranges};
use crate::{provider::Key, tokens::COUNTERS};

// At most one ordered run per primary counter. Each run can advance
// only when it also proves separation from the other two bases.
#[derive(Default)]
pub(in crate::history) struct Appends([Option<Box<Evidence>>; 3]);

pub(in crate::history) struct Evidence {
    pub(super) tail: Tail,
    // Absent for a single basis, where the ordered tail is sufficient.
    pub(super) mixed: Option<Earlier>,
}

// The three primary fields have seven non-empty combinations. Every
// earlier combination must share an increasing field with the next span.
// A pair can agree on input even if another pair agrees only on output.
#[derive(Default)]
pub(in crate::history) struct Earlier {
    combinations: [bool; 8],
    highest: [Option<u64>; COUNTERS],
}

fn increasing(span: &Span) -> usize {
    ranges(span).fold(0, |mask, (basis, _, _)| mask | (1 << basis))
}

impl Earlier {
    pub(super) fn add(&mut self, prior: &Span) {
        self.combinations[increasing(prior)] = true;
        for (max, (a, b)) in self.highest.iter_mut().zip(prior.bounds()) {
            *max = (*max).max(a).max(b);
        }
    }

    pub(super) fn include(&mut self, other: Self) {
        for (seen, known) in self.combinations.iter_mut().zip(other.combinations) {
            *seen |= known;
        }
        for (max, known) in self.highest.iter_mut().zip(other.highest) {
            *max = (*max).max(known);
        }
    }

    pub(super) fn precedes(&self, next: &Span) -> bool {
        let fields = increasing(next);
        self.combinations
            .iter()
            .enumerate()
            .all(|(mask, seen)| !seen || mask & fields != 0)
            && next.fits_after(self.highest)
            && self
                .highest
                .iter()
                .zip(next.bounds())
                .all(|(&max, (lo, hi))| !exceeds(max, lo.or(hi)))
    }
}

impl Appends {
    pub(in crate::history) fn extend(&mut self, span: &Span) -> bool {
        let Some(slot) = self.0.get_mut(span.basis as usize) else {
            return false;
        };
        if let Some(proof) = slot
            && proof.tail.covers_fields(span)
            && proof
                .mixed
                .as_ref()
                .is_none_or(|prior| prior.precedes(span))
            && proof.tail.extend(span)
        {
            return true;
        }
        // An insertion before the tail needs a fresh proof.
        *slot = None;
        false
    }

    pub(in crate::history) fn remember(&mut self, proof: Evidence) {
        if let Some(slot) = self.0.get_mut(proof.tail.basis as usize) {
            *slot = Some(Box::new(proof));
        }
    }

    // The first switch of basis invalidates a single-basis shortcut.
    // Established mixed runs must include every new reservation.
    pub(in crate::history) fn inserted(&mut self, span: &Span) {
        for slot in &mut self.0 {
            if let Some(proof) = slot
                && proof.tail.same_session(span)
            {
                if let Some(mixed) = &mut proof.mixed {
                    mixed.add(span);
                } else if proof.tail.basis != span.basis {
                    *slot = None;
                }
            }
        }
    }
}

// Last known value of each counter in an ordered run of reservations. Keep
// the position as well as the value so touching endpoints must agree.
pub(in crate::history) struct Tail {
    session: Key,
    basis: i64,
    end: i64,
    last: [Option<(i64, u64)>; COUNTERS],
}

impl Tail {
    pub(in crate::history) fn new(span: &Span) -> Self {
        Self {
            session: span.session,
            basis: span.basis,
            end: span.end,
            last: span.bounds().map(|(lo, hi)| {
                hi.map(|n| (span.end, n))
                    .or_else(|| lo.map(|n| (span.start, n)))
            }),
        }
    }

    pub(in crate::history) fn same_session(&self, span: &Span) -> bool {
        self.session == span.session
    }

    pub(in crate::history) fn same_series(&self, span: &Span) -> bool {
        self.same_session(span) && self.basis == span.basis
    }

    pub(super) fn before(span: &Span) -> Self {
        Self {
            session: span.session,
            basis: span.basis,
            end: span.start,
            last: [None; COUNTERS],
        }
    }

    // Starting at the newest predecessor, fill only still missing
    // coordinates. Separate earlier rows can jointly constrain a later one.
    pub(super) fn include_earlier(&mut self, earlier: &Span) {
        for (slot, value) in self.last.iter_mut().zip(Self::new(earlier).last) {
            *slot = slot.or(value);
        }
    }

    pub(super) fn complete(&self) -> bool {
        self.last.iter().all(Option::is_some)
    }

    fn covers_fields(&self, span: &Span) -> bool {
        self.last
            .iter()
            .zip(span.endpoints())
            .all(|(known, (lo, hi))| known.is_some() || (lo < 0 && hi < 0))
    }

    // One observed endpoint bounds a continuation using only those fields.
    // For example, total minus output already bounds all unreported input.
    // Do not cross a missing field that appears in the candidate or anywhere
    // between it and this endpoint. A returning field forces a fresh lookup.
    pub(super) fn covers_append(&self, prior: &Span, span: &Span) -> bool {
        self.covers_fields(span)
            && prior
                .endpoints()
                .iter()
                .zip(self.last)
                .all(|(&(_, n), known)| n >= 0 || known.is_none())
    }

    pub(in crate::history) fn extend(&mut self, span: &Span) -> bool {
        if !self.same_series(span) || span.start < self.end {
            return false;
        }
        if !span.fits_after(self.last.map(|v| v.map(|(_, n)| n))) {
            return false;
        }
        let mut last = self.last;
        for (field, (lo, hi)) in span.bounds().into_iter().enumerate() {
            let Some(first) = lo.or(hi) else {
                continue;
            };
            if let Some((position, value)) = self.last[field]
                && (value > first
                    || position == span.start
                        && lo.is_some()
                        && fixed(span.basis, field)
                        && value != first)
            {
                return false;
            }
            last[field] = Some(hi.map_or((span.start, first), |n| (span.end, n)));
        }
        self.end = span.end;
        self.last = last;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: i64, input: Option<i64>) -> Span {
        let mut comparable = vec![(1, start - 40, start - 20)];
        if let Some(n) = input {
            comparable.push((2, n, n));
        }
        Span {
            session: [0; 32],
            basis: 0,
            start,
            end: start + 20,
            comparable,
            recovered: false,
        }
    }

    #[test]
    fn stable_partial_shape_needs_only_its_neighbor_until_a_field_returns() {
        // Total and output alone are common. Their difference stays 40.
        let prior = segment(100, None);
        let next = segment(120, None);
        let mut tail = Tail::before(&next);
        tail.include_earlier(&prior);
        assert!(tail.covers_append(&prior, &next), "unbounded prefix scan");
        assert!(tail.extend(&next));

        // A newly reported 30 input appears to fit but contradicts an
        // earlier 40. Neither the fast path nor one neighbor can prove it.
        let sparse = segment(140, Some(30));
        assert!(!tail.covers_fields(&sparse));
        let mut scan = Tail::before(&sparse);
        for row in [&next, &prior] {
            scan.include_earlier(row);
            assert!(!scan.covers_append(row, &sparse));
        }
        scan.include_earlier(&segment(80, Some(40)));
        assert!(!scan.extend(&sparse));
    }
}
