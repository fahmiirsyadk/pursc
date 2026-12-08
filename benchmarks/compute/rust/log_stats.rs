use std::collections::BTreeMap;
use std::io::{BufWriter, Write};

fn main() {
    let text = std::fs::read_to_string("benchmarks/compute/tmp/access.log").unwrap();
    let mut total: usize = 0;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let mut cols = line.split(' ');
        let _ts = cols.next();
        if let (Some(route), Some(status)) = (cols.next(), cols.next()) {
            total += 1;
            let key = format!("{route} {status}");
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    writeln!(out, "total {total}").unwrap();
    for (k, v) in counts {
        writeln!(out, "{k} {v}").unwrap();
    }
}
