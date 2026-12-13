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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_between_resume_batches_cannot_claim_another_files_usage() -> crate::Result<()>
{
    use super::BATCH;
    use crate::{Agent, Metrics, State};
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
        assert!(s.poll(&mut state, &metrics, true).await?);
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
        assert!(!s.poll(&mut state, &metrics, true).await?);
        assert!(s.resuming());
    }

    fs::rename(&first, dir.path().join("rotated"))?;
    fs::write(&first, row)?;
    let ready = replacement.poll(&mut state, &metrics, true).await?;
    assert!(source.poll(&mut state, &metrics, true).await?);
    assert!(replacement.poll(&mut state, &metrics, true).await?);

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
