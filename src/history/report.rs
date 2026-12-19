use super::*;
use crate::cli::Diagnostic;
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
    /// Owner-only USD statement for the same configured account and calendar interval.
    #[arg(long)]
    statement: Option<PathBuf>,
    #[arg(long, requires = "postgres_file")]
    fleet: bool,
}
#[derive(Default, Serialize)]
struct Group {
    events: u64,
    tokens: u64,
    estimated_nano_usd: Option<u64>,
    unpriced_tokens: u64,
    incomplete_events: u64,
    quantities: BTreeMap<&'static str, u64>,
}
impl Fact {
    fn has_required_quantities(&self) -> bool {
        let t = &self.tokens;
        // An absent quantity contributes no known unpriced tokens, but it
        // also cannot support a full-period comparison against a statement.
        let split_input = t.input.is_some() && t.cache_read.is_some();
        let split_output = t.output.is_some() && t.reasoning.is_some();
        match self.agent {
            Agent::Claude => split_input && t.cache_write.is_some() && t.output.is_some(),
            Agent::Opencode => split_input && t.cache_write.is_some() && split_output,
            Agent::Agy => split_input && (split_output || t.output_inclusive.is_some()),
            Agent::Codex => t.has_codex_parents(),
        }
    }
}
impl Group {
    fn add(&mut self, fact: &Fact, rate: Option<&crate::prices::Rate>) -> Result<()> {
        self.events += 1;
        let t = &fact.tokens;
        let counted = fact.accounted()?;
        self.incomplete_events += u64::from(!fact.has_required_quantities());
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
    fn storage_scope(&self) -> statement::Scope {
        if self.fleet || self.storage.postgres_file.is_some() && !self.storage.hybrid {
            statement::Scope::Shared
        } else {
            statement::Scope::Local
        }
    }

    pub async fn run(self, explain: bool) -> Result<()> {
        if self.workloads && matches!(self.format, Format::Csv) {
            return Err(Diagnostic::Report("Use JSON for a workload report.").into());
        }
        crate::cli::line(self.render(explain).await?)?;
        Ok(())
    }
    fn load_statement(&self) -> Result<Option<statement::StatementTotals>> {
        let Some(path) = self.statement.as_deref() else {
            return Ok(None);
        };
        if self.today
            || self.assignments.is_some()
            || !matches!(self.format, Format::Json)
            || self.since.is_none()
            || self.until.is_none()
        {
            return Err(Diagnostic::Report(
                "Use a fixed JSON account and date interval with a statement.",
            )
            .into());
        }
        statement::StatementTotals::load(
            path,
            self.storage.account.as_deref(),
            self.storage_scope(),
            &self.zone,
            self.since,
            self.until,
        )
        .map_err(|_| {
            Diagnostic::Report("Check the private statement file, format and entries.").into()
        })
    }
    async fn render(&self, explain: bool) -> Result<String> {
        let statement = self.load_statement()?;
        if self.statement.is_some() && statement.is_none() {
            return Err(Diagnostic::Report(
                "Check the statement account, scope, time zone and dates.",
            )
            .into());
        }
        self.render_with(explain, statement).await
    }
    async fn render_with(
        &self,
        explain: bool,
        statement: Option<statement::StatementTotals>,
    ) -> Result<String> {
        if self.assignments.is_some() && !matches!(self.format, Format::Json) {
            return Err(Diagnostic::Report("Use JSON with assignments.").into());
        }
        let mut breakdown = attribution::Breakdown::new(
            self.storage.account.as_deref(),
            self.assignments.as_deref(),
            self.preview_assignments.as_deref(),
        )
        .map_err(|_| Diagnostic::Report("Check the private assignment files and account scope."))?;
        let prices =
            crate::prices::Book::load(self.prices.as_deref()).map_err(Diagnostic::Report)?;
        let zone = TimeZone::get(&self.zone)
            .map_err(|_| Diagnostic::Report("Use a recognized IANA time zone."))?;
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
            return Err(Diagnostic::Report("Choose a start date before the end date.").into());
        }
        let bounded = start.is_some() || end.is_some();
        let storage_scope = self.storage_scope();
        let mut store = self.storage.connect(self.fleet, false).await?;
        use sqlx::Connection;
        let mut tx = store.db.begin().await?;
        if storage_scope == statement::Scope::Shared {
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
        let mut boundary = statement::Boundary::default();
        // A cumulative increment ending later can overlap the report.
        // Inspect the suffix only for a statement and keep the event-time
        // selection unchanged for usage, corrections and exclusions.
        let read_until = if statement.is_some() { i64::MAX } else { until };
        loop {
            let rows:Vec<(String,i64,String,i64,i64)>=sqlx::query_as(
                "SELECT event_id,revision,payload,conflicted,deleted FROM aue_events WHERE scope=$1 AND event_id>$2
                AND (happened IS NULL OR (happened>=$3 AND happened<$4)) ORDER BY event_id LIMIT 512")
                .bind(scope).bind(&after).bind(since).bind(read_until).fetch_all(&mut *tx).await?;
            if rows.is_empty() {
                break;
            }
            for (id, rev, payload, conflict, tombstone) in rows {
                after = id;
                let fact: Fact = serde_json::from_str(&payload)?;
                let rate = prices
                    .as_ref()
                    .and_then(|b| b.rate(fact.agent, fact.model, fact.provider, fact.at));
                if let Some(end) = fact.at {
                    if statement.is_some() && statement::crosses(&fact, since, until) {
                        boundary.count += 1;
                        // Price only when one rate covers every possible instant.
                        let mut uncertain = Group::default();
                        uncertain.add(&fact, rate)?;
                        if tombstone != 0
                            || conflict != 0
                            || uncertain.incomplete_events != 0
                            || uncertain.unpriced_tokens != 0
                            || !fact.interval_start.is_some_and(|t| {
                                t <= end && rate.is_some_and(|r| r.covers_start(t))
                            })
                        {
                            boundary.unpriced = true;
                        } else {
                            let bucket = if end < until {
                                &mut boundary.inside
                            } else {
                                &mut boundary.after
                            };
                            *bucket = bucket
                                .checked_add(uncertain.estimated_nano_usd.unwrap_or(0))
                                .ok_or("boundary overflow")?;
                        }
                    } else if statement.is_some()
                        && end < until
                        && tombstone == 0
                        && conflict == 0
                        && let Some(start) = fact.interval_start
                        && rate.is_some_and(|r| !r.covers_start(start))
                    {
                        // The usage is inside the period, but its units cannot
                        // be split across price changes or a missing prefix.
                        // Keep the ordinary completion-time estimate separate.
                        boundary.unpriced = true;
                    }
                    if end >= until {
                        continue;
                    }
                }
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
                    return Err(Diagnostic::Report(
                        "Narrow the report interval to reduce the number of groups.",
                    )
                    .into());
                }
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
        let (scanned,invalid,ambiguous,repeats,baselines,last_import):(i64,i64,i64,i64,i64,i64)=sqlx::query_as(
            "SELECT CAST(COALESCE(SUM(scanned),0) AS BIGINT),CAST(COALESCE(SUM(invalid),0) AS BIGINT),
            CAST(COALESCE(SUM(ambiguous),0) AS BIGINT),CAST(COALESCE(SUM(repeats),0) AS BIGINT),
            CAST(COALESCE(SUM(baselines),0) AS BIGINT),COALESCE(MAX(updated),0) FROM aue_sources WHERE scope=$1")
            .bind(scope).fetch_one(&mut *tx).await?;
        let queue = "SELECT COUNT(*), MIN(created) FROM aue_outbox WHERE scope=$1";
        let (pending, oldest): (i64, Option<i64>) = sqlx::query_as(queue)
            .bind(scope)
            .fetch_one(&mut *tx)
            .await?;
        // Hybrid deliveries and ledger migrations both leave the
        // originating scanner checkpoints and exclusions behind.
        let local_evidence = statement.is_none()
            || (sqlx::query_scalar::<_, i64>(
                "SELECT CAST(1 AS BIGINT) FROM aue_receipts WHERE scope=$1 LIMIT 1",
            )
            .bind(scope)
            .fetch_optional(&mut *tx)
            .await?
            .is_none());
        // An equality conflict can dispute the date itself. The selected
        // payload's timestamp cannot exclude the other revision from a bill.
        // Preserve the ordinary report's interval-scoped counters separately.
        let disputed = if statement.is_some() {
            statement::disputed(&mut tx, scope, since, until).await?
        } else {
            0
        };
        let mut unresolved_prefixes = baselines as u64;
        let mut ambiguous_in_period = u64::try_from(ambiguous)?;
        let mut unsettled = false;
        let mut all_scans_complete = true;
        let mut found_source = false;
        let mut retired_sources = 0;
        let report_time = Timestamp::now().as_second();
        let mut fresh = true;
        let reasons = if explain || statement.is_some() {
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
                    let saved: Checkpoint = serde_json::from_str(&checkpoint)?;
                    counts.add(&saved.counts);
                    if statement.is_some() {
                        if saved
                            .scan_bounds
                            .is_some_and(|(start, end)| start <= since && until <= end)
                        {
                            ambiguous_in_period = ambiguous_in_period
                                .checked_sub(saved.bounded_exclusions)
                                .ok_or("invalid attribution exclusions")?;
                        }
                        // A retired input can stop freshness checks only for
                        // periods starting after its last verified scan. Keep
                        // evaluating all unresolved prefixes and exclusions.
                        if saved.retired_at.is_some_and(|at| {
                            Some(at) == saved.scan_started
                                && at <= since
                                && at <= report_time
                                && saved.scan == ScanState::Complete
                        }) {
                            retired_sources += 1;
                        } else {
                            found_source = true;
                            fresh &= saved
                                .scan_started
                                .is_some_and(|t| t >= until && t <= report_time);
                            all_scans_complete &= saved.scan == ScanState::Complete
                                && saved
                                    .scan_bounds
                                    .is_none_or(|(a, b)| a <= since && until <= b);
                        }
                        if !unsettled && saved.counts.unfinished > 0 {
                            unsettled = statement::has_unsettled(
                                &mut tx,
                                scope,
                                storage_scope,
                                saved.unsettled.as_ref(),
                                until,
                            )
                            .await?;
                        }
                        for prefix in &saved.prefixes {
                            if statement::prefix_covered(&mut tx, scope, prefix, since, until)
                                .await?
                            {
                                unresolved_prefixes = unresolved_prefixes
                                    .checked_sub(1)
                                    .ok_or("invalid baseline count")?;
                            }
                        }
                    }
                }
            }
            explain.then(||
                serde_json::json!({"rows":counts,"legacy_rows_without_detail":(scanned as u64).saturating_sub(counts.rows())}),
            )
        } else {
            None
        };
        tx.commit().await?;
        match self.format {
            Format::Json => {
                let comparison = statement
                    .map(|bill| {
                        let evidence = statement::Evidence {
                            period_ended: until <= report_time,
                            scans_after_period: found_source && fresh,
                            retired_sources,
                            all_scans_complete,
                            unsettled,
                            scanner_evidence: local_evidence && found_source,
                            unresolved_prefixes,
                            missing_quantities: total.incomplete_events != 0,
                            unpriced_tokens: total.unpriced_tokens != 0,
                            disputed,
                            undated_usage: unknown_time != 0,
                            unbounded_exclusions: invalid != 0 || ambiguous_in_period != 0,
                            deleted_usage: deleted != 0,
                            zero_tokens: total.tokens == 0,
                            boundary,
                        };
                        bill.compare(&store.secret, &mut total.estimated_nano_usd, evidence)
                    })
                    .transpose()?;
                let rows:Vec<_>=groups.into_iter().map(|((date,agent,model),v)|serde_json::json!({"date":date,"agent":agent,"model":model,"usage":v})).collect();
                let mut report = serde_json::json!({
                    "unit":"token",
                    "pricing_version":prices.as_ref().map(|b|b.version),
                    "zone":self.zone,
                    "since":start.map(|v|v.to_string()),
                    "until":end.map(|v|v.to_string()),
                    "attribution":if self.storage.account.is_some(){"configured"}else{"unknown"},
                    "scope":storage_scope,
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
                        "scanned":scanned,"invalid":invalid,"ambiguous":ambiguous,
                        "repeats":repeats,"baselines":baselines,
                        "last_import":(last_import!=0).then_some(last_import)
                    },
                    "lifetime_reconciliation":reasons,
                    "provenance":"derived_from_observations",
                    "coverage":if conflicts>0||invalid>0||ambiguous>0||bounded&&unknown_time>0{"partial"}else{"selected_inputs"},
                });
                if let Some(comparison) = comparison {
                    report["financial"] = comparison;
                }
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
        let statement = self.report.load_statement()?;
        if self.report.statement.is_some() && statement.is_none() {
            crate::cli::warn("Statement omitted. Check the configured scope and date interval.");
        }
        let report = Arc::new(self.report);
        // Fail before binding for unknown accounts, invalid prices or bad zones.
        let mut store = report.storage.connect(report.fleet, false).await?;
        TimeZone::get(&report.zone)
            .map_err(|_| Diagnostic::Report("Use a recognized IANA time zone."))?;
        crate::prices::Book::load(report.prices.as_deref()).map_err(Diagnostic::Report)?;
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
                // A suffix scan and baseline checks are optional. Preserve
                // the ordinary usage budget if the enriched request fails.
                if let Some(totals) = statement
                    && let Ok(Ok(body)) = tokio::time::timeout(
                        std::time::Duration::from_millis(1500),
                        report.render_with(false, Some(totals)),
                    )
                    .await
                    && body.len() <= 512 * 1024
                {
                    return response(StatusCode::OK, body);
                }
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    report.render_with(false, None),
                )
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
        crate::cli::line(format_args!(
            "http://{}/api/v1/usage/daily",
            listener.local_addr()?
        ))?;
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        Ok(())
    }
}
