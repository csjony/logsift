use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use logsift::parse::parse_line;
use logsift::summary::Summary;

const JSON: &str = r#"{"time":"2026-12-01T10:01:10Z","level":"error","msg":"payment 1001 failed: card declined","route":"/api/pay","ms":512}"#;
const LOGFMT: &str =
    r#"ts=2026-12-01T10:02:30Z level=info msg="queue drained" queue=emails took=12ms"#;
const TEXT: &str = "2026-12-01 10:01:30,000 ERROR [worker-2] job 18 failed after 3 retries";

fn parse(c: &mut Criterion) {
    let mut g = c.benchmark_group("parse_line");
    for (name, line) in [("json", JSON), ("logfmt", LOGFMT), ("text", TEXT)] {
        g.throughput(Throughput::Bytes(line.len() as u64));
        g.bench_function(name, |b| b.iter(|| parse_line(black_box(line))));
    }
    g.finish();
}

fn summarise(c: &mut Criterion) {
    let lines: Vec<String> = (0..10_000)
        .map(|i| match i % 3 {
            0 => JSON.replace("1001", &i.to_string()),
            1 => LOGFMT.to_string(),
            _ => TEXT.replace("18", &i.to_string()),
        })
        .collect();
    let mut g = c.benchmark_group("summary");
    g.throughput(Throughput::Elements(lines.len() as u64));
    g.bench_function("10k mixed lines", |b| {
        b.iter(|| {
            let mut s = Summary::default();
            for l in &lines {
                s.add(&parse_line(l));
            }
            black_box(s.report(10))
        })
    });
    g.finish();
}

criterion_group!(benches, parse, summarise);
criterion_main!(benches);
