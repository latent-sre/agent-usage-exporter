//! Ordered appends under the account lock. Retain a bounded working set
//! across SQLite imports, including sessions on the same primary counter.
use super::{AnyConnection, Result, Span, exceeds, fixed, hex, ranges};
use crate::{
    provider::{Key, key},
    tokens::{COUNTERS, CounterFloor},
};
use serde::{Deserialize, Serialize};

const MAX_SESSIONS: usize = 16;

#[derive(Default, Deserialize, Serialize)]
pub(in crate::history) struct Appends {
    sessions: Vec<Session>,
}

// An ordered run per primary counter. Each must also prove separation
// from the other two bases within this session.
#[derive(Deserialize, Serialize)]
pub(in crate::history) struct Session {
    id: Key,
    bases: [Option<Box<Evidence>>; 3],
}

#[derive(Deserialize, Serialize)]
pub(in crate::history) struct Evidence {
    pub(super) tail: Tail,
    // Absent for a single basis, where the ordered tail is sufficient.
    pub(super) mixed: Option<Earlier>,
}

// The three primary fields have seven non-empty combinations. Every
// earlier combination must share an increasing field with the next span.
// A pair can agree on input even if another pair agrees only on output.
#[derive(Default, Deserialize, Serialize)]
pub(in crate::history) struct Earlier {
    combinations: [bool; 8],
    highest: [Option<u64>; COUNTERS],
    // Only ordered, active credits advance this bound. Unordered guards
    // constrain endpoints but can include suppressed or retained revisions.
    floor: CounterFloor,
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

    pub(super) fn advance(&mut self, span: &Span) -> bool {
        if !self.precedes(span) {
            return false;
        }
        let Ok(floor) = span.advance_floor(self.floor, self.highest) else {
            return false;
        };
        self.floor = floor;
        self.add(span);
        true
    }

    pub(super) fn include(&mut self, other: &Self) {
        self.floor = other.floor;
        for (seen, known) in self.combinations.iter_mut().zip(other.combinations) {
            *seen |= known;
        }
        for (max, known) in self.highest.iter_mut().zip(other.highest) {
            *max = (*max).max(known);
        }
    }

    fn precedes(&self, next: &Span) -> bool {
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
    pub(in crate::history) fn session(&mut self, id: Key) -> &mut Session {
        // Most pages contain just one session. Keep it first, and evict
        // only the least recently used session on a full cache miss.
        if let Some(i) = self.sessions.iter().position(|s| s.id == id) {
            self.sessions[..=i].rotate_right(1);
        } else {
            self.sessions.truncate(MAX_SESSIONS - 1);
            self.sessions.insert(
                0,
                Session {
                    id,
                    bases: Default::default(),
                },
            );
        }
        &mut self.sessions[0]
    }

    // Bind cached evidence to this scope and to the validation rules that
    // produced it. A stale format or damaged shortcut forces a fresh scan.
    fn digest(secret: &Key, payload: &str) -> String {
        hex(key(secret, &[b"ordered-append-v3", payload.as_bytes()]))
    }

    pub(in crate::history) async fn load(
        db: &mut AnyConnection,
        scope: &str,
        secret: &Key,
    ) -> Result<Self> {
        // Decoding a malformed TEXT cell as a String would fail before we
        // could discard it. Only content errors are misses. Propagate I/O.
        let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT CAST(payload AS BLOB),CAST(digest AS BLOB)
                 FROM aue_append_cache WHERE scope=$1
                 AND typeof(payload)='text' AND typeof(digest)='text'",
        )
        .bind(scope)
        .fetch_optional(db)
        .await?;
        Ok(row
            .and_then(|(bytes, digest)| {
                let text = std::str::from_utf8(&bytes).ok()?;
                if Self::digest(secret, text).as_bytes() != digest {
                    return None;
                }
                serde_json::from_str::<Self>(text).ok()
            })
            .filter(|cache| cache.sessions.len() <= MAX_SESSIONS)
            .unwrap_or_default())
    }

    pub(in crate::history) async fn save(
        mut self,
        db: &mut AnyConnection,
        scope: &str,
        secret: &Key,
    ) -> Result<()> {
        // Stable total-based series have a self-contained indexed predecessor.
        self.sessions.retain(|s| {
            s.bases
                .iter()
                .flatten()
                .any(|proof| proof.mixed.is_some() || proof.tail.basis != 0)
        });
        if !self.sessions.is_empty() {
            let payload = serde_json::to_string(&self)?;
            sqlx::query(
                "INSERT OR REPLACE INTO aue_append_cache(scope,payload,digest) VALUES($1,$2,$3)",
            )
            .bind(scope)
            .bind(&payload)
            .bind(Self::digest(secret, &payload))
            .execute(db)
            .await?;
        }
        Ok(())
    }
}

