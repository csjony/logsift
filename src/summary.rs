use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;
use serde::Serialize;

use crate::fingerprint::pattern_of;
use crate::level::Level;
use crate::record::Record;

/// Distinct values kept per field. Past this a field is clearly an id, and its
/// values are counted no further, so memory stays bounded on huge files.
const MAX_VALUES_PER_FIELD: usize = 500;
/// Longer values (stack traces, payloads) are not worth counting.
const MAX_VALUE_LEN: usize = 80;
/// Message patterns kept. A log whose every message is different would otherwise be held in memory
/// whole; the ones let go are the mildest and rarest, and are still counted.
const MAX_PATTERNS: usize = 10_000;
/// Field names kept, for JSON that uses ids as keys.
const MAX_FIELDS: usize = 1_000;
/// The timeline has at most this many buckets, whatever the time span.
const MAX_BUCKETS: i64 = 60;

type Key = (Option<Level>, String);

#[derive(Debug, Default, Clone)]
struct Group {
    count: u64,
    example: String,
}

/// Accumulates statistics; summaries from different files are merged.
#[derive(Debug, Default, Clone)]
pub struct Summary {
    total: u64,
    by_level: BTreeMap<Level, u64>,
    unlevelled: u64,
    groups: HashMap<Key, Group>,
    /// Lines whose pattern was let go.
    folded: u64,
    /// Lines per minute since 1970, split into error+, warn, info and everything else.
    per_minute: BTreeMap<i64, [u64; 4]>,
    fields: HashMap<String, FieldCounts>,
    first: Option<Timestamp>,
    last: Option<Timestamp>,
}

#[derive(Debug, Default, Clone)]
struct FieldCounts {
    lines: u64,
    values: HashMap<String, u64>,
    /// Set once more distinct values turned up than are kept.
    overflow: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub total: u64,
    pub by_level: BTreeMap<String, u64>,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    pub error_rate_peak: Option<Peak>,
    pub top: Vec<TopMessage>,
    /// Lines in patterns too rare to keep, when a log has more than 10,000 different ones.
    pub other_patterns: u64,
    /// Lines over time, for a chart: at most 60 buckets of a round size.
    pub timeline: Vec<Bucket>,
    /// Structured fields, the most common first, with their most common values.
    pub fields: Vec<FieldStat>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Bucket {
    pub start: Timestamp,
    pub minutes: i64,
    pub errors: u64,
    pub warnings: u64,
    pub info: u64,
    pub other: u64,
}

#[derive(Debug, Serialize)]
pub struct FieldStat {
    pub name: String,
    pub lines: u64,
    /// Distinct values seen, or the cap when there were more ("500+").
    pub distinct: usize,
    pub capped: bool,
    pub top: Vec<(String, u64)>,
}

#[derive(Debug, Serialize)]
pub struct Peak {
    pub minute: Timestamp,
    pub errors: u64,
}

#[derive(Debug, Serialize)]
pub struct TopMessage {
    pub count: u64,
    pub level: Option<Level>,
    pub pattern: String,
    pub example: String,
}

impl Summary {
    /// Counts a line on the timeline only: cheap, for the "all lines" chart.
    pub fn add_activity(&mut self, r: &Record) {
        if let Some(ts) = r.ts {
            self.per_minute.entry(minute_of(ts)).or_default()[class(r.level)] += 1;
        }
    }

    pub fn add(&mut self, r: &Record) {
        self.total += 1;
        match r.level {
            Some(l) => *self.by_level.entry(l).or_default() += 1,
            None => self.unlevelled += 1,
        }
        if let Some(ts) = r.ts {
            self.first = Some(self.first.map_or(ts, |f| f.min(ts)));
            self.last = Some(self.last.map_or(ts, |l| l.max(ts)));
            self.per_minute.entry(minute_of(ts)).or_default()[class(r.level)] += 1;
        }
        for (k, v) in &r.fields {
            if self.fields.len() >= MAX_FIELDS && !self.fields.contains_key(k) {
                continue;
            }
            let f = self.fields.entry(k.clone()).or_default();
            f.lines += 1;
            if v.len() > MAX_VALUE_LEN {
                continue;
            }
            if let Some(n) = f.values.get_mut(v) {
                *n += 1;
            } else if f.values.len() < MAX_VALUES_PER_FIELD {
                f.values.insert(v.clone(), 1);
            } else {
                f.overflow = true;
            }
        }
        let g = self.groups.entry((r.level, pattern_of(r))).or_default();
        g.count += 1;
        if g.example.is_empty() {
            g.example = r.message.chars().take(200).collect();
        }
        self.trim_patterns();
    }

