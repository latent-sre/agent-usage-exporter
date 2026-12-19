//! Compare copies that use different primary cumulative fields.
use super::{AnyConnection, Fact, Result, hex};
use crate::tokens::{COUNTERS, Span};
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
            return earlier
                .bounds()
                .into_iter()
                .zip(later.bounds())
                .any(|((lo, hi), (start, end))| exceeds(hi.or(lo), start.or(end)));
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
    Ok(matches!(
        compare(db, scope, id, span, check).await?,
        Placement::Conflict
    ))
}

pub(super) enum Placement {
    SingleBasis,
    MixedBasis,
    Conflict,
}

pub(super) async fn compare(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    check: Check,
) -> Result<Placement> {
    if ordered_conflict(db, scope, id, span, check).await? {
        return Ok(Placement::Conflict);
    }
    let mut placement = Placement::SingleBasis;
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
        placement = Placement::MixedBasis;
        let (basis, begin, end, payload) = row?;
        let fact: Fact = serde_json::from_str(&payload)?;
        let prior = reservation(&fact, span, (basis, begin, end));
        // A guard from an older revision may lack comparable coordinates.
        // Its primary coordinates remain authoritative for this interval.
        if let Some(prior) = prior {
            if overlaps(span, prior) {
                return Ok(Placement::Conflict);
            }
        } else if ranges(span)
            .find(|r| r.0 == basis)
            .is_none_or(|(_, a, b)| a < end && begin < b)
        {
            return Ok(Placement::Conflict);
        }
    }
    Ok(placement)
}

pub(super) enum Coverage {
    // Send new intervals and exact matches through the same revision checks.
    Compare,
    Reserved,
    Conflict,
}

fn exceeds(left: Option<u64>, right: Option<u64>) -> bool {
    left.zip(right).is_some_and(|(a, b)| a > b)
}

// A fixed total fixes every component. A fixed input or output only fixes
// that parent's own subtotals and remainder. Independent fields can grow.
fn fixed(basis: i64, field: usize) -> bool {
    basis == 0 || matches!((basis, field), (1, 5 | 7) | (2, 3 | 4 | 6))
}

// Last known value of each counter in an ordered run of reservations. Keep
// the position as well as the value so touching endpoints must agree.
pub(super) struct Tail {
    session: crate::provider::Key,
    basis: i64,
    end: i64,
    last: [Option<(i64, u64)>; COUNTERS],
}

