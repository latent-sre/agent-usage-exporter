use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn fixture() -> Value {
    json!({"version":1,"runtime":"llama_cpp","meter":"whole_system","exclusive":true,"allocated_gpus":2,
        "idle":{"elapsed_us":10_000_000,"energy_uj":500_000_000,"covered_us":10_000_000},
        "runs":[{"parallelism":2,"requests":20,"input_tokens":1000,"output_tokens":2000,
        "window":{"elapsed_us":100_000_000,"energy_uj":20_000_000_000u64,"covered_us":100_000_000,
                  "gpu_utilization_percent":65,"gpu_samples":50}}]})
}
fn invoke(data: &Value, policy: bool, ok: bool) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("PRIVATE");
    fs::write(&path, data.to_string()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"));
    cmd.arg("energy").arg("--measurements").arg(&path);
    if policy {
        cmd.args([
            "--tariff-nano-usd-per-kwh",
            "180000000",
            "--input-nano-usd",
            "1000",
            "--output-nano-usd",
            "4000",
            "--hardware-usd",
            "270",
            "--utilization-percent",
            "50",
        ]);
    }
    let result = cmd.output().unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        ![result.stdout.as_slice(), result.stderr.as_slice()]
            .iter()
            .any(|s| s.windows(7).any(|w| w == b"PRIVATE"))
    );
    if ok {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(result.stdout.is_empty());
        Value::Null
    }
}

#[test]
fn controlled_comparison_keeps_gross_idle_and_cost_units_distinct() {
    let f = fixture();
    let result = invoke(&f, true, true);
    let r = &result["runs"][0];
    assert_eq!(result["idle_watts"], 50.0);
    assert_eq!(r["average_watts"], 200.0);
    assert_eq!(r["output_tokens_per_second"], 20.0);
    assert_eq!(r["output_tokens_per_joule"], 0.1);
    assert_eq!(r["gpu_utilization_percent"], 65);
    assert!((r["allocated_gpu_hours"].as_f64().unwrap() - 2.0 / 36.0).abs() < 1e-8);
    assert_eq!(r["electricity_nano_usd"], 1_000_000);
    assert_eq!(r["api_equivalent_nano_usd"], 9_000_000);
    assert_eq!(r["incremental_joules"], 15000.0);
    assert!((r["kwh_per_million_output_tokens"].as_f64().unwrap() - 10.0 / 3.6).abs() < 1e-8);
    // 432 active batches/day save $3.888 before the 3 kWh daily electricity cost.
    assert!((r["break_even_days"].as_f64().unwrap() - 270.0 / (3.888 - 0.54)).abs() < 1e-8);
    let unpriced = invoke(&f, false, true);
    for k in [
        "electricity_nano_usd",
        "api_equivalent_nano_usd",
        "break_even_days",
    ] {
        assert!(unpriced["runs"][0][k].is_null());
    }
}

#[test]
fn no_workload_energy_from_partial_shared_or_unmetered_observations() {
    for scenario in ["partial", "shared", "missing"] {
        let mut f = fixture();
        match scenario {
            "partial" => f["runs"][0]["window"]["covered_us"] = 10_000_000.into(),
            "shared" => f["exclusive"] = false.into(),
            _ => {
                f["meter"] = "unavailable".into();
                f["idle"] = json!({"elapsed_us":1000});
                f["runs"][0]["window"] = json!({"elapsed_us":100_000_000});
            }
        }
        let r = &invoke(&f, true, true)["runs"][0];
        assert_eq!(r["output_tokens_per_second"], 20.0);
        for name in [
            "output_tokens_per_joule",
            "electricity_nano_usd",
            "incremental_joules",
            "kwh_per_million_output_tokens",
            "break_even_days",
        ] {
            assert!(r[name].is_null(), "{name}");
        }
    }
    let mut f = fixture();
    f["meter"] = "gpu".into();
    let r = &invoke(&f, true, true)["runs"][0];
    assert_eq!(r["electricity_nano_usd"], 1_000_000);
    assert!(r["break_even_days"].is_null());
    f["runs"][0]["input_tokens"] = Value::Null;
    assert!(invoke(&f, true, true)["runs"][0]["api_equivalent_nano_usd"].is_null());
}
#[test]
fn rejects_invalid_intervals_and_private_metadata() {
    let mut f = fixture();
    f["runs"][0]["window"]["elapsed_us"] = 0.into();
    invoke(&f, true, false);
    let mut f = fixture();
    f["runs"][0]["prompt"] = "PRIVATE".into();
    invoke(&f, true, false);
    let mut f = fixture();
    f["runs"][0]["window"]["gpu_utilization_percent"] = 101.into();
    invoke(&f, true, false);
}

#[test]
fn an_idle_meter_above_the_loaded_meter_cannot_establish_savings() {
    let mut f = fixture();
    f["runs"][0]["window"]["energy_uj"] = json!(4_000_000_000u64);
    let r = &invoke(&f, true, true)["runs"][0];
    assert_eq!(r["average_watts"], 40.0);
    assert!(r["incremental_joules"].is_null());
    assert!(r["break_even_days"].is_null());
    f["runs"][0]["window"]["energy_uj"] = json!(20_000_000_000u64);
    f["runs"][0]["output_tokens"] = json!(1);
    f["runs"][0]["input_tokens"] = json!(0);
    let r = &invoke(&f, true, true)["runs"][0];
    assert_eq!(r["api_equivalent_nano_usd"], 4000);
    assert!(r["break_even_days"].is_null());
}
