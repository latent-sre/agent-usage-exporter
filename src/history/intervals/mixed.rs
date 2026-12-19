//! Merge active intervals when a session uses several primary counters.
//! Admission and verification apply the same checks to the same projections.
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
}

impl Series {
    fn new(basis: i64) -> Self {
        Self {
            basis,
            after: 0,
            done: false,
            page: VecDeque::new(),
        }
    }

    async fn next(
        &mut self,
        db: &mut AnyConnection,
        scope: &str,
        session: &str,
        exclude: Option<&str>,
    ) -> Result<Option<Span>> {
        while self.page.is_empty() && !self.done {
            let rows: Vec<(i64, i64, String)> = sqlx::query_as(
                "SELECT s.begin_at,s.finish,e.payload FROM aue_spans s
                 JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
                 WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=$3 AND s.finish>$4
                   AND e.conflicted=0 AND e.deleted=0 AND (s.event_id<>$5 OR $5 IS NULL)
                 ORDER BY s.finish LIMIT 256",
            )
            .bind(scope)
            .bind(session)
            .bind(self.basis)
            .bind(self.after)
            .bind(exclude)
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
}

// Keep at most one page per primary field, plus the proposed revision.
// When replacing an event, skip its old projection in all three streams.
pub(in crate::history) async fn ordered_credits(
    db: &mut AnyConnection,
    scope: &str,
    session: &str,
    candidate: Option<(&str, &Span)>,
) -> Result<Option<Earlier>> {
    let exclude = candidate.map(|(id, _)| id);
    let mut series = [Series::new(0), Series::new(1), Series::new(2)];
    let mut heads = [None, None, None, candidate.map(|(_, span)| span.clone())];
    for (stream, slot) in series.iter_mut().zip(&mut heads) {
        *slot = stream.next(db, scope, session, exclude).await?;
    }

    let mut earlier = Earlier::default();
    loop {
        let mut next = None;
        for (index, head) in heads.iter().enumerate() {
            let Some(span) = head else {
                continue;
            };
            if let Some((_, other)) = next {
                match first(other, span) {
                    Some(First::Left) => continue,
                    Some(First::Right) => {}
                    None => return Ok(None),
                }
            }
            next = Some((index, span));
        }
        let Some((index, span)) = next else {
            return Ok(Some(earlier));
        };
        if !earlier.precedes(span) {
            return Ok(None);
        }
        earlier.add(span);
        heads[index] = if let Some(stream) = series.get_mut(index) {
            stream.next(db, scope, session, exclude).await?
        } else {
            None
        };
    }
}
