// Restricted reference for complete append-only synthetic Claude messages.
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
};

// Trial only. No rotation, downward corrections, durable state or account mapping.
#[derive(Default)]
pub struct Reader {
    offsets: HashMap<std::path::PathBuf, u64>,
    usage: HashMap<(String, String), u64>,
    total: u64,
}
impl Reader {
    pub fn scan(&mut self, dir: &std::path::Path) -> u64 {
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap();
            let offset = self.offsets.entry(f.path()).or_insert(0);
            if *offset == f.metadata().unwrap().len() {
                continue;
            }
            let mut r = BufReader::with_capacity(65536, File::open(f.path()).unwrap());
            r.seek(SeekFrom::Start(*offset)).unwrap();
            let mut line = String::new();
            loop {
                line.clear();
                let n = r.read_line(&mut line).unwrap();
                if n == 0 || !line.ends_with('\n') {
                    break;
                }
                let msg: serde_json::Value = serde_json::from_str(&line).unwrap();
                let key = (
                    msg["requestId"].as_str().unwrap().to_string(),
                    msg["message"]["id"].as_str().unwrap().to_string(),
                );
                let tokens = msg["message"]["usage"]["output_tokens"].as_u64().unwrap();
                let count = self.usage.entry(key).or_insert(0);
                if tokens > *count {
                    self.total += tokens - *count;
                    *count = tokens;
                }
                *offset += n as u64;
            }
        }
        self.total
    }
}
