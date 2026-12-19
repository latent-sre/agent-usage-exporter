//! One bounded read of the dashboard projection. Never start a provider or scan a transcript.
use crate::{Result, access, cli};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};

#[derive(clap::Args)]
pub struct Status {
    /// Private file used by serve --dashboard --scrape-token-file.
    #[arg(long)]
    scrape_token_file: PathBuf,
    #[arg(long,default_value_t=9108,value_parser=clap::value_parser!(u16).range(1..))]
    port: u16,
    #[arg(long, value_enum, default_value = "compact")]
    format: Format,
    /// Limit the displayed quota meters to one agent.
    #[arg(long)]
    agent: Option<String>,
    /// Limit the displayed quota meters to one bucket.
    #[arg(long)]
    bucket: Option<String>,
    #[arg(long,default_value_t=100,value_parser=clap::value_parser!(u64).range(10..=1000))]
    timeout_ms: u64,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    Compact,
    Starship,
    Tmux,
    Waybar,
    Json,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    observed_at: u64,
    quality: Quality,
    classified_tokens: Option<u64>,
    unclassified_tokens: Option<u64>,
    meters: Vec<Meter>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Quality {
    ReadersUp,
    Partial,
    Unknown,
}

#[derive(Deserialize, Serialize)]
struct Meter {
    agent: String,
    bucket: String,
    window: String,
    scope: String,
    observed_at: Option<u64>,
    available: Option<bool>,
    ambiguous: bool,
    ratio: Option<f64>,
    units: Option<f64>,
    reset: Option<u64>,
}

fn label(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

impl Meter {
    fn check(&mut self, now: u64) -> Result<()> {
        if ![&self.agent, &self.bucket, &self.window, &self.scope]
            .into_iter()
            .all(|s| label(s))
        {
            return Err("invalid label".into());
        }
        if self.ambiguous
            || self.available != Some(true)
            || self.observed_at.is_none_or(|at| at > now)
            || self.reset.is_some_and(|reset| reset <= now)
            || self.ratio.is_some() == self.units.is_some()
            || self.ratio.is_some_and(|v| !(0.0..=1.0).contains(&v))
            || self.units.is_some_and(|v| v < 0.0)
        {
            self.available = Some(false);
            self.ratio = None;
            self.units = None;
            self.reset = None;
        }
        Ok(())
    }

    fn display(&self, now: u64) -> String {
        let balance = match (self.ratio, self.units) {
            (Some(r), _) => format!("{:.1}% left {:.1}% used", r * 100.0, (1.0 - r) * 100.0),
            (_, Some(n)) => format!("{n} units left"),
            _ => "unavailable".into(),
        };
        let reset = self.reset.map_or_else(String::new, |at| {
            let minutes = at.saturating_sub(now).div_ceil(60);
            format!(" reset {}h{:02}m", minutes / 60, minutes % 60)
        });
        format!(
            "{} {} {} {balance}{reset}",
            self.agent, self.bucket, self.window
        )
    }
}

impl Status {
    async fn read(&self, authorization: String) -> Result<Snapshot> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut response = client
            .get(format!("http://127.0.0.1:{}/api/v1/usage/live", self.port))
            .header("authorization", authorization)
            .send()
            .await?;
        if response.status() != 200 {
            return Err("dashboard unavailable".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > 512 * 1024 {
                return Err("oversize".into());
            }
            body.extend_from_slice(&chunk);
        }
        let mut snapshot: Snapshot = serde_json::from_slice(&body)?;
        let now = crate::now();
        if snapshot.observed_at > now || now - snapshot.observed_at > 5 {
            return Err("expired snapshot".into());
        }
        snapshot.meters.retain(|m| {
            self.agent.as_ref().is_none_or(|a| a == &m.agent)
                && self.bucket.as_ref().is_none_or(|b| b == &m.bucket)
        });
        for m in &mut snapshot.meters {
            m.check(now)?;
        }
        Ok(snapshot)
    }

    pub async fn run(self) -> Result<()> {
        let auth = access::bearer_text(&self.scrape_token_file)?;
        let data = tokio::time::timeout(Duration::from_millis(self.timeout_ms), self.read(auth))
            .await
            .ok()
            .and_then(Result::ok);
        if matches!(self.format, Format::Json) {
            cli::line(
                serde_json::json!({"scope":"process","online":data.is_some(),"snapshot":data}),
            )?;
            return Ok(());
        }
        let mut parts = Vec::new();
        if let Some(snapshot) = &data {
            let now = crate::now();
            parts.extend(snapshot.meters.iter().map(|m| m.display(now)));
            if let Some(n) = snapshot.classified_tokens {
                parts.push(format!("process {n} classified"));
            }
            if let Some(n) = snapshot.unclassified_tokens {
                parts.push(format!("process {n} unclassified"));
            }
            if snapshot.quality != Quality::ReadersUp {
                parts.push("partial".into());
            }
        }
        let text = parts.join(" | ");
        match self.format {
            Format::Waybar => cli::line(
                serde_json::json!({"text":text,"class":if data.is_some(){"online"}else{"offline"}}),
            )?,
            _ if text.is_empty() => {}
            _ => cli::line(text)?,
        }
        Ok(())
    }
}
