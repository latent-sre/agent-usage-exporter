use super::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use std::collections::BTreeMap;
#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    Json,
    Csv,
}

#[derive(clap::Args, Clone)]
pub struct Report {
    #[command(flatten)]
    storage: Storage,
    /// Private per-event account and billing assignments for JSON reports.
    #[arg(long)]
    assignments: Option<PathBuf>,
    /// Show signed token deltas for a candidate assignment file without applying it.
    #[arg(long, requires = "assignments")]
    preview_assignments: Option<PathBuf>,
    /// Optional private offline price file.
    #[arg(long)]
    prices: Option<PathBuf>,
    /// Include bounded workload groups with report-local project and session numbers.
    #[arg(long)]
    workloads: bool,
    /// Calendar date in the selected zone, inclusive.
    #[arg(long)]
    since: Option<Date>,
    /// Calendar date in the selected zone, exclusive.
    #[arg(long)]
    until: Option<Date>,
    #[arg(long,conflicts_with_all=["since","until"])]
    today: bool,
    #[arg(long, default_value = "UTC")]
    zone: String,
    #[arg(long)]
    daily: bool,
    #[arg(long, value_enum, default_value = "json")]
    format: Format,
    #[arg(long, requires = "postgres_file")]
    fleet: bool,
}
#[derive(Default, Serialize)]
struct Group {
    events: u64,
    tokens: u64,
    estimated_nano_usd: Option<u64>,
    unpriced_tokens: u64,
    quantities: BTreeMap<&'static str, u64>,
}
impl Group {
    fn add(&mut self, fact: &Fact, rate: Option<&crate::prices::Rate>) -> Result<()> {
        self.events += 1;
        let t = &fact.tokens;
        let counted = fact.accounted()?;
        for (name, n) in t
            .classified()
            .into_iter()
            .chain([("unclassified", t.unclassified), ("reported", t.reported)])
        {
            if let Some(n) = n {
                *self.quantities.entry(name).or_default() += n;
                if name != "reported" {
                    if let Some(cost) = rate.and_then(|r| r.estimate(name, n)) {
                        self.estimated_nano_usd = Some(
                            self.estimated_nano_usd
                                .unwrap_or(0)
                                .checked_add(cost)
                                .ok_or("estimate overflow")?,
                        );
                    } else {
                        self.unpriced_tokens = self
                            .unpriced_tokens
                            .checked_add(n)
                            .ok_or("token overflow")?;
                    }
                }
            }
        }
        self.tokens = self.tokens.checked_add(counted).ok_or("overflow")?;
        Ok(())
    }
}
const DETAIL_LIMIT: usize = 256;

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct DetailKey {
    date: String,
    agent: &'static str,
    model: &'static str,
    project: Option<usize>,
    session: Option<usize>,
    workload: Option<crate::provider::Workload>,
}

#[derive(Default, Serialize)]
struct Detail {
    usage: Group,
    corrected: u64,
}

#[derive(Serialize)]
struct DetailRow {
    #[serde(flatten)]
    key: DetailKey,
    #[serde(flatten)]
    detail: Detail,
}

fn ordinal<T: Ord>(entries: &mut BTreeMap<T, usize>, value: T) -> usize {
    let next = entries.len() + 1;
    *entries.entry(value).or_insert(next)
}

