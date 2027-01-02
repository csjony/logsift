//! The same parsing, filtering and summary code as the `logsift` CLI, exposed to the
//! browser. Everything runs on the visitor's machine; no log text leaves the page.

use jiff::Timestamp;
use regex::Regex;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use logsift::filter::Filter;
use logsift::level::Level;
use logsift::parse::parse_line_at;
use logsift::record::Record;
use logsift::summary::{Bucket, Report, Summary};
use logsift::timearg::parse_time_arg;

/// Filter options as the page sends them.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Options {
    pub level: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    #[serde(rename = "match")]
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub fields: Vec<String>,
    /// Message patterns, as the summary gives them.
    pub patterns: Vec<String>,
    pub not_patterns: Vec<String>,
    pub ignore_case: bool,
    /// Milliseconds since the epoch, so "15m" means 15 minutes before the page's clock.
    pub now_ms: i64,
    pub limit: usize,
    pub top: usize,
}

#[derive(Debug, Serialize)]
pub struct Hit {
    pub line: usize,
    pub raw: String,
    pub record: Record,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub lines: usize,
    pub matched: usize,
    pub hits: Vec<Hit>,
    pub summary: Report,
    /// Every line over time, and the matching ones on the same buckets, for the chart.
    pub activity: Vec<Bucket>,
    pub matched_activity: Vec<Bucket>,
}

pub fn build_filter(o: &Options) -> Result<Filter, String> {
    let now = Timestamp::from_millisecond(o.now_ms).unwrap_or_default();
    let regex = |p: &String| {
        let p = if o.ignore_case {
            format!("(?i){p}")
        } else {
            p.clone()
        };
        Regex::new(&p).map_err(|e| format!("invalid regex {p:?}: {e}"))
    };
    let time = |s: &Option<String>| {
        s.as_deref()
            .filter(|v| !v.trim().is_empty())
            .map(|v| parse_time_arg(v.trim(), now))
            .transpose()
    };
    let fields = o
        .fields
        .iter()
        .filter(|kv| !kv.trim().is_empty())
        .map(|kv| {
            kv.split_once('=')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .ok_or_else(|| format!("field filter {kv:?} must look like key=value"))
        })
        .collect::<Result<_, _>>()?;
    let min_level = match o.level.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(l) => Some(
            l.parse::<Level>()
                .map_err(|_| format!("unknown level {l:?}"))?,
        ),
    };
    Ok(Filter {
        min_level,
        since: time(&o.since)?,
        until: time(&o.until)?,
        include: o
            .include
            .iter()
            .filter(|p| !p.is_empty())
            .map(regex)
            .collect::<Result<_, _>>()?,
        exclude: o
            .exclude
            .iter()
            .filter(|p| !p.is_empty())
            .map(regex)
            .collect::<Result<_, _>>()?,
        fields,
        patterns: o.patterns.clone(),
        not_patterns: o.not_patterns.clone(),
    })
}

/// Runs a search and a summary over `logs` in one pass.
pub fn analyse(logs: &str, o: &Options) -> Result<Output, String> {
    let filter = build_filter(o)?;
    let now = Timestamp::from_millisecond(o.now_ms).unwrap_or_default();
    let limit = if o.limit == 0 { 200 } else { o.limit };
    let mut summary = Summary::default();
    let mut everything = Summary::default();
    let mut hits = Vec::new();
    let (mut lines, mut matched) = (0, 0);
    for (i, raw) in logs.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        lines += 1;
        let record = parse_line_at(raw, now);
        everything.add_activity(&record);
        if !filter.matches(raw, &record) {
            continue;
        }
        matched += 1;
        summary.add(&record);
        if hits.len() < limit {
            hits.push(Hit {
                line: i + 1,
                raw: raw.to_string(),
                record,
            });
        }
    }
    let (activity, matched_activity) = match everything.timeline_grid() {
        Some((start, step, count)) => (
            everything.timeline_on(start, step, count),
            summary.timeline_on(start, step, count),
        ),
        None => (Vec::new(), Vec::new()),
    };
    Ok(Output {
        lines,
        matched,
        hits,
        summary: summary.report(if o.top == 0 { 8 } else { o.top }),
        activity,
        matched_activity,
    })
}

/// Entry point for the page: options as JSON in, results as JSON out.
#[wasm_bindgen]
pub fn run(logs: &str, options_json: &str) -> Result<String, JsError> {
    let o: Options =
        serde_json::from_str(options_json).map_err(|e| JsError::new(&e.to_string()))?;
    let out = analyse(logs, &o).map_err(|e| JsError::new(&e))?;
    serde_json::to_string(&out).map_err(|e| JsError::new(&e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGS: &str = r#"{"ts":"2026-12-01T10:00:00Z","level":"info","msg":"user 42 signed in","user":"42"}
ts=2026-12-01T10:00:05Z level=error msg="payment 9911 failed" user=42
2026-12-01T10:00:09Z WARN disk at 91%"#;

    #[test]
    fn filters_by_level_and_counts_fields() {
        let o = Options {
            level: Some("warn".into()),
            now_ms: 0,
            ..Default::default()
        };
        let out = analyse(LOGS, &o).unwrap();
        assert_eq!(out.lines, 3);
        assert_eq!(out.matched, 2);
        assert_eq!(out.summary.total, 2);
        let user = out
            .summary
            .fields
            .iter()
            .find(|f| f.name == "user")
            .unwrap();
        assert_eq!((user.lines, user.top[0].0.as_str()), (1, "42"));
        // The chart shows all three lines, and the two that match, on the same buckets.
        let all: u64 = out
            .activity
            .iter()
            .map(|b| b.errors + b.warnings + b.info + b.other)
            .sum();
        let hit: u64 = out
            .matched_activity
            .iter()
            .map(|b| b.errors + b.warnings + b.info + b.other)
            .sum();
        assert_eq!((all, hit), (3, 2));
        assert_eq!(out.activity.len(), out.matched_activity.len());
    }

    #[test]
    fn reports_bad_input() {
        let o = Options {
            include: vec!["(".into()],
            ..Default::default()
        };
        assert!(analyse(LOGS, &o).unwrap_err().contains("invalid regex"));
        let o = Options {
            fields: vec!["nokey".into()],
            ..Default::default()
        };
        assert!(analyse(LOGS, &o).is_err());
    }
}
