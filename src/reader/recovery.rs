//! Classify startup rows using the previous committed read and this scan's
//! existing-file boundary. Neither a timestamp nor a byte offset alone proves
//! an append during the interval.
use super::{Key, Source, guard};
use std::{
    fs::{File, Metadata},
    io,
    os::unix::fs::MetadataExt,
};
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

// A failed cursor transaction must not turn later appends into history.
// Keep only a keyed guard at the first observed end of the replacement.
pub(super) struct Boundary {
    device: u64,
    inode: u64,
    pub(super) end: u64,
    guard: Key,
}

impl Source {
    pub(super) fn stage_boundary(
        &mut self,
        file: &mut File,
        metadata: &Metadata,
        secret: &Key,
    ) -> io::Result<()> {
        if let Some(first) = &self.pending
            && first.device == metadata.dev()
            && first.inode == metadata.ino()
            && first.end <= metadata.len()
            && guard(file, first.end, secret)? == first.guard
        {
            return Ok(());
        }
        self.pending = Some(Boundary {
            device: metadata.dev(),
            inode: metadata.ino(),
            end: metadata.len(),
            guard: guard(file, metadata.len(), secret)?,
        });
        Ok(())
    }

    pub(super) fn boundary(&self) -> Option<u64> {
        self.pending.as_ref().map(|b| b.end).or(self.baseline)
    }

    // Prioritize resumes while recovering, so a newly copied file cannot
    // consume the original's session watermark or request identities first.
    pub(crate) fn resuming(&self) -> bool {
        self.cursor.recover_after.is_some()
            && self.baseline.is_none_or(|end| self.cursor.offset < end)
    }