impl Session {
    pub(in crate::history) fn extend(&mut self, span: &Span) -> bool {
        let Some(slot) = usize::try_from(span.basis)
            .ok()
            .and_then(|i| self.bases.get_mut(i))
        else {
            return false;
        };
        if let Some(proof) = slot
            && proof.tail.covers_fields(span)
            && proof.mixed.as_mut().is_none_or(|prior| prior.advance(span))
            && proof.tail.extend(span)
        {
            return true;
        }
        // An insertion before the tail needs a fresh proof.
        *slot = None;
        false
    }

    pub(in crate::history) fn remember(&mut self, proof: Evidence) {
        if let Ok(index) = usize::try_from(proof.tail.basis)
            && let Some(slot) = self.bases.get_mut(index)
        {
            *slot = Some(Box::new(proof));
        }
    }

    // The first switch of basis invalidates a single-basis shortcut.
    // Established mixed runs must include every new reservation.
    pub(in crate::history) fn inserted(&mut self, span: &Span) {
        for slot in &mut self.bases {
            if let Some(proof) = slot
                && proof.tail.same_session(span)
                // This basis already included the candidate during extend
                // or the ordered comparison. Only advance the other runs.
                && proof.tail.basis != span.basis
                && !proof.mixed.as_mut().is_some_and(|mixed| mixed.advance(span))
            {
                *slot = None;
            }
        }
    }
}

// Last known value of each counter in an ordered run of reservations. Keep
// the position as well as the value so touching endpoints must agree.
#[derive(Deserialize, Serialize)]
pub(in crate::history) struct Tail {
    session: Key,
    basis: i64,
    end: i64,
    last: [Option<(i64, u64)>; COUNTERS],
    floor: CounterFloor,
}

impl Tail {
    pub(super) fn push(tail: &mut Option<Self>, span: &Span) -> bool {
        if let Some(existing) = tail {
            existing.extend(span)
        } else {
            *tail = Self::new(span);
            tail.is_some()
        }
    }

    pub(in crate::history) fn new(span: &Span) -> Option<Self> {
        let mut tail = Self {
            session: span.session,
            basis: span.basis,
            end: span.start,
            last: [None; COUNTERS],
            floor: CounterFloor::default(),
        };
        tail.extend(span).then_some(tail)
    }

    pub(in crate::history) fn same_session(&self, span: &Span) -> bool {
        self.session == span.session
    }

    pub(in crate::history) fn same_series(&self, span: &Span) -> bool {
        self.same_session(span) && self.basis == span.basis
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
        let prior = self.last.map(|v| v.map(|(_, n)| n));
        let Ok(floor) = span.advance_floor(self.floor, prior) else {
            return false;
        };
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
        self.floor = floor;
        self.last = last;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternating_sessions_continue_without_rebuilding_their_tails() {
        let mut appends = Appends::default();
        let step = |session, start| Span {
            session,
            basis: 1,
            start,
            end: start + 5,
            comparable: vec![(2, 3 * start, 3 * start + 15)],
            recovered: false,
        };
        let ids = [[1; 32], [2; 32]];
        for id in ids {
            appends.session(id).remember(Evidence {
                tail: Tail::new(&step(id, 0)).unwrap(),
                mixed: None,
            });
        }
        for start in [5, 10, 15] {
            for id in ids {
                // Model a fresh process between successive appends.
                appends = serde_json::from_slice(&serde_json::to_vec(&appends).unwrap()).unwrap();
                assert!(appends.session(id).extend(&step(id, start)));
            }
        }
        let mut overlapping = step(ids[0], 20);
        overlapping.comparable[0].1 = 59;
        assert!(!appends.session(ids[0]).extend(&overlapping));
        assert!(appends.session(ids[1]).extend(&step(ids[1], 20)));
    }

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
        let mut tail = Tail::new(&prior).unwrap();
        assert!(tail.covers_append(&prior, &next), "unbounded prefix scan");
        assert!(tail.extend(&next));

        // A newly reported 30 input appears to fit but contradicts an
        // earlier 40. Neither the fast path nor one neighbor can prove it.
        let sparse = segment(140, Some(30));
        assert!(!tail.covers_fields(&sparse));
        assert!(!tail.covers_append(&next, &sparse));
        let mut scan = Tail::new(&segment(80, Some(40))).unwrap();
        assert!(scan.extend(&prior));
        assert!(scan.extend(&next));
        assert!(!scan.extend(&sparse));
    }
}
