//! Compare copies that use different primary cumulative fields.
use super::{AnyConnection, Fact, Result, hex};
use crate::tokens::Span;
use tokio_stream::StreamExt;

fn coordinates(span: &Span) -> impl Iterator<Item = (i64, i64, i64)> + '_ {
    std::iter::once((span.basis, span.start, span.end)).chain(span.comparable.iter().copied())
}

// A common subtotal or stationary field cannot prove two copies are disjoint.
fn ranges(span: &Span) -> impl Iterator<Item = (i64, i64, i64)> + '_ {
    coordinates(span).filter(|&(basis, start, end)| basis <= 2 && start >= 0 && end > start)
}

fn reservation<'a>(fact: &'a Fact, span: &Span, bounds: (i64, i64, i64)) -> Option<&'a Span> {
    fact.span
        .iter()
        .chain(fact.retained.iter().flatten())
        .find(|prior| {
            prior.session == span.session && (prior.basis, prior.start, prior.end) == bounds
        })
}

// Disjoint endpoints on a shared field establish separation. Without
// comparable evidence we cannot safely credit a second copy.
fn overlaps(a: &Span, b: &Span) -> bool {
    let mut shared = false;
    for (basis, start, end) in ranges(a) {
        if let Some((_, lo, hi)) = ranges(b).find(|r| r.0 == basis) {
            shared = true;
            if start < hi && lo < end {
                return true;
            }
        }
    }
    !shared
}

