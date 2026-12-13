//! Classify startup rows using the previous committed read and this scan's
//! existing-file boundary. Neither a timestamp nor a byte offset alone proves
//! an append during the interval.
use super::Source;
use time::OffsetDateTime;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Credit {
    Live,
    Baseline,
    Recovered,
    Undated,
    OutsideWindow,
}

pub(super) fn instant(t: OffsetDateTime) -> (i64, u32) {
    (t.unix_timestamp(), t.nanosecond())
}

impl Source {
    // Prioritize resumes while recovering, so a newly copied file cannot
    // consume the original's session watermark or request identities first.
    pub(crate) fn resuming(&self) -> bool {
        self.cursor.recover_after.is_some()
            && self.baseline.is_none_or(|end| self.cursor.offset < end)
    }

    pub(super) fn credit(
        &self,
        live: bool,
        prior: Option<(i64, u32)>,
        in_prefix: bool,
        row: &[u8],
    ) -> Credit {
        if live {
            return Credit::Live;
        }
        let Some(after) = prior.filter(|_| in_prefix) else {
            return Credit::Baseline;
        };
        match crate::provider::observed(row).map(instant) {
            None => Credit::Undated,
            Some(t) if t >= after && t < instant(self.started) => Credit::Recovered,
            _ => Credit::OutsideWindow,
        }
    }
}
