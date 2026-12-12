use tokscale_core::{LocalParseOptions, parse_local_unified_messages_with_pricing};
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let home = std::env::var("HOME").unwrap();
    assert_eq!(std::env::var("HOME").unwrap(), "/data/fixture");
    for _ in std::io::stdin().lines().map_while(Result::ok) {
        let begin = std::time::Instant::now();
        let messages = parse_local_unified_messages_with_pricing(
            LocalParseOptions {
                home_dir: Some(home.clone()),
                clients: Some(vec!["claude".to_owned()]),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
        let total: i64 = messages.iter().map(|m| m.tokens.output).sum();
        println!("{total} {}", begin.elapsed().as_micros());
    }
}
