//! Compare copies that use different primary cumulative fields.
use super::{AnyConnection, Fact, Result, hex};
use crate::tokens::Span;
use tokio_stream::StreamExt;

fn ranges(span: &Span) -> impl Iterator<Item = (i64, i64, i64)> + '_ {
    std::iter::once((span.basis, span.start, span.end)).chain(span.comparable.iter().copied())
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
        let prior = fact
            .span
            .iter()
            .chain(fact.retained.iter().flatten())
            .find(|prior| {
                (prior.basis, prior.start, prior.end) == (basis, begin, end)
                    && prior.session == span.session
            });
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
    New,
    Reserved,
    Partial,
}

// Follow consecutive reservations by their indexed right endpoints. A copy
// can split one interval into many or combine several adjacent intervals.
// Only a gap leaves the accounting date or token breakdown uncertain.
pub(super) async fn coverage(db: &mut AnyConnection, scope: &str, span: &Span) -> Result<Coverage> {
    let session = hex(span.session);
    let mut cursor = span.start;
    loop {
        let next: Option<(i64, i64)> = sqlx::query_as(
            "SELECT begin_at,finish FROM aue_spans WHERE scope=$1 AND session_id=$2
             AND basis=$3 AND finish>$4 ORDER BY finish LIMIT 1",
        )
        .bind(scope)
        .bind(&session)
        .bind(span.basis)
        .bind(cursor)
        .fetch_optional(&mut *db)
        .await?;
        match next {
            Some((begin, end)) if begin <= cursor => {
                if end >= span.end {
                    return Ok(Coverage::Reserved);
                }
                cursor = end;
            }
            _ if cursor != span.start => return Ok(Coverage::Partial),
            Some((begin, _)) if begin < span.end => return Ok(Coverage::Partial),
            _ => return Ok(Coverage::New),
        }
    }
}
