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
    for (basis, start, end) in ranges(a) {
        if let Some((_, lo, hi)) = ranges(b).find(|r| r.0 == basis) {
            if start < hi && lo < end {
                return true;
            }
            // This shared range orders the two observations. Every other
            // known counter, including each residual, must respect that order.
            let (earlier, later) = if end <= lo { (a, b) } else { (b, a) };
            return bounds(earlier)
                .into_iter()
                .zip(bounds(later))
                .any(|((_, end), (start, _))| exceeds(end, start));
        }
    }
    true
}

// Admission honors every prior reservation. When verifying two existing
// events, a quarantined neighbor cannot invalidate the surviving credit.
#[derive(Clone, Copy)]
pub(super) enum Check {
    Admission,
    Verification,
}

pub(super) async fn conflicts(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    check: Check,
) -> Result<bool> {
    Ok(adjacent_conflict(db, scope, id, span, check).await?
        || cross_basis_overlap(db, scope, id, span, check).await?)
}

async fn cross_basis_overlap(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    check: Check,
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
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis IN ($3,$4) AND s.event_id<>$5 AND e.conflicted<=$6",
    )
    .bind(scope)
    .bind(&session)
    .bind(other.0)
    .bind(other.1)
    .bind(id)
    .bind(i64::from(matches!(check, Check::Admission)))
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

// The two residuals are cumulative too. Cache reads cannot advance faster
// than input, and reasoning cannot advance faster than output. Missing
// operands give no evidence. Derived fields never become reservation keys.
fn bounds(span: &Span) -> [(i64, i64); 8] {
    let mut fields = [(-1, -1); 8];
    for (basis, start, end) in coordinates(span) {
        if let Some(field) = fields.get_mut(basis as usize) {
            *field = (start, end);
        }
    }
    let residual = |parent: i64, part: i64| {
        if parent >= part && part >= 0 {
            parent - part
        } else {
            -1
        }
    };
    for (parent, part, target) in [(2, 3, 6), (1, 5, 7)] {
        let (a, b) = fields[parent];
        let (c, d) = fields[part];
        fields[target] = (residual(a, c), residual(b, d));
    }
    fields
}

fn exceeds(left: i64, right: i64) -> bool {
    right >= 0 && left > right
}

// Compare all pairs of observed endpoints in their primary counter order.
// At a component plateau independent counters can advance between adjacent
// intervals. Inside a reservation, the outside edges must still enclose the
// candidate on every known coordinate.
pub(super) fn inconsistent(a: &Span, b: &Span) -> bool {
    let exact = (a.start, a.end) == (b.start, b.end);
    bounds(a)
        .into_iter()
        .zip(bounds(b))
        .enumerate()
        .any(|(field, ((lo, hi), (start, end)))| {
            let shared =
                a.basis == 0 || exact || matches!((a.basis, field), (1, 5 | 7) | (2, 3 | 4 | 6));
            let disagrees = |x: i64, y: i64, u: i64, v: i64| {
                (x < y || x == y && shared) && exceeds(u, v)
                    || (x > y || x == y && shared) && exceeds(v, u)
            };
            disagrees(a.start, b.start, lo, start)
                || disagrees(a.end, b.end, hi, end)
                || disagrees(a.end, b.start, hi, start)
                || disagrees(b.end, a.start, end, lo)
                || a.end == b.start && exceeds(hi, start)
                || b.end == a.start && exceeds(end, lo)
        })
}

fn outside_reservation(span: &Span, prior: &Span, first: bool, last: bool) -> bool {
    bounds(span)
        .into_iter()
        .zip(bounds(prior))
        .any(|((lo, hi), (start, end))| first && exceeds(start, lo) || last && exceeds(hi, end))
}

// Only a retry of the very same contribution can supply extra evidence.
// Keep both one-sided readings if a later copy fills in the missing side.
pub(super) fn merge_replay(known: &Fact, incoming: &Fact) -> Option<Fact> {
    let (Some(a), Some(b)) = (&known.span, &incoming.span) else {
        return None;
    };
    let mut merged = incoming.clone();
    merged.span.clone_from(&known.span);
    if &merged != known {
        return None;
    }
    merged.span = Some(merge_span(a, b)?);
    Some(merged)
}

pub(super) fn merge_span(a: &Span, b: &Span) -> Option<Span> {
    if (a.session, a.basis, a.start, a.end) != (b.session, b.basis, b.start, b.end)
        || inconsistent(a, b)
    {
        return None;
    }
    let mut span = a.clone();
    for &(field, start, end) in &b.comparable {
        if let Some((_, lo, hi)) = span.comparable.iter_mut().find(|c| c.0 == field) {
            if *lo < 0 {
                *lo = start;
            }
            if *hi < 0 {
                *hi = end;
            }
        } else {
            span.comparable.push((field, start, end));
        }
    }
    span.comparable.sort_unstable_by_key(|c| c.0);
    let fields = bounds(&span);
    // Validate both combined snapshots and the increment. Two sparse
    // observations can each fit the total while their union exceeds it.
    let fits =
        |total: i64, input: i64, output: i64| total < 0 || input.max(0) <= total - output.max(0);
    let delta = |(a, b): (i64, i64)| if a < 0 || b < 0 { -1 } else { b - a };
    let (total, output, input, cached, reasoning) =
        (fields[0], fields[1], fields[2], fields[3], fields[5]);
    // A known subtotal supplies a lower bound even when its parent is missing.
    if !fits(total.0, input.0.max(cached.0), output.0.max(reasoning.0))
        || !fits(total.1, input.1.max(cached.1), output.1.max(reasoning.1))
        || !fits(
            delta(total),
            delta(input).max(delta(cached)),
            delta(output).max(delta(reasoning)),
        )
    {
        return None;
    }
    for (parent, part) in [(2, 3), (1, 5)] {
        let (lo, hi) = fields[parent];
        let (start, end) = fields[part];
        if exceeds(start, lo) || exceeds(end, hi) {
            return None;
        }
    }
    if fields.into_iter().any(|(lo, hi)| exceeds(lo, hi)) {
        return None;
    }
    Some(span)
}

// Independent import windows and offline writers have separate checkpoints.
// Their first shared view of a boundary can be the reservation transaction.
// Guards are disjoint and indexed by finish, so at most two rows can touch.
async fn adjacent_conflict(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    check: Check,
) -> Result<bool> {
    if span.comparable.is_empty() {
        return Ok(false);
    }
    let neighbors: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
         JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>=$4 AND s.event_id<>$5 AND e.conflicted<=$6
         ORDER BY s.finish LIMIT 2",
    )
    .bind(scope)
    .bind(hex(span.session))
    .bind(span.basis)
    .bind(span.start)
    .bind(id)
    .bind(i64::from(matches!(check, Check::Admission)))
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
        if let Some(prior) = reservation(&fact, span, (span.basis, begin, end))
            && (inconsistent(span, prior)
                || outside_reservation(span, prior, cursor == span.start, end >= span.end))
        {
            return Ok(Coverage::Conflict);
        }
        if rev == 1 && !fact.deleted {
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
