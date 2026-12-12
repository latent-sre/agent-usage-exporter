// Input here only grows. Count each identified response's largest observed
// cumulative output in this synthetic stream. Real corrections need a revision policy.
use std::collections::HashMap;
use tokscale_core::sessions::claudecode::parse_claude_file;
fn main() {
    let root =
        std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".claude/projects/demo");
    let mut sizes = HashMap::new();
    let mut counts = HashMap::new();
    let mut total = 0i64;
    assert_eq!(std::env::var("HOME").unwrap(), "/data/fixture");
    for _ in std::io::stdin().lines().map_while(Result::ok) {
        let begin = std::time::Instant::now();
        for file in std::fs::read_dir(&root).unwrap() {
            let file = file.unwrap();
            let path = file.path();
            let len = file.metadata().unwrap().len();
            if sizes.get(&path) == Some(&len) {
                continue;
            }
            for msg in parse_claude_file(&path) {
                let count = counts
                    .entry(msg.dedup_key.expect("fixture requires a key"))
                    .or_insert(0);
                if msg.tokens.output > *count {
                    total += msg.tokens.output - *count;
                    *count = msg.tokens.output;
                }
            }
            sizes.insert(path, len);
        }
        println!("{total} {}", begin.elapsed().as_micros());
    }
}
