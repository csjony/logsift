use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, DurationRound, TimeDelta, Utc};
use serde::Serialize;

use crate::fingerprint::fingerprint;
use crate::level::Level;
use crate::record::Record;

#[derive(Debug, Default, Clone)]
struct Group {
    count: u64,
    example: String,
    worst: Option<Level>,
}

/// Accumulates statistics; summaries from different files are merged.
#[derive(Debug, Default, Clone)]
pub struct Summary {
    total: u64,
    by_level: BTreeMap<Level, u64>,
    unlevelled: u64,
    groups: HashMap<String, Group>,
    errors_per_minute: BTreeMap<DateTime<Utc>, u64>,
    first: Option<DateTime<Utc>>,
    last: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub total: u64,
    pub by_level: BTreeMap<String, u64>,
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
    pub error_rate_peak: Option<Peak>,
    pub top: Vec<TopMessage>,
}

#[derive(Debug, Serialize)]
pub struct Peak {
    pub minute: DateTime<Utc>,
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
    pub fn add(&mut self, r: &Record) {
        self.total += 1;
        match r.level {
            Some(l) => *self.by_level.entry(l).or_default() += 1,
            None => self.unlevelled += 1,
        }
        if let Some(ts) = r.ts {
            self.first = Some(self.first.map_or(ts, |f| f.min(ts)));
            self.last = Some(self.last.map_or(ts, |l| l.max(ts)));
            if r.level.is_some_and(|l| l >= Level::Error) {
                let minute = ts.duration_trunc(TimeDelta::minutes(1)).unwrap_or(ts);
                *self.errors_per_minute.entry(minute).or_default() += 1;
            }
        }
        let g = self.groups.entry(fingerprint(&r.message)).or_default();
        g.count += 1;
        if g.example.is_empty() {
            g.example = r.message.chars().take(200).collect();
        }
        g.worst = g.worst.max(r.level);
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
            mine.worst = mine.worst.max(g.worst);
        }
        for (m, n) in other.errors_per_minute {
            *self.errors_per_minute.entry(m).or_default() += n;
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

    /// Top groups are ordered by severity first, then by count, so a rare
    /// fatal error is not buried under a flood of info lines.
    pub fn report(&self, top: usize) -> Report {
        let mut groups: Vec<_> = self.groups.iter().collect();
        groups.sort_by(|(ka, a), (kb, b)| {
            b.worst
                .cmp(&a.worst)
                .then(b.count.cmp(&a.count))
                .then(ka.cmp(kb))
        });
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
                .errors_per_minute
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                .map(|(m, n)| Peak {
                    minute: *m,
                    errors: *n,
                }),
            top: groups
                .into_iter()
                .take(top)
                .map(|(k, g)| TopMessage {
                    count: g.count,
                    level: g.worst,
                    pattern: k.clone(),
                    example: g.example.clone(),
                })
                .collect(),
        }
    }
}

impl Report {
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("lines      {}\n", self.total));
        if let (Some(f), Some(l)) = (self.first, self.last) {
            out.push_str(&format!(
                "from       {}\nto         {}\n",
                f.to_rfc3339(),
                l.to_rfc3339()
            ));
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
                p.errors,
                p.minute.to_rfc3339()
            ));
        }
        out.push_str("\n  count  level  pattern\n");
        for t in &self.top {
            let level = t.level.map_or("-".to_string(), |l| l.to_string());
            out.push_str(&format!("{:>7}  {:<5}  {}\n", t.count, level, t.pattern));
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
            (peak.minute.to_rfc3339().as_str(), peak.errors),
            ("2026-12-01T10:00:00+00:00", 2)
        );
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
