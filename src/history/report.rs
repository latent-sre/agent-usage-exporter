use super::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use std::collections::BTreeMap;
#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    Json,
    Csv,
}

#[derive(clap::Args)]
pub struct Report {
    #[command(flatten)]
    storage: Storage,
    /// Optional private offline price file.
    #[arg(long)]
    prices: Option<PathBuf>,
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
    fn add(&mut self, t: &Tokens, rate: Option<&crate::prices::Rate>) -> Result<()> {
        self.events += 1;
        let mut counted = 0u64;
        for (name, n) in t
            .classified()
            .into_iter()
            .chain([("unclassified", t.unclassified), ("reported", t.reported)])
        {
            if let Some(n) = n {
                if n > u32::MAX.into() {
                    return Err("invalid quantity".into());
                }
                *self.quantities.entry(name).or_default() += n;
                if name != "reported" {
                    counted += n;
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
        if t.reported.is_some_and(|n| n != counted) {
            return Err("unbalanced event".into());
        }
        self.tokens = self.tokens.checked_add(counted).ok_or("overflow")?;
        Ok(())
    }
}
impl Report {
    pub async fn run(self, explain: bool) -> Result<()> {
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
                if tombstone != 0 {
                    deleted += 1;
                    continue;
                }
                let fact: Fact = serde_json::from_str(&payload)?;
                if explain && sample.len() < 50 {
                    sample.push(serde_json::json!({"event":after,"revision":rev,"at":fact.at,"conflict":conflict!=0,"parser":fact.parser,"project":fact.project,"task":fact.task}));
                }
                if conflict != 0 {
                    conflicts += 1;
                    continue;
                }
                if fact.at.is_none() {
                    unknown_time += 1;
                    if bounded {
                        continue;
                    }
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
                    .entry((day, fact.agent.name(), fact.model.name()))
                    .or_default()
                    .add(&fact.tokens, rate)?;
                total.add(&fact.tokens, rate)?;
            }
        }
        let coverage:(i64,i64,i64,i64,i64,i64)=sqlx::query_as(
            "SELECT CAST(COALESCE(SUM(scanned),0) AS BIGINT),CAST(COALESCE(SUM(invalid),0) AS BIGINT),
            CAST(COALESCE(SUM(ambiguous),0) AS BIGINT),CAST(COALESCE(SUM(repeats),0) AS BIGINT),
            CAST(COALESCE(SUM(baselines),0) AS BIGINT),COALESCE(MAX(updated),0) FROM aue_sources WHERE scope=$1")
            .bind(scope).fetch_one(&mut *tx).await?;
        let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox WHERE scope=$1")
            .bind(scope)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        match self.format {
            Format::Json => {
                let rows:Vec<_>=groups.into_iter().map(|((date,agent,model),v)|serde_json::json!({"date":date,"agent":agent,"model":model,"usage":v})).collect();
                println!(
                    "{}",
                    serde_json::json!({"unit":"token","pricing_version":prices.as_ref().map(|b|b.version),"zone":self.zone,"since":start.map(|v|v.to_string()),"until":end.map(|v|v.to_string()),
                    "attribution":if self.storage.account.is_some(){"configured"}else{"unknown"},
                    "scope":if self.fleet||self.storage.postgres_file.is_some()&&!self.storage.hybrid{"shared"}else{"local"},
                    "total":total,"groups":rows,"unknown_time":unknown_time,"excluded_undated":bounded,"conflicts":conflicts,"deleted":deleted,
                    "pending":pending,"source_lifetime":{"scanned":coverage.0,"invalid":coverage.1,"ambiguous":coverage.2,"repeats":coverage.3,"baselines":coverage.4,"last_import":(coverage.5!=0).then_some(coverage.5)},"sample":sample})
                );
            }
            Format::Csv => {
                println!("date,agent,model,events,tokens");
                for ((day, agent, model), v) in groups {
                    println!("{day},{agent},{model},{},{}", v.events, v.tokens)
                }
            }
        }
        Ok(())
    }
}
