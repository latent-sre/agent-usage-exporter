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
    pub(super) others: Option<Earlier>,
}

// Enough to prove separation, never enough to prove a conflict. Require one
// increasing field shared with every earlier guard and ordered values for all
// other available fields. Otherwise fall back to individual comparisons.
pub(super) struct Earlier {
    common: [bool; 3],
    highest: [Option<u64>; COUNTERS],
}

impl Earlier {
    pub(super) fn new() -> Self {
        Self {
            common: [true; 3],
            highest: [None; COUNTERS],
        }
    }

    pub(super) fn add(&mut self, prior: &Span) {
        let bounds = prior.bounds();
        for (shared, (a, b)) in self.common.iter_mut().zip(bounds) {
            *shared &= a.zip(b).is_some_and(|(x, y)| x < y);
        }
        for (max, (a, b)) in self.highest.iter_mut().zip(bounds) {
            *max = (*max).max(a).max(b);
        }
    }

    pub(super) fn precedes(&self, next: &Span) -> bool {
        ranges(next).any(|(basis, _, _)| self.common.get(basis as usize) == Some(&true))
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
                .others
                .as_ref()
                .is_some_and(|other| other.precedes(span))
            && proof.tail.extend(span)
        {
            return true;
        }
        // An insertion before the tail needs a fresh proof.
        *slot = None;
        false
    }

    pub(in crate::history) fn remember(&mut self, proof: Evidence) {
        if proof.others.is_some()
            && let Some(slot) = self.0.get_mut(proof.tail.basis as usize)
        {
            *slot = Some(Box::new(proof));
        }
    }

    // The next candidate can use a different primary field. Include this
    // new reservation in every other proof for the same session.
    pub(in crate::history) fn inserted(&mut self, span: &Span) {
        for proof in self.0.iter_mut().flatten() {
            if proof.tail.session == span.session
                && proof.tail.basis != span.basis
                && let Some(others) = &mut proof.others
            {
                others.add(span);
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

    // A prior endpoint reporting total, output and input bounds their
    // unreported components. Stop only if every other field seen since
    // then is also present there. A returning field forces a fresh lookup.
    pub(super) fn covers_append(&self, prior: &Span, span: &Span) -> bool {
        let fields = prior.endpoints();
        fields[..3].iter().all(|&(_, n)| n >= 0)
            && fields
                .iter()
                .zip(self.last)
                .all(|(&(_, n), known)| n >= 0 || known.is_none())
            && self.covers_fields(span)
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
