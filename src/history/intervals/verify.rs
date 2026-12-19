//! Cross-check older credited projections when a session switches the
//! counter used to order reservations. Single-basis sessions need no queries.
use super::{AnyConnection, Fact, First, Result, Span, append::Earlier, first, hex};
use std::collections::VecDeque;

// A correction can leave a reservation on a previous basis or cover
// less than its original guard. Compare only the selected observation.
pub(in crate::history) fn selects(
    span: &Span,
    session: &str,
    basis: i64,
    start: i64,
    end: i64,
) -> bool {
    span.basis == basis && start <= span.start && span.end <= end && hex(span.session) == session
}

struct Series {
    basis: i64,
    after: i64,
    done: bool,
    page: VecDeque<Span>,
    seen: Earlier,
}

impl Series {
    fn new(basis: i64) -> Self {
        Self {
            basis,
            after: 0,
            done: false,
            page: VecDeque::new(),
            seen: Earlier::new(),
        }
    }

    async fn next(
        &mut self,
        db: &mut AnyConnection,
        scope: &str,
        session: &str,
    ) -> Result<Option<Span>> {
        while self.page.is_empty() && !self.done {
            let rows: Vec<(i64, i64, String)> = sqlx::query_as(
                "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
                 JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
                 WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>$4
                   AND e.conflicted=0 AND e.deleted=0
                 ORDER BY s.finish LIMIT 256",
            )
            .bind(scope)
            .bind(session)
            .bind(self.basis)
            .bind(self.after)
            .fetch_all(&mut *db)
            .await?;
            self.done = rows.len() < 256;
            for (start, end, payload) in rows {
                self.after = end;
                let fact: Fact = serde_json::from_str(&payload)?;
                if let Some(span) = fact.span
                    && selects(&span, session, self.basis, start, end)
                {
                    self.page.push_back(span);
                }
            }
        }
        Ok(self.page.pop_front())
    }

    async fn permits(
        &self,
        db: &mut AnyConnection,
        scope: &str,
        session: &str,
        candidate: &Span,
    ) -> Result<bool> {
        if self.seen.precedes(candidate) {
            return Ok(true);
        }
        // Different pairs can share different counters. Failure to prove
        // their order with one common counter is not itself a contradiction.
        let mut rows = Self::new(self.basis);
        while let Some(other) = rows.next(db, scope, session).await? {
            if first(&other, candidate).is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

// Merge two indexed streams. Each item must agree with everything already
// consumed from its peer. Memory stays bounded independently of session size.
pub(in crate::history) async fn consistent_bases(
    db: &mut AnyConnection,
    scope: &str,
    session: &str,
    basis: i64,
) -> Result<bool> {
    if !matches!(basis, 1 | 2) {
        return Err("unknown secondary basis".into());
    }
    for lower in 0..basis {
        let mut left = Series::new(lower);
        let mut a = left.next(db, scope, session).await?;
        if a.is_none() {
            continue;
        }
        let mut right = Series::new(basis);
        let mut b = right.next(db, scope, session).await?;
        loop {
            let (prior, peer, head) = match (&a, &b) {
                (Some(x), Some(y)) => match first(x, y) {
                    Some(First::Left) => (&mut left, &right, &mut a),
                    Some(First::Right) => (&mut right, &left, &mut b),
                    None => return Ok(false),
                },
                (Some(_), None) => (&mut left, &right, &mut a),
                (None, Some(_)) => (&mut right, &left, &mut b),
                (None, None) => break,
            };
            let span = head.take().ok_or("missing active interval")?;
            if !peer.permits(db, scope, session, &span).await? {
                return Ok(false);
            }
            prior.seen.add(&span);
            *head = prior.next(db, scope, session).await?;
        }
    }
    Ok(true)
}