    /// Lets go of the least telling half once there are twice as many patterns as are kept.
    fn trim_patterns(&mut self) {
        if self.groups.len() < 2 * MAX_PATTERNS {
            return;
        }
        let mut all: Vec<_> = std::mem::take(&mut self.groups).into_iter().collect();
        all.sort_by(|a, b| worst_first((&a.0, &a.1), (&b.0, &b.1)));
        self.folded += all.drain(MAX_PATTERNS..).map(|(_, g)| g.count).sum::<u64>();
        self.groups = all.into_iter().collect();
    }

    pub fn merge(mut self, other: Summary) -> Summary {
        self.total += other.total;
        self.unlevelled += other.unlevelled;
        for (l, n) in other.by_level {
            *self.by_level.entry(l).or_default() += n;
        }
        for (k, g) in other.groups {
            let mine = self.groups.entry(k).or_default();
            mine.count += g.count;
            if mine.example.is_empty() {
                mine.example = g.example;
            }
        }
        self.folded += other.folded;
        self.trim_patterns();
        for (m, c) in other.per_minute {
            let mine = self.per_minute.entry(m).or_default();
            for i in 0..4 {
                mine[i] += c[i];
            }
        }
        for (k, f) in other.fields {
            if self.fields.len() >= MAX_FIELDS && !self.fields.contains_key(&k) {
                continue;
            }
            let mine = self.fields.entry(k).or_default();
            mine.lines += f.lines;
            mine.overflow |= f.overflow;
            for (v, n) in f.values {
                if let Some(m) = mine.values.get_mut(&v) {
                    *m += n;
                } else if mine.values.len() < MAX_VALUES_PER_FIELD {
                    mine.values.insert(v, n);
                } else {
                    mine.overflow = true;
                }
            }
        }
        self.first = match (self.first, other.first) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.last = match (self.last, other.last) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self
    }

    /// The `top` patterns, the worst first.
    pub fn report(&self, top: usize) -> Report {
        let mut groups: Vec<_> = self.groups.iter().collect();
        groups.sort_by(|a, b| worst_first(*a, *b));
        let mut by_level: BTreeMap<String, u64> = self
            .by_level
            .iter()
            .map(|(l, n)| (l.as_str().to_string(), *n))
            .collect();
        if self.unlevelled > 0 {
            by_level.insert("none".into(), self.unlevelled);
        }
        Report {
            total: self.total,
            by_level,
            first: self.first,
            last: self.last,
            error_rate_peak: self
                .per_minute
                .iter()
                .filter(|(_, c)| c[0] > 0)
                .max_by(|a, b| a.1[0].cmp(&b.1[0]).then(b.0.cmp(a.0)))
                .map(|(m, c)| Peak {
                    minute: at_minute(*m),
                    errors: c[0],
                }),
            top: groups
                .into_iter()
                .take(top)
                .map(|((level, pattern), g)| TopMessage {
                    count: g.count,
                    level: *level,
                    pattern: pattern.clone(),
                    example: g.example.clone(),
                })
                .collect(),
            other_patterns: self.folded,
            timeline: self.timeline(),
            fields: self.field_stats(),
        }
    }

    /// Buckets the per-minute counts into at most MAX_BUCKETS steps of a round size.
    fn timeline(&self) -> Vec<Bucket> {
        match self.timeline_grid() {
            Some((start, step, count)) => self.timeline_on(start, step, count),
            None => Vec::new(),
        }
    }

    /// The bucket grid this summary's timeline uses: first bucket, minutes per
    /// bucket, number of buckets. None when no line had a time.
    pub fn timeline_grid(&self) -> Option<(Timestamp, i64, usize)> {
        let (&first, _) = self.per_minute.first_key_value()?;
        let (&last, _) = self.per_minute.last_key_value()?;
        let years = (1..).map(|n| n * 365 * DAY);
        let (start, step) = STEPS
            .into_iter()
            .chain(years)
            .map(|step| (first.div_euclid(step) * step, step))
            .find(|(start, step)| (last - start) / step < MAX_BUCKETS)?;
        let count = ((last - start) / step + 1) as usize;
        Some((at_minute(start), step, count))
    }

