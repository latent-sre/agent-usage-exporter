//! Offline economics for a controlled inference experiment. Never merge an
//! energy estimate into provider usage, account attribution or invoice data.
use crate::{Result, access, cli};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

const MICROJOULES_PER_KWH: u128 = 3_600_000_000_000;

#[derive(clap::Args)]
pub struct Report {
    /// Owner-only, versioned JSON with one meter boundary per experiment.
    #[arg(long)]
    measurements: PathBuf,
    #[command(flatten)]
    scenario: Scenario,
}

#[derive(clap::Args, Serialize)]
struct Scenario {
    /// Electricity tariff in billionths of a USD per kWh.
    #[arg(long)]
    tariff_nano_usd_per_kwh: Option<u64>,
    /// Equivalent hosted input price in billionths of a USD per token.
    #[arg(long, requires = "output_nano_usd")]
    input_nano_usd: Option<u32>,
    /// Equivalent hosted output price in billionths of a USD per token.
    #[arg(long, requires = "input_nano_usd")]
    output_nano_usd: Option<u32>,
    /// Up-front price in whole USD.
    #[arg(long,requires_all=["utilization_percent","input_nano_usd","tariff_nano_usd_per_kwh"],value_parser=clap::value_parser!(u32).range(1..))]
    hardware_usd: Option<u32>,
    /// Percentage of each day running comparable batches. Remaining time is idle.
    #[arg(long,requires="hardware_usd",value_parser=clap::value_parser!(u8).range(1..=100))]
    utilization_percent: Option<u8>,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Meter {
    Unavailable,
    CpuPackage,
    Gpu,
    WholeSystem,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Runtime {
    LlamaCpp,
    Ollama,
    Vllm,
    LmStudio,
    Localai,
    Other,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Window {
    elapsed_us: u64,
    energy_uj: Option<u64>,
    covered_us: Option<u64>,
    gpu_utilization_percent: Option<u8>,
    gpu_samples: Option<u32>,
}

impl Window {
    fn validate(&self, trial: &Trial) -> Result<()> {
        if self.elapsed_us == 0
            || self.energy_uj.is_some() != self.covered_us.is_some()
            || self
                .covered_us
                .is_some_and(|n| n == 0 || n > self.elapsed_us)
            || (trial.meter == Meter::Unavailable && self.energy_uj.is_some())
            || self.gpu_utilization_percent.is_some() != self.gpu_samples.is_some()
            || self.gpu_samples == Some(0)
            || self.gpu_utilization_percent.is_some_and(|n| n > 100)
            || (trial.allocated_gpus == Some(0) && self.gpu_samples.is_some())
        {
            return Err("invalid observation".into());
        }
        Ok(())
    }
    fn complete(&self) -> Option<u64> {
        self.energy_uj
            .filter(|_| self.covered_us == Some(self.elapsed_us))
    }
    fn watts(&self) -> Option<f64> {
        Some(self.complete()? as f64 / self.elapsed_us as f64)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    parallelism: u32,
    requests: u32,
    input_tokens: Option<u32>,
    output_tokens: u32,
    window: Window,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    version: u8,
    runtime: Runtime,
    meter: Meter,
    exclusive: bool,
    allocated_gpus: Option<u16>,
    idle: Window,
    runs: Vec<Batch>,
}

impl Scenario {
    fn api_cost(&self, batch: &Batch) -> Result<Option<u64>> {
        let (Some(n), Some(input), Some(output)) = (
            batch.input_tokens,
            self.input_nano_usd,
            self.output_nano_usd,
        ) else {
            return Ok(None);
        };
        let prompt = u64::from(n) * u64::from(input);
        let generated = u64::from(batch.output_tokens) * u64::from(output);
        Ok(Some(prompt.checked_add(generated).ok_or("price overflow")?))
    }

    fn electricity(&self, measured: Option<u64>) -> Result<Option<u64>> {
        let (Some(tariff), Some(energy)) = (self.tariff_nano_usd_per_kwh, measured) else {
            return Ok(None);
        };
        let numerator = u128::from(tariff) * u128::from(energy);
        Ok(Some(u64::try_from(
            (numerator + MICROJOULES_PER_KWH / 2) / MICROJOULES_PER_KWH,
        )?))
    }

    fn break_even(&self, trial: &Trial, batch: &Batch, api: Option<u64>) -> Option<f64> {
        if !trial.exclusive || trial.meter != Meter::WholeSystem {
            return None;
        }
        let capital = f64::from(self.hardware_usd?);
        let fraction = f64::from(self.utilization_percent?) / 100.;
        let (active, idle) = (batch.window.watts()?, trial.idle.watts()?);
        if active == 0. || active < idle {
            return None;
        }
        let watts = active * fraction + idle * (1. - fraction);
        let power_per_day = watts * 24. / 1000. * self.tariff_nano_usd_per_kwh? as f64;
        let batches_per_day = 86_400_000_000. * fraction / batch.window.elapsed_us as f64;
        let saved_per_day = api? as f64 * batches_per_day - power_per_day;
        (saved_per_day > 0.).then(|| capital * 1e9 / saved_per_day)
    }

    fn summarize(&self, trial: &Trial, batch: &Batch) -> Result<Value> {
        let w = &batch.window;
        w.validate(trial)?;
        if batch.parallelism == 0 || batch.parallelism > batch.requests || batch.output_tokens == 0
        {
            return Err("expected completed requests with output".into());
        }
        let seconds = w.elapsed_us as f64 / 1e6;
        let output = f64::from(batch.output_tokens);
        let measured = w.complete().filter(|_| trial.exclusive);
        let joules = measured.map(|v| v as f64 / 1e6);
        // Do not turn measurement noise below the idle baseline into free energy.
        let extra = joules
            .zip(trial.idle.watts())
            .map(|(j, idle)| j - idle * seconds)
            .filter(|v| *v >= 0.);
        let api = self.api_cost(batch)?;
        let coverage = if w.energy_uj.is_none() {
            "unavailable"
        } else if !trial.exclusive {
            "shared"
        } else if measured.is_none() {
            "partial"
        } else {
            "complete"
        };
        Ok(json!({
            "parallelism":batch.parallelism,"requests":batch.requests,
            "input_tokens":batch.input_tokens,"output_tokens":batch.output_tokens,
            "elapsed_us":w.elapsed_us,"output_tokens_per_second":output/seconds,
            "energy_coverage":coverage,"covered_us":w.covered_us,
            "average_watts":w.watts(),
            "measured_joules":joules, "incremental_joules":extra,
            "output_tokens_per_joule":joules.filter(|j|*j>0.).map(|j|output/j),
            "kwh_per_million_output_tokens":joules.map(|j|j/(3.6*output)),
            "allocated_gpu_hours":trial.allocated_gpus.map(|n|f64::from(n)*seconds/3600.),
            "gpu_utilization_percent":w.gpu_utilization_percent,"gpu_samples":w.gpu_samples,
            "electricity_nano_usd":self.electricity(measured)?,
            "api_equivalent_nano_usd":api,"break_even_days":self.break_even(trial,batch,api)
        }))
    }
}

impl Report {
    pub fn run(self) -> Result<()> {
        let trial: Trial =
            serde_json::from_str(&access::private_text(&self.measurements, 256 * 1024)?)?;
        if trial.version != 1
            || !(1..=128).contains(&trial.runs.len())
            || (trial.meter == Meter::Gpu && trial.allocated_gpus == Some(0))
        {
            return Err("invalid trial".into());
        }
        trial.idle.validate(&trial)?;
        let runs = trial
            .runs
            .iter()
            .map(|batch| self.scenario.summarize(&trial, batch))
            .collect::<Result<Vec<_>>>()?;
        cli::line(
            json!({"version":trial.version,"runtime":trial.runtime,"meter":trial.meter,
            "exclusive":trial.exclusive,"allocated_gpus":trial.allocated_gpus,
            "idle_watts":trial.idle.watts(),"idle":trial.idle,"scenario":self.scenario,"runs":runs}),
        )?;
        Ok(())
    }
}
