//! Shortcuts for ordered appends under the account lock. No evidence here
//! survives a transaction, a correction or a change to an earlier projection.
use super::{Check, Span, exceeds, fixed, ranges};
use crate::{provider::Key, tokens::COUNTERS};

/// A single active session. Mixed-basis comparisons only allocate when needed.
#[derive(Default)]
pub(in crate::history) struct Appends {
    pub(in crate::history) tail: Option<Tail>,
    mixed: Option<Box<Mixed>>,
}

struct Mixed {
    session: Key,
    // For each candidate basis, summarize *all other* bases previously read.
    others: [Option<Earlier>; 3],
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

    fn precedes(&self, next: &Span) -> bool {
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
    pub(super) fn ordered_across_bases(&self, span: &Span) -> bool {
        self.mixed.as_ref().is_some_and(|m| {
            m.session == span.session
                && m.others
                    .get(span.basis as usize)
                    .and_then(Option::as_ref)
                    .is_some_and(|prior| prior.precedes(span))
        })
    }

    pub(super) fn remember(&mut self, span: &Span, earlier: Earlier) {
        if self
            .mixed
            .as_ref()
            .is_none_or(|m| m.session != span.session)
        {
            self.mixed = Some(Box::new(Mixed {
                session: span.session,
                others: [None, None, None],
            }));
        }
        if let Some(mixed) = &mut self.mixed
            && let Some(slot) = mixed.others.get_mut(span.basis as usize)
        {
            *slot = Some(earlier);
        }
    }

    // The next candidate can be on a different basis. Include this new
    // reservation in every previously learned comparison where it matters.
    pub(in crate::history) fn inserted(&mut self, span: &Span) {
        if let Some(mixed) = &mut self.mixed
            && mixed.session == span.session
        {
            for (basis, earlier) in mixed.others.iter_mut().enumerate() {
                if basis != span.basis as usize
                    && let Some(earlier) = earlier
                {
                    earlier.add(span);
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

    pub(in crate::history) fn same_series(&self, span: &Span) -> bool {
        self.session == span.session && self.basis == span.basis
    }

    // A verifier has seen every preceding guard, whereas the import shortcut
    // only covers counters seen since its last full database comparison.
    pub(in crate::history) fn extend(&mut self, span: &Span, check: Check) -> bool {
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
            if let Some((position, value)) = self.last[field] {
                if value > first
                    || position == span.start
                        && lo.is_some()
                        && fixed(span.basis, field)
                        && value != first
                {
                    return false;
                }
            } else if matches!(check, Check::Admission) {
                return false;
            }
            last[field] = Some(hi.map_or((span.start, first), |n| (span.end, n)));
        }
        self.end = span.end;
        self.last = last;
        true
    }
}