impl Report {
    pub async fn run(self, explain: bool) -> Result<()> {
        if self.workloads && matches!(self.format, Format::Csv) {
            return Err("workloads require JSON".into());
        }
        println!("{}", self.render(explain).await?);
        Ok(())
    }
    async fn render(&self, explain: bool) -> Result<String> {
        if self.assignments.is_some() && !matches!(self.format, Format::Json) {
            return Err("use JSON for assignments".into());
        }
        let mut breakdown = attribution::Breakdown::new(
            self.storage.account.as_deref(),
            self.assignments.as_deref(),
            self.preview_assignments.as_deref(),
        )?;
        let prices = crate::prices::Book::load(self.prices.as_deref())?;
        let zone = TimeZone::get(&self.zone)?;
        let today = Timestamp::now().to_zoned_datetime(zone.clone()).date();
        let (start, end) = if self.today {
            (Some(today), Some(today.tomorrow()?))
        } else {
            (self.since, self.until)
        };
        let bound = |d: Date| {
            d.at(0, 0, 0, 0)
                .to_zoned_datetime(zone.clone())
                .map(|z| z.timestamp().as_second())
        };
        let since = start.map(bound).transpose()?.unwrap_or(i64::MIN);
        let until = end.map(bound).transpose()?.unwrap_or(i64::MAX);
        if since >= until {
            return Err("bad interval".into());
        }
        let bounded = start.is_some() || end.is_some();
        let mut store = self.storage.connect(self.fleet, false).await?;
        use sqlx::Connection;
        let mut tx = store.db.begin().await?;
        if self.fleet || self.storage.postgres_file.is_some() && !self.storage.hybrid {
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                .execute(&mut *tx)
                .await?;
        }
        let scope = &store.scope;
        let mut groups = BTreeMap::<(String, &str, &str), Group>::new();
        let mut projects = BTreeMap::new();
        let mut sessions = BTreeMap::new();
        let mut detail = BTreeMap::<DetailKey, Detail>::new();
        let mut corrected_events = 0_u64;
        let mut truncated = false;
        let mut total = Group::default();
        let mut after = String::new();
        let mut unknown_time = 0;
        let mut conflicts = 0;
        let mut deleted = 0;
        let mut sample = Vec::new();
        loop {
            let rows:Vec<(String,i64,String,i64,i64)>=sqlx::query_as(
                "SELECT event_id,revision,payload,conflicted,deleted FROM aue_events WHERE scope=$1 AND event_id>$2
                AND (happened IS NULL OR (happened>=$3 AND happened<$4)) ORDER BY event_id LIMIT 512")
                .bind(scope).bind(&after).bind(since).bind(until).fetch_all(&mut *tx).await?;
            if rows.is_empty() {
                break;
            }
            for (id, rev, payload, conflict, tombstone) in rows {
                after = id;
                let fact: Fact = serde_json::from_str(&payload)?;
                if bounded && fact.at.is_none() {
                    unknown_time += i32::from(tombstone == 0 && conflict == 0);
                    continue;
                }
                if tombstone != 0 {
                    deleted += 1;
                    continue;
                }
                if explain && sample.len() < 50 {
                    sample.push(serde_json::json!({"event":after,"agent":fact.agent,"revision":rev,"at":fact.at,"conflict":conflict!=0,"parser":fact.parser,"project":fact.project,"task":fact.task,"workload":fact.workload,"provider":fact.provider}));
                }
                if conflict != 0 {
                    conflicts += 1;
                    continue;
                }
                if fact.at.is_none() {
                    unknown_time += 1;
                }
                let day = match fact.at {
                    Some(t) if self.daily => Timestamp::from_second(t)?
                        .to_zoned_datetime(zone.clone())
                        .date()
                        .to_string(),
                    None if self.daily => "unknown".into(),
                    _ => "all".into(),
                };
                if groups.len() > 50_000 {
                    return Err("narrow the interval".into());
                }
                let rate = prices
                    .as_ref()
                    .and_then(|b| b.rate(fact.agent, fact.model, fact.at));
                groups
                    .entry((day.clone(), fact.agent.name(), fact.model.name()))
                    .or_default()
                    .add(&fact, rate)?;
                corrected_events += u64::from(rev > 1);
                if self.workloads && !truncated {
                    // Ordinals are private to this response. Never return a partial group.
                    let key = DetailKey {
                        date: day,
                        agent: fact.agent.name(),
                        model: fact.model.name(),
                        project: fact
                            .project
                            .as_ref()
                            .map(|id| ordinal(&mut projects, id.clone())),
                        session: fact
                            .span
                            .as_ref()
                            .map(|span| ordinal(&mut sessions, span.session)),
                        workload: fact.workload,
                    };
                    let group = detail.entry(key).or_default();
                    group.usage.add(&fact, rate)?;
                    group.corrected += u64::from(rev > 1);
                    if detail.len() > DETAIL_LIMIT {
                        truncated = true;
                        detail.clear();
                    }
                }
                total.add(&fact, rate)?;
                breakdown.add(&after, &fact)?;
            }
        }
        let coverage:(i64,i64,i64,i64,i64,i64)=sqlx::query_as(
            "SELECT CAST(COALESCE(SUM(scanned),0) AS BIGINT),CAST(COALESCE(SUM(invalid),0) AS BIGINT),
            CAST(COALESCE(SUM(ambiguous),0) AS BIGINT),CAST(COALESCE(SUM(repeats),0) AS BIGINT),
            CAST(COALESCE(SUM(baselines),0) AS BIGINT),COALESCE(MAX(updated),0) FROM aue_sources WHERE scope=$1")
            .bind(scope).fetch_one(&mut *tx).await?;
        let queue = "SELECT COUNT(*), MIN(created) FROM aue_outbox WHERE scope=$1";
        let (pending, oldest): (i64, Option<i64>) = sqlx::query_as(queue)
            .bind(scope)
            .fetch_one(&mut *tx)
            .await?;
        let reasons = if explain {
            let mut counts = Exclusions::default();
            let mut last = String::new();
            loop {
                let rows:Vec<(String,String)>=sqlx::query_as("SELECT source,checkpoint FROM aue_sources WHERE scope=$1 AND source>$2 ORDER BY source LIMIT 128")
                    .bind(scope).bind(&last).fetch_all(&mut *tx).await?;
                if rows.is_empty() {
                    break;
                }
                for (source, checkpoint) in rows {
                    last = source;
                    counts.add(&serde_json::from_str::<Checkpoint>(&checkpoint)?.counts);
                }
            }
            Some(
                serde_json::json!({"rows":counts,"legacy_rows_without_detail":(coverage.0 as u64).saturating_sub(counts.rows())}),
            )
        } else {
            None
        };
        tx.commit().await?;
        match self.format {
            Format::Json => {
                let rows:Vec<_>=groups.into_iter().map(|((date,agent,model),v)|serde_json::json!({"date":date,"agent":agent,"model":model,"usage":v})).collect();
                let shared =
                    self.fleet || self.storage.postgres_file.is_some() && !self.storage.hybrid;
                let mut report = serde_json::json!({
                    "unit":"token",
                    "pricing_version":prices.as_ref().map(|b|b.version),
                    "zone":self.zone,
                    "since":start.map(|v|v.to_string()),
                    "until":end.map(|v|v.to_string()),
                    "attribution":if self.storage.account.is_some(){"configured"}else{"unknown"},
                    "scope":if shared{"shared"}else{"local"},
                    "total":total,
                    "groups":rows,
                    "by_provider":breakdown.provider,
                    "by_model":breakdown.model,
                    "by_billing":breakdown.current().billing,
                    "by_account":breakdown.current().account,
                    "assigned_events":breakdown.current().assigned,
                    "assignment_evidence_tokens":breakdown.current().evidence,
                    "assignment_issues":breakdown.current().diagnostics(),
                    "assignment_preview":breakdown.preview(),
                    "unknown_time":unknown_time,
                    "excluded_undated":bounded,
                    "conflicts":conflicts,
                    "corrected_events":corrected_events,
                    "oldest_pending_seconds":oldest.and_then(|t|crate::now().checked_sub(u64::try_from(t).ok()?)),
                    "deleted":deleted,
                    "pending":pending,
                    "source_lifetime":{
                        "scanned":coverage.0,"invalid":coverage.1,"ambiguous":coverage.2,
                        "repeats":coverage.3,"baselines":coverage.4,
                        "last_import":(coverage.5!=0).then_some(coverage.5)
                    },
                    "lifetime_reconciliation":reasons,
                    "provenance":"derived_from_observations",
                    "coverage":if conflicts>0||coverage.1>0||coverage.2>0||bounded&&unknown_time>0{"partial"}else{"selected_inputs"},
                });
                if explain {
                    report["sample"] = serde_json::Value::Array(sample);
                }
                if self.workloads {
                    report["detail_truncated"] = truncated.into();
                    let items: Vec<_> = detail
                        .into_iter()
                        .map(|(key, detail)| DetailRow { key, detail })
                        .collect();
                    report["detail"] = serde_json::to_value(items)?;
                }
                Ok(serde_json::to_string(&report)?)
            }
            Format::Csv => {
                use std::fmt::Write;
                let mut out = String::from("date,agent,model,events,tokens");
                for ((day, agent, model), v) in groups {
                    write!(out, "\n{day},{agent},{model},{},{}", v.events, v.tokens)?;
                }
                Ok(out)
            }
        }
    }
}

#[derive(clap::Args)]
pub struct Api {
    /// Serve the embedded historical dashboard at / on this listener.
    #[arg(long)]
    dashboard: bool,
    /// Owner-only bearer token dedicated to this report scope.
    #[arg(long)]
    token_file: PathBuf,
    #[arg(long, default_value_t = 9109)]
    port: u16,
    #[command(flatten)]
    report: Report,
}

impl Api {
    pub async fn run(mut self) -> Result<()> {
        use axum::{
            Router,
            http::{HeaderMap, StatusCode, Uri},
            routing::get,
        };
        use std::sync::Arc;
        use tokio::sync::Semaphore;
        let token = crate::access::Bearer::read(&self.token_file)?;
        if self.report.assignments.is_some() {
            return Err("private assignments are CLI-only".into());
        }
        self.report.daily = true;
        if !matches!(self.report.format, Format::Json) {
            return Err("JSON only".into());
        }
        if !self.report.today {
            let (Some(a), Some(b)) = (self.report.since, self.report.until) else {
                return Err("choose dates".into());
            };
            let seconds = |d: Date| {
                d.at(0, 0, 0, 0)
                    .in_tz("UTC")
                    .map(|z| z.timestamp().as_second())
            };
            if !(1..=31 * 86400).contains(&(seconds(b)? - seconds(a)?)) {
                return Err("interval too long".into());
            }
        }
        let report = Arc::new(self.report);
        // Fail before binding for unknown accounts, invalid prices or bad zones.
        let mut store = report.storage.connect(report.fleet, false).await?;
        TimeZone::get(&report.zone)?;
        crate::prices::Book::load(report.prices.as_deref())?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_scopes WHERE scope=$1")
            .bind(&store.scope)
            .fetch_one(&mut store.db)
            .await?;
        if count != 1 {
            return Err("unknown scope".into());
        }
        drop(store);
        let permits = Arc::new(Semaphore::new(1));
        let handler = move |headers: HeaderMap, uri: Uri| {
            let report = report.clone();
            let permits = permits.clone();
            async move {
                let response = |status, body: String| {
                    (
                        status,
                        [
                            ("content-type", "application/json"),
                            ("cache-control", "no-store"),
                        ],
                        body,
                    )
                };
                if !token.accepts(headers.get("authorization").map(|h| h.as_bytes())) {
                    return response(
                        StatusCode::UNAUTHORIZED,
                        r#"{"error":"unauthorized"}"#.into(),
                    );
                }
                if uri.query().is_some() {
                    return response(StatusCode::BAD_REQUEST, r#"{"error":"fixed scope"}"#.into());
                }
                let Ok(_permit) = permits.try_acquire() else {
                    return response(StatusCode::TOO_MANY_REQUESTS, r#"{"error":"busy"}"#.into());
                };
                match tokio::time::timeout(std::time::Duration::from_secs(5), report.render(false))
                    .await
                {
                    Ok(Ok(body)) if body.len() <= 512 * 1024 => response(StatusCode::OK, body),
                    _ => response(
                        StatusCode::SERVICE_UNAVAILABLE,
                        r#"{"error":"report unavailable"}"#.into(),
                    ),
                }
            }
        };
        let app = Router::new().route("/api/v1/usage/daily", get(handler));
        let app = if self.dashboard {
            crate::dashboard::history(app)
        } else {
            app
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", self.port)).await?;
        println!("http://{}/api/v1/usage/daily", listener.local_addr()?);
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        Ok(())
    }
}