    /// Counts lines into a given grid, so two summaries (say all lines and the
    /// matching ones) can be drawn on the same axis. Lines outside it are left out.
    pub fn timeline_on(&self, start: Timestamp, step: i64, count: usize) -> Vec<Bucket> {
        let from = minute_of(start);
        let mut buckets: Vec<Bucket> = (0..count)
            .map(|i| Bucket {
                start: at_minute(from + step * i as i64),
                minutes: step,
                errors: 0,
                warnings: 0,
                info: 0,
                other: 0,
            })
            .collect();
        for (m, c) in &self.per_minute {
            let offset = m - from;
            if offset < 0 {
                continue;
            }
            let Some(b) = buckets.get_mut((offset / step) as usize) else {
                continue;
            };
            b.errors += c[0];
            b.warnings += c[1];
            b.info += c[2];
            b.other += c[3];
        }
        buckets
    }

    fn field_stats(&self) -> Vec<FieldStat> {
        let mut stats: Vec<FieldStat> = self
            .fields
            .iter()
            .map(|(name, f)| {
                let mut top: Vec<(String, u64)> =
                    f.values.iter().map(|(v, n)| (v.clone(), *n)).collect();
                top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                top.truncate(5);
                FieldStat {
                    name: name.clone(),
                    lines: f.lines,
                    distinct: f.values.len(),
                    capped: f.overflow,
                    top,
                }
            })
            .collect();
        stats.sort_by(|a, b| b.lines.cmp(&a.lines).then(a.name.cmp(&b.name)));
        stats
    }
}

const DAY: i64 = 1440;
/// Minutes per bucket people read easily: up to a day, then weeks, months and quarters.
const STEPS: [i64; 17] = [
    1,
    2,
    5,
    10,
    15,
    30,
    60,
    120,
    180,
    360,
    720,
    DAY,
    2 * DAY,
    7 * DAY,
    14 * DAY,
    30 * DAY,
    91 * DAY,
];

fn minute_of(ts: Timestamp) -> i64 {
    ts.as_second().div_euclid(60)
}

/// The moment a minute starts; the first and last a time can be when it's outside them.
fn at_minute(minute: i64) -> Timestamp {
    Timestamp::from_second(minute.saturating_mul(60)).unwrap_or(if minute < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

/// Severity first, then count, so a rare fatal error is not buried under a flood of info lines.
/// A line that doesn't say how bad it is ranks with info.
fn worst_first(a: (&Key, &Group), b: (&Key, &Group)) -> std::cmp::Ordering {
    let rank = |k: &Key| k.0.unwrap_or(Level::Info);
    (rank(b.0).cmp(&rank(a.0)))
        .then(b.1.count.cmp(&a.1.count))
        .then(a.0.cmp(b.0))
}

/// Which timeline series a line counts in.
fn class(level: Option<Level>) -> usize {
    match level {
        Some(l) if l >= Level::Error => 0,
        Some(Level::Warn) => 1,
        Some(Level::Info) => 2,
        _ => 3,
    }
}

/// A one-line bar chart of counts, like ▁▂▅█▃.
pub fn sparkline(values: &[u64]) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    values
        .iter()
        .map(|v| {
            if *v == 0 {
                ' '
            } else {
                BARS[((*v * 7).div_ceil(max)) as usize]
            }
        })
        .collect()
}

impl Report {
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("lines      {}\n", self.total));
        if let (Some(f), Some(l)) = (self.first, self.last) {
            out.push_str(&format!("from       {}\nto         {}\n", f, l));
        }
        let levels: Vec<String> = Level::ALL
            .iter()
            .rev()
            .filter_map(|l| self.by_level.get(l.as_str()).map(|n| format!("{l} {n}")))
            .chain(self.by_level.get("none").map(|n| format!("none {n}")))
            .collect();
        out.push_str(&format!("levels     {}\n", levels.join(", ")));
        if let Some(p) = &self.error_rate_peak {
            out.push_str(&format!(
                "peak       {} errors in the minute from {}\n",
                p.errors, p.minute
            ));
        }
        if self.timeline.len() > 1 {
            let all: Vec<u64> = self
                .timeline
                .iter()
                .map(|b| b.errors + b.warnings + b.info + b.other)
                .collect();
            let errors: Vec<u64> = self.timeline.iter().map(|b| b.errors).collect();
            let step = self.timeline[0].minutes;
            out.push_str(&format!(
                "activity   {}  (one mark = {} min)\n",
                sparkline(&all),
                step
            ));
            if errors.iter().any(|e| *e > 0) {
                out.push_str(&format!("errors     {}\n", sparkline(&errors)));
            }
        }
        out.push_str("\n  count  level  pattern\n");
        for t in &self.top {
            let level = t.level.map_or("-".to_string(), |l| l.to_string());
            out.push_str(&format!("{:>7}  {:<5}  {}\n", t.count, level, t.pattern));
        }
        if self.other_patterns > 0 {
            out.push_str(&format!(
                "{:>7}  lines with rarer patterns\n",
                self.other_patterns
            ));
        }
        let shown: Vec<&FieldStat> = self
            .fields
            .iter()
            .filter(|f| !f.top.is_empty() && !f.capped && f.distinct <= 50)
            .take(5)
            .collect();
        if !shown.is_empty() {
            out.push_str("\n  field       top values\n");
            for f in shown {
                let values: Vec<String> = f.top.iter().map(|(v, n)| format!("{v} {n}")).collect();
                out.push_str(&format!("  {:<10}  {}\n", f.name, values.join(", ")));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_line;

    fn summary(lines: &[&str]) -> Summary {
        let mut s = Summary::default();
        for l in lines {
            s.add(&parse_line(l));
        }
        s
    }

    #[test]
    fn counts_groups_and_peaks() {
        let s = summary(&[
            r#"{"time":"2026-12-01T10:00:05Z","level":"error","msg":"payment 1001 failed"}"#,
            r#"{"time":"2026-12-01T10:00:30Z","level":"error","msg":"payment 1002 failed"}"#,
            r#"{"time":"2026-12-01T10:01:00Z","level":"info","msg":"request 7 ok"}"#,
            r#"{"time":"2026-12-01T10:01:01Z","level":"info","msg":"request 8 ok"}"#,
            r#"{"time":"2026-12-01T10:01:02Z","level":"info","msg":"request 9 ok"}"#,
            "no level here",
        ]);
        let r = s.report(10);
        assert_eq!(r.total, 6);
        assert_eq!(r.by_level["error"], 2);
        assert_eq!(r.by_level["none"], 1);
        assert_eq!(r.top[0].pattern, "payment <n> failed"); // severity beats count
        assert_eq!(r.top[0].count, 2);
        assert_eq!(r.top[1].count, 3);
        let peak = r.error_rate_peak.unwrap();
        assert_eq!(
            (peak.minute.to_string().as_str(), peak.errors),
            ("2026-12-01T10:00:00Z", 2)
        );
    }

    #[test]
    fn the_same_message_at_two_levels_is_two_groups() {
        let s = summary(&[
            r#"{"level":"error","msg":"GET /cart 502 in 9ms"}"#,
            r#"{"level":"info","msg":"GET /cart 200 in 3ms"}"#,
            r#"{"level":"info","msg":"GET /cart 200 in 4ms"}"#,
        ]);
        let top: Vec<_> = s
            .report(10)
            .top
            .iter()
            .map(|t| (t.level, t.count))
            .collect();
        assert_eq!(top, [(Some(Level::Error), 1), (Some(Level::Info), 2)]);
    }

    #[test]
    fn timeline_buckets_lines_by_level() {
        let s = summary(&[
            r#"{"time":"2026-12-01T10:00:05Z","level":"error","msg":"a"}"#,
            r#"{"time":"2026-12-01T10:00:30Z","level":"info","msg":"b"}"#,
            r#"{"time":"2026-12-01T10:02:00Z","level":"warn","msg":"c"}"#,
            r#"{"time":"2026-12-01T10:02:10Z","msg":"d"}"#,
        ]);
        let t = s.report(5).timeline;
        assert_eq!(t.len(), 3, "an empty minute in between still gets a bucket");
        assert_eq!((t[0].errors, t[0].info, t[0].minutes), (1, 1, 1));
        assert_eq!((t[1].errors + t[1].warnings + t[1].info + t[1].other), 0);
        assert_eq!((t[2].warnings, t[2].other), (1, 1));
    }

    #[test]
    fn long_spans_use_bigger_buckets() {
        let lines: Vec<String> = (0..300)
            .map(|m| {
                format!(
                    r#"{{"time":"2026-12-01T{:02}:{:02}:00Z","level":"info","msg":"x"}}"#,
                    10 + m / 60,
                    m % 60
                )
            })
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let t = summary(&refs).report(5).timeline;
        assert!(t.len() <= 60);
        assert_eq!(t[0].minutes, 5);
        assert_eq!(t.iter().map(|b| b.info).sum::<u64>(), 300);
    }

    #[test]
    fn never_more_than_sixty_buckets() {
        for last in [
            "2026-12-01T10:59:00Z",
            "2026-12-01T11:00:30Z",
            "2026-12-01T12:01:00Z",
            "2027-01-31T00:00:00Z",
            "2041-06-01T00:00:00Z",
            "9999-12-30T00:00:00Z",
        ] {
            let t = summary(&["2026-12-01T10:01:00Z INFO a", &format!("{last} ERROR b")])
                .report(5)
                .timeline;
            assert!(t.len() <= 60, "{last}: {}", t.len());
            assert_eq!((t[0].info, t.last().unwrap().errors), (1, 1), "{last}");
        }
        let t = summary(&["0001-01-01T00:00:00Z INFO a", "9999-12-30T00:00:00Z INFO b"]);
        assert!(t.report(5).timeline.len() <= 60);
    }

    #[test]
    fn a_log_of_unique_messages_stays_small_and_keeps_the_worst() {
        let word = |mut n: usize| {
            let mut w = String::from("job ");
            for _ in 0..5 {
                w.push((b'a' + (n % 26) as u8) as char);
                n /= 26;
            }
            w
        };
        let mut s = Summary::default();
        s.add(&parse_line("ERROR disk full"));
        for i in 0..45_000 {
            s.add(&parse_line(&format!("INFO {}", word(i))));
            s.add(&parse_line("INFO tick"));
        }
        assert!(s.groups.len() < 2 * MAX_PATTERNS);
        let r = s.report(2);
        assert_eq!(
            (r.top[0].pattern.as_str(), r.top[0].count),
            ("disk full", 1)
        );
        assert_eq!(
            (r.top[1].pattern.as_str(), r.top[1].count),
            ("tick", 45_000)
        );
        let kept: u64 = s.groups.values().map(|g| g.count).sum();
        assert_eq!(kept + r.other_patterns, r.total);
        assert!(r.render_text().contains("lines with rarer patterns"));
    }

    #[test]
    fn counts_field_values() {
        let s = summary(&[
            r#"{"level":"error","msg":"a","service":"payments","order":"1"}"#,
            r#"{"level":"error","msg":"a","service":"payments","order":"2"}"#,
            r#"{"level":"info","msg":"a","service":"api"}"#,
        ]);
        let f = s.report(5).fields;
        assert_eq!(f[0].name, "service");
        assert_eq!(
            f[0].top,
            vec![("payments".to_string(), 2), ("api".to_string(), 1)]
        );
        assert_eq!(
            (f[1].name.as_str(), f[1].lines, f[1].distinct),
            ("order", 2, 2)
        );
    }

    #[test]
    fn sparkline_scales_to_the_largest_count() {
        assert_eq!(sparkline(&[0, 1, 4, 8]), " ▂▅█");
    }

    #[test]
    fn merge_equals_single_pass() {
        let lines = [
            r#"{"time":"2026-12-01T10:00:05Z","level":"warn","msg":"slow 5ms"}"#,
            r#"{"time":"2026-12-01T09:00:00Z","level":"error","msg":"boom"}"#,
            r#"{"time":"2026-12-01T11:00:00Z","level":"warn","msg":"slow 9ms"}"#,
        ];
        let whole = summary(&lines).report(5);
        let merged = summary(&lines[..1]).merge(summary(&lines[1..])).report(5);
        assert_eq!(
            serde_json::to_string(&whole).unwrap(),
            serde_json::to_string(&merged).unwrap()
        );
    }
}
