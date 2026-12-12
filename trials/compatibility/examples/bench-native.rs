#[path = "../native.rs"]
mod native;
fn main() {
    assert_eq!(std::env::var("HOME").unwrap(), "/data/fixture");
    let dir = std::path::Path::new("/data/fixture/.claude/projects/demo");
    let mut reader = native::Reader::default();
    for _ in std::io::stdin().lines().map_while(Result::ok) {
        let begin = std::time::Instant::now();
        let total = reader.scan(dir);
        println!("{total} {}", begin.elapsed().as_micros());
    }
}
