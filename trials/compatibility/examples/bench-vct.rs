use vct_core::{
    TimeRange, config::ProvidersConfig, usage::aggregate_usage_from_home_with_diagnostics,
};
fn main() {
    assert_eq!(std::env::var("HOME").unwrap(), "/data/fixture");
    for _ in std::io::stdin().lines().map_while(Result::ok) {
        let begin = std::time::Instant::now();
        let cfg = ProvidersConfig {
            claude: true,
            codex: false,
            copilot: false,
            gemini: false,
            opencode: false,
            cursor: false,
            hermes: false,
            grok: false,
            dsh: false,
            antigravity: false,
        };
        let x = aggregate_usage_from_home_with_diagnostics(TimeRange::All, cfg).unwrap();
        let total: i64 = x
            .data
            .models
            .values()
            .map(|m| m["output_tokens"].as_i64().unwrap())
            .sum();
        println!("{total} {}", begin.elapsed().as_micros());
    }
}