impl Tail {
    pub(super) fn new(span: &Span) -> Self {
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

    pub(super) fn same_series(&self, span: &Span) -> bool {
        self.session == span.session && self.basis == span.basis
    }

    // A verifier has seen every preceding guard, whereas the import shortcut
    // only covers counters seen since its last full database comparison.
    pub(super) fn extend(&mut self, span: &Span, check: Check) -> bool {
        if !self.same_series(span) || span.start < self.end {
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

// Compare all pairs of observed endpoints in their primary counter order.
// At a component plateau independent counters can advance between adjacent
// intervals. Inside a reservation, the outside edges must still enclose the
// candidate on every known coordinate.
pub(super) fn inconsistent(a: &Span, b: &Span) -> bool {
    let exact = (a.start, a.end) == (b.start, b.end);
    a.bounds()
        .into_iter()
        .zip(b.bounds())
        .enumerate()
        .any(|(field, ((lo, hi), (start, end)))| {
            let shared = exact || fixed(a.basis, field);
            let disagrees = |x, y, u, v| {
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

fn outside_reservation(span: &Span, prior: &Span, cursor: i64) -> bool {
    let first = cursor == span.start;
    let last = prior.end >= span.end;
    span.bounds()
        .into_iter()
        .zip(prior.bounds())
        .any(|((lo, hi), (start, end))| first && exceeds(start, lo) || last && exceeds(hi, end))
}

// A Claude request can have several dated content fragments. A correction
// can settle their output count, but cannot fill a missing timestamp.
#[derive(Default)]
pub(super) struct FragmentTimes(Option<(i64, i64)>);

impl FragmentTimes {
    pub(super) fn of(fact: &Fact) -> Self {
        Self(fact.at.and_then(|end| {
            let start = fact.interval_start.unwrap_or(end);
            (start <= end).then_some((start, end))
        }))
    }

    pub(super) fn include(&mut self, fact: &Fact) {
        self.0 = self
            .0
            .zip(Self::of(fact).0)
            .map(|((a, b), (c, d))| (a.min(c), b.max(d)));
    }

    pub(super) fn apply(self, fact: &mut Fact) {
        fact.at = self.0.map(|(_, last)| last);
        fact.interval_start = self
            .0
            .and_then(|(first, last)| (first < last).then_some(first));
    }
}

pub(super) fn merge_fragments(known: &Fact, incoming: &Fact) -> Option<Fact> {
    if known.agent != crate::provider::Agent::Claude || known.deleted || known.span.is_some() {
        return None;
    }
    let mut merged = incoming.clone();
    merged.at = known.at;
    merged.interval_start = known.interval_start;
    if &merged != known {
        return None;
    }
    let mut times = FragmentTimes::of(known);
    times.include(incoming);
    times.0?;
    times.apply(&mut merged);
    Some(merged)
}

// Equal revisions may supplement service evidence. Only an original
// observation can also supply missing endpoints of the same token span.
pub(super) fn merge_replay(known: &Fact, incoming: &Fact, revision: i64) -> Option<Fact> {
    if known.agent == crate::provider::Agent::Claude {
        return merge_fragments(known, incoming);
    }
    let mut merged = incoming.clone();
    // Route evidence is independent of quantity. An older copy may lack
    // the field. Contradictory routes stay unknown across future retries.
    let route = crate::provider::Service::merge(known.provider, incoming.provider);
    merged.provider = known.provider;
    // Only a matching OpenCode step may fill older whole-second precision.
    // Two distinct exact starts are separate incarnations of the same ID.
    let mut created = known.opencode_created_ms;
    if known.agent == crate::provider::Agent::Opencode {
        if let (Some(a), Some(b)) = (created, incoming.opencode_created_ms)
            && a != b
        {
            return None;
        }
        if known.interval_start == incoming.interval_start {
            created = created.or(incoming.opencode_created_ms);
        } else if known.interval_start.is_some() && incoming.interval_start.is_some() {
            return None;
        } else {
            created = None;
        }
        merged.opencode_created_ms = known.opencode_created_ms;
    }
    // A compatible copy can widen the possible Codex time interval after
    // a correction. Its corrected quantities and guards must still agree.
    if revision == 1 {
        merged.span.clone_from(&known.span);
    }
    if revision == 1 || known.agent == crate::provider::Agent::Codex {
        merged.interval_start = known.interval_start;
    }
    if &merged != known {
        return None;
    }
    merged.provider = route;
    merged.opencode_created_ms = created;
    merged.interval_start = known.interval_start.min(incoming.interval_start);
    if revision > 1 {
        return Some(merged);
    }
    merged.span = match (&known.span, &incoming.span) {
        (Some(a), Some(b)) => Some(merge_span(a, b)?),
        (None, None) if known.agent == crate::provider::Agent::Opencode => None,
        _ => return None,
    };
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
    // A union of two valid sparse readings can itself be impossible.
    // Apply the same snapshot and delta validation as ordinary ingestion.
    span.validate().ok()?;
    Some(span)
}

// A gap on one field does not prove separation on another. Seek outwards
// from the candidate until we have seen each of its known counters. Sparse
// neighbors can lack the very counter that would disclose a double credit.
async fn ordered_conflict(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    check: Check,
) -> Result<bool> {
    if span.comparable.is_empty() {
        return Ok(false);
    }
    let session = hex(span.session);
    let observed = span.bounds().map(|(a, b)| a.is_some() || b.is_some());
    let before = "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
         JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish<=$4 AND s.event_id<>$5 AND e.conflicted<=$6
         ORDER BY s.finish DESC LIMIT $7";
    let after = "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
         JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>$4 AND s.event_id<>$5 AND e.conflicted<=$6
         ORDER BY s.finish LIMIT $7";
    for (sql, mut edge) in [(before, span.start), (after, span.end)] {
        let mut needed = observed;
        // Limit the result on the server too. Almost all reads need one
        // neighbor. Page past sparse guards without materializing a session.
        let mut limit = 1_i64;
        while needed.contains(&true) {
            let rows: Vec<(i64, i64, String)> = sqlx::query_as(sql)
                .bind(scope)
                .bind(&session)
                .bind(span.basis)
                .bind(edge)
                .bind(id)
                .bind(i64::from(matches!(check, Check::Admission)))
                .bind(limit)
                .fetch_all(&mut *db)
                .await?;
            if rows.is_empty() {
                break;
            }
            let complete = rows.len() < limit as usize;
            for (start, end, payload) in rows {
                if start >= end {
                    return Err("invalid interval guard".into());
                }
                edge = if end <= span.start { start } else { end };
                let fact: Fact = serde_json::from_str(&payload)?;
                let Some(other) = reservation(&fact, span, (span.basis, start, end)) else {
                    continue;
                };
                if inconsistent(span, other) {
                    return Ok(true);
                }
                for (required, (lo, hi)) in needed.iter_mut().zip(other.bounds()) {
                    *required &= lo.is_none() && hi.is_none();
                }
                if !needed.contains(&true) {
                    break;
                }
            }
            if complete {
                break;
            }
            limit = 64;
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
            && (inconsistent(span, prior) || outside_reservation(span, prior, cursor))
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

#[cfg(test)]
#[test]
fn legacy_opencode_replay_can_fill_creation_precision_once() {
    let old: Fact = serde_json::from_value(serde_json::json!({
        "agent":"opencode","model":"Gpt5","provider":"openai",
        "at":3,"interval_start":2,"tokens":{"output":50},
        "parser":1,"deleted":false
    }))
    .unwrap();
    let mut newer = old.clone();
    newer.opencode_created_ms = Some(2123);
    for revision in [1, 2] {
        let merged = merge_replay(&old, &newer, revision).unwrap();
        assert!(merged == newer);
        assert!(merge_replay(&newer, &old, revision).as_ref() == Some(&newer));
        let mut other = newer.clone();
        other.opencode_created_ms = Some(2222);
        assert!(merge_replay(&newer, &other, revision).is_none());
    }
}