pub(super) async fn cross_basis_overlap(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
) -> Result<bool> {
    // The normal single-basis case only probes two empty index ranges.
    // Stream the exceptional mixed case to bound memory on long sessions.
    let session = hex(span.session);
    let other = [(1i64, 2i64), (0, 2), (0, 1)]
        .get(usize::try_from(span.basis)?)
        .copied()
        .ok_or("unknown basis")?;
    let mut rows = sqlx::query_as::<_, (i64, i64, i64, String)>(
        "SELECT s.basis,s.begin_at,s.finish,e.payload FROM aue_spans s
         JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis IN ($3,$4) AND s.event_id<>$5",
    )
    .bind(scope)
    .bind(&session)
    .bind(other.0)
    .bind(other.1)
    .bind(id)
    .fetch(db);
    while let Some(row) = rows.next().await {
        let (basis, begin, end, payload) = row?;
        let fact: Fact = serde_json::from_str(&payload)?;
        let prior = reservation(&fact, span, (basis, begin, end));
        // A guard from an older revision may lack comparable coordinates.
        // Its primary coordinates remain authoritative for this interval.
        if let Some(prior) = prior {
            if overlaps(span, prior) {
                return Ok(true);
            }
        } else if ranges(span)
            .find(|r| r.0 == basis)
            .is_none_or(|(_, a, b)| a < end && begin < b)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) enum Coverage {
    // Send new intervals and exact matches through the same revision checks.
    Compare,
    Reserved,
    Conflict,
}

// Adjacent copies may split or combine observations. At every shared
// boundary, the corresponding cumulative coordinates must agree. Between
// boundaries they must remain monotonic.
pub(super) fn inconsistent(a: &Span, b: &Span) -> bool {
    use std::cmp::Ordering;
    fn disagrees(order: Ordering, u: i64, v: i64, shared: bool) -> bool {
        if u < 0 || v < 0 {
            return false;
        }
        match order {
            Ordering::Less => u > v,
            Ordering::Equal => shared && u != v,
            Ordering::Greater => u < v,
        }
    }
    coordinates(a).any(|(basis, lo, hi)| {
        // Input can advance at a fixed output count and vice versa. Only
        // total identifies a boundary across both independent classes.
        // Exact replays must still agree on every observed coordinate.
        let shared = a.basis == 0
            || (a.start, a.end) == (b.start, b.end)
            || matches!((a.basis, basis), (1, 5) | (2, 3 | 4));
        // For a component plateau the earlier end can precede the later
        // start, but their other counters must never go backwards.
        let end_to_start = |end: i64, start: i64| {
            let order = end.cmp(&start);
            if shared {
                order
            } else {
                order.then(Ordering::Less)
            }
        };
        coordinates(b).any(|(other, start, end)| {
            basis == other
                && (disagrees(a.start.cmp(&b.start), lo, start, shared)
                    || disagrees(a.end.cmp(&b.end), hi, end, shared)
                    || disagrees(end_to_start(a.end, b.start), hi, start, shared)
                    || disagrees(end_to_start(b.end, a.start), end, lo, shared))
        })
    })
}

// Independent import windows and offline writers have separate checkpoints.
// Their first shared view of a boundary can be the reservation transaction.
// Guards are disjoint and indexed by finish, so at most two rows can touch.
pub(super) async fn adjacent_conflict(
    db: &mut AnyConnection,
    scope: &str,
    span: &Span,
) -> Result<bool> {
    if span.comparable.is_empty() {
        return Ok(false);
    }
    let neighbors: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
         JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>=$4
         ORDER BY s.finish LIMIT 2",
    )
    .bind(scope)
    .bind(hex(span.session))
    .bind(span.basis)
    .bind(span.start)
    .fetch_all(db)
    .await?;
    for (start, end, payload) in neighbors {
        if end == span.start || start == span.end {
            let fact: Fact = serde_json::from_str(&payload)?;
            if reservation(&fact, span, (span.basis, start, end))
                .is_some_and(|other| inconsistent(span, other))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// Follow consecutive reservations by their indexed right endpoints. A
// reservation prevents another credit, but cannot establish equality by itself.
pub(super) async fn coverage(
    db: &mut AnyConnection,
    scope: &str,
    span: &Span,
    tokens: &super::Tokens,
) -> Result<Coverage> {
    let session = hex(span.session);
    let mut cursor = span.start;
    let mut aligned = true;
    let mut subtotals = [Some(0u64); 7];
    loop {
        let next: Option<(i64, i64, i64, String)> = sqlx::query_as(
            "SELECT s.begin_at,s.finish,e.revision,e.payload FROM aue_spans s
             JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
             WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>$4
             ORDER BY s.finish LIMIT 1",
        )
        .bind(scope)
        .bind(&session)
        .bind(span.basis)
        .bind(cursor)
        .fetch_optional(&mut *db)
        .await?;
        let Some((begin, end, rev, payload)) = next.filter(|(begin, ..)| *begin <= span.end) else {
            return Ok(if cursor == span.start {
                Coverage::Compare
            } else {
                Coverage::Conflict
            });
        };
        if begin == span.start && end == span.end {
            return Ok(Coverage::Compare);
        }
        let fact: Fact = serde_json::from_str(&payload)?;
        if begin > cursor {
            // A gap after partial overlap is always a conflict. A new prefix
            // adjoining a reserved tail must agree on their shared boundary.
            if cursor != span.start || begin != span.end {
                return Ok(Coverage::Conflict);
            }
            let tail = reservation(&fact, span, (span.basis, begin, end));
            return Ok(if tail.is_some_and(|prior| inconsistent(span, prior)) {
                Coverage::Conflict
            } else {
                Coverage::Compare
            });
        }
        // Corrections can replace the original breakdown. Deletions retain
        // only interval evidence. Neither is a source for class arithmetic.
        if rev == 1 && !fact.deleted {
            if let Some(prior) = fact.span.as_ref()
                && inconsistent(span, prior)
            {
                return Ok(Coverage::Conflict);
            }
            for (sum, (_, n)) in subtotals.iter_mut().zip(fact.tokens.classified()) {
                *sum = sum.zip(n).and_then(|(a, b)| a.checked_add(b));
            }
        } else {
            subtotals.fill(None);
        }
        aligned &= begin == cursor;
        if end >= span.end {
            // The whole must match a known sum. A subset cannot contain
            // more of a known class than the enclosing reservations.
            aligned &= end == span.end;
            if subtotals
                .into_iter()
                .zip(tokens.classified())
                .any(|(sum, (_, n))| {
                    sum.zip(n)
                        .is_some_and(|(a, b)| b > a || (aligned && b != a))
                })
            {
                return Ok(Coverage::Conflict);
            }
            return Ok(Coverage::Reserved);
        }
        cursor = end;
    }
}