    pub(super) fn recovery_credit(&self, prior: Option<(i64, u32)>, row: &[u8]) -> Credit {
        let Some(after) = prior else {
            return Credit::Baseline;
        };
        match crate::provider::observed(row).map(instant) {
            None => Credit::Undated,
            Some(t) if t >= after && t < instant(self.started) => Credit::Recovered,
            _ => Credit::OutsideWindow,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_between_resume_batches_cannot_claim_another_files_usage() -> crate::Result<()>
{
    use super::{BATCH, FileRole};
    use crate::{metrics::Metrics, provider::Agent, state::State};
    use opentelemetry::metrics::MeterProvider;
    use opentelemetry_sdk::metrics::SdkMeterProvider;
    use prometheus::{Encoder, Registry, TextEncoder};
    use std::fs;
    use time::format_description::well_known::Rfc3339;

    let dir = tempfile::tempdir()?;
    let mut state = State::open(&dir.path().join("state")).await?;
    let registry = Registry::new();
    let exporter = opentelemetry_prometheus::exporter()
        .with_registry(registry.clone())
        .without_units()
        .scope_info_enabled(false)
        .build()?;
    let sdk = SdkMeterProvider::builder().with_reader(exporter).build();
    let metrics = Metrics::new(&sdk.meter("test"), None, None);
    metrics.enable_source(Agent::Claude, false, true);

    let first = dir.path().join("first");
    let original = dir.path().join("original");
    for path in [&first, &original] {
        fs::write(path, "")?;
        let mut s = Source::new(Agent::Claude, path.clone(), "", &state.secret);
        assert!(s.poll(&mut state, &metrics, FileRole::Writer).await?);
    }

    // Control the rotation between polls instead of racing a background reader.
    let timestamp = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let row = format!(
        "{}\n",
        serde_json::json!({"type":"assistant","timestamp":timestamp,
        "requestId":"shared","message":{"id":"one","model":"demo","usage":{"output_tokens":80}}})
    );
    let batch = "{\"type\":\"ignored\"}\n".repeat(BATCH);
    fs::write(&first, batch.repeat(2))?;
    fs::write(&original, format!("{batch}{row}"))?;
    let mut replacement = Source::load(Agent::Claude, first.clone(), "", &mut state).await?;
    let mut source = Source::load(Agent::Claude, original, "", &mut state).await?;
    for s in [&mut replacement, &mut source] {
        assert!(!s.poll(&mut state, &metrics, FileRole::Writer).await?);
        assert!(s.resuming());
    }

    fs::rename(&first, dir.path().join("rotated"))?;
    fs::write(&first, row)?;
    let ready = replacement
        .poll(&mut state, &metrics, FileRole::Writer)
        .await?;
    assert!(source.poll(&mut state, &metrics, FileRole::Writer).await?);
    assert!(
        replacement
            .poll(&mut state, &metrics, FileRole::Writer)
            .await?
    );

    let mut bytes = Vec::new();
    TextEncoder::new().encode(&registry.gather(), &mut bytes)?;
    let samples = String::from_utf8(bytes)?;
    for expected in [
        r#"ai_recovered_tokens_total{agent="claude"} 80"#,
        r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#,
        r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
    ] {
        assert!(
            samples.lines().any(|line| line == expected),
            "missing {expected} in {samples}"
        );
    }
    assert!(!ready, "the replacement must yield to the original");
    Ok(())
}

#[cfg(test)]
mod boundaries {
    use super::*;
    use crate::{provider::Agent, reader::ReadMode};
    use std::{fs, io::Write, path::Path};

    fn row(id: &str) -> String {
        let value = serde_json::json!({"type":"assistant","requestId":id,"message":{
            "id":"m","usage":{"output_tokens":80},"content":"synthetic ☀"}});
        format!("{value}\n")
    }

    fn append(path: &Path, bytes: &[u8]) -> crate::Result<()> {
        fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(bytes)?;
        Ok(())
    }

    #[test]
    fn every_byte_split_keeps_an_unfinished_prefix_out_of_usage() -> crate::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source");
        let key = [0; 32];
        let first = row("first");
        for split in 0..first.len() {
            let (prefix, suffix) = first.as_bytes().split_at(split);
            fs::write(&path, prefix)?;
            let mut source = Source::new(Agent::Claude, path.clone(), "", &key);
            let live = || ReadMode::Live { quota: false };
            let (c, batch, _) = source.read(&key, live())?;
            assert_eq!(batch.rows, 0, "split {split}");
            source.resume(c);
            append(&path, suffix)?;
            append(&path, row("second").as_bytes())?;
            let (c, batch, done) = source.read(&key, live())?;
            assert!(done && !batch.unread, "split {split}");
            let credited = batch
                .usage
                .iter()
                .filter(|(_, c)| *c == Credit::Live)
                .map(|(usage, _)| usage.tokens.accounted())
                .sum::<u64>();
            assert_eq!(credited, if split == 0 { 160 } else { 80 }, "split {split}");
            source.resume(c);
            assert_eq!(source.read(&key, live())?.1.rows, 0, "split {split}");
        }
        Ok(())
    }

    #[test]
    fn byte_and_row_limits_preserve_the_next_complete_record() -> crate::Result<()> {
        use crate::reader::{BATCH, LIMIT, READ_AHEAD};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source");
        let key = [0; 32];
        for size in [
            READ_AHEAD - 1,
            READ_AHEAD,
            READ_AHEAD + 1,
            LIMIT,
            LIMIT + 1,
            LIMIT * 2,
        ] {
            let mut contents = b"{}\n".repeat(BATCH);
            let mut padded = row("edge").trim_end().as_bytes().to_vec();
            padded.resize(size - 1, b' ');
            padded.push(b'\n');
            contents.extend(padded);
            contents.extend(row("next").as_bytes());
            fs::write(&path, &contents)?;
            let mut source = Source::new(Agent::Claude, path.clone(), "", &key);
            let (cursor, batch, done) = source.read(&key, ReadMode::History)?;
            assert_eq!(batch.rows, BATCH as u64);
            assert!(!done && batch.unread);
            source.resume(cursor);
            let mut observed = (0, 0, 0);
            loop {
                let (cursor, batch, done) = source.read(&key, ReadMode::History)?;
                assert!(cursor.offset > source.cursor.offset, "stalled at {size}");
                observed.0 += batch.rows;
                observed.1 += batch.huge;
                observed.2 += batch.usage.len();
                source.resume(cursor);
                if done {
                    assert!(!batch.unread);
                    break;
                }
            }
            assert_eq!(
                observed,
                if size > LIMIT { (2, 1, 1) } else { (2, 0, 2) },
                "{size}"
            );
            assert_eq!(source.cursor.offset, contents.len() as u64);
        }
        Ok(())
    }

    #[test]
    fn failed_attempt_cannot_lend_its_boundary_to_a_rewrite_or_another_inode() -> crate::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("source");
        let key = [0; 32];
        for replacement in ["rewrite", "new-file"] {
            let mut source = Source::new(Agent::Claude, path.clone(), "", &key);
            let live = || ReadMode::Live { quota: false };
            fs::write(&path, row("old"))?;
            // Discard the candidate cursor as if the transaction failed.
            let _ = source.read(&key, live())?;
            if replacement == "new-file" {
                fs::rename(&path, dir.path().join("old"))?;
                fs::write(&path, row("old"))?;
            } else {
                fs::write(&path, row("new"))?;
            }
            append(&path, row("history").as_bytes())?;
            let (cursor, batch, _) = source.read(&key, live())?;
            assert_eq!(batch.usage.len(), 2);
            assert!(
                batch.usage.iter().all(|(_, c)| *c == Credit::Baseline),
                "{replacement}"
            );
            source.resume(cursor);
            append(&path, row("fresh").as_bytes())?;
            let (_, batch, _) = source.read(&key, live())?;
            assert!(
                matches!(batch.usage.as_slice(), [(_, Credit::Live)]),
                "{replacement}"
            );
        }
        Ok(())
    }
}
