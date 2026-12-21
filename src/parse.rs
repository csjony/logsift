//! Turns one line of JSON, logfmt or plain text into a [`Record`].

use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde_json::Value;

use crate::record::{Format, Record};

const TS_KEYS: [&str; 5] = ["ts", "time", "timestamp", "@timestamp", "t"];
const LEVEL_KEYS: [&str; 4] = ["level", "lvl", "severity", "log.level"];
const MSG_KEYS: [&str; 4] = ["msg", "message", "event", "@message"];

static TEXT_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^
        \[?(?P<ts>\d{4}-\d{2}-\d{2}[T\ ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2})?)\]?\s*
        (?:\[?(?P<level>TRACE|DEBUG|INFO|NOTICE|WARN|WARNING|ERROR|ERR|FATAL|CRITICAL|CRIT)\]?:?\s+)?
        (?P<msg>.*)$",
    )
    .expect("valid regex")
});

static LEVEL_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[?(?P<level>TRACE|DEBUG|INFO|WARN|WARNING|ERROR|FATAL|CRITICAL)\]?:?\s+(?P<msg>.*)$",
    )
    .expect("valid regex")
});

static LOGFMT_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?P<key>[A-Za-z_][\w.@-]*)=(?:"(?P<quoted>(?:[^"\\]|\\.)*)"|(?P<bare>[^\s"]*))"#)
        .expect("valid regex")
});

/// Parse one line. Never fails: unknown shapes become a plain text record.
pub fn parse_line(line: &str) -> Record {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.starts_with('{')
        && let Some(r) = parse_json(trimmed)
    {
        return r;
    }
    if let Some(r) = parse_logfmt(trimmed) {
        return r;
    }
    parse_text(trimmed)
}

fn parse_json(line: &str) -> Option<Record> {
    let Value::Object(map) = serde_json::from_str::<Value>(line).ok()? else {
        return None;
    };
    let mut fields = BTreeMap::new();
    let (mut ts, mut level, mut message) = (None, None, None);
    for (k, v) in map {
        let text = match &v {
            Value::String(s) => s.clone(),
            Value::Null => continue,
            other => other.to_string(),
        };
        if ts.is_none() && TS_KEYS.contains(&k.as_str()) {
            ts = parse_ts_value(&v);
            if ts.is_some() {
                continue;
            }
        }
        if level.is_none() && LEVEL_KEYS.contains(&k.as_str()) {
            level = text.parse().ok();
            if level.is_some() {
                continue;
            }
        }
        if message.is_none() && MSG_KEYS.contains(&k.as_str()) {
            message = Some(text);
            continue;
        }
        fields.insert(k, text);
    }
    Some(Record {
        ts,
        level,
        message: message.unwrap_or_default(),
        fields,
        format: Format::Json,
    })
}

fn parse_logfmt(line: &str) -> Option<Record> {
    let mut fields = BTreeMap::new();
    let mut covered = 0usize;
    for cap in LOGFMT_PAIR.captures_iter(line) {
        let key = cap["key"].to_string();
        let value = match (cap.name("quoted"), cap.name("bare")) {
            (Some(q), _) => q.as_str().replace("\\\"", "\"").replace("\\\\", "\\"),
            (_, Some(b)) => b.as_str().to_string(),
            _ => String::new(),
        };
        covered += cap.get(0).map_or(0, |m| m.len());
        fields.insert(key, value);
    }
    // Treat the line as logfmt only when key=value pairs make up most of it
    // and it carries at least a level or a message.
    let has_core = LEVEL_KEYS
        .iter()
        .chain(MSG_KEYS.iter())
        .any(|k| fields.contains_key(*k));
    if fields.len() < 2 || !has_core || covered * 10 < line.trim().len() * 7 {
        return None;
    }
    let mut take = |keys: &[&str]| keys.iter().find_map(|k| fields.remove(*k));
    let ts = take(&TS_KEYS).and_then(|v| parse_ts_str(&v));
    let level = take(&LEVEL_KEYS).and_then(|v| v.parse().ok());
    let message = take(&MSG_KEYS).unwrap_or_default();
    Some(Record {
        ts,
        level,
        message,
        fields,
        format: Format::Logfmt,
    })
}

fn parse_text(line: &str) -> Record {
    let (mut ts, mut level, mut message) = (None, None, line.to_string());
    if let Some(c) = TEXT_PREFIX.captures(line) {
        ts = parse_ts_str(&c["ts"]);
        level = c.name("level").and_then(|m| m.as_str().parse().ok());
        message = c["msg"].to_string();
    } else if let Some(c) = LEVEL_ONLY.captures(line) {
        level = c["level"].parse().ok();
        message = c["msg"].to_string();
    }
    Record {
        ts,
        level,
        message,
        fields: BTreeMap::new(),
        format: Format::Text,
    }
}

fn parse_ts_value(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::String(s) => parse_ts_str(s),
        // Epoch seconds, milliseconds or nanoseconds.
        Value::Number(n) => {
            let f = n.as_f64()?;
            let (secs, nanos) = if f > 1e17 {
                ((f / 1e9) as i64, (f % 1e9) as u32)
            } else if f > 1e11 {
                ((f / 1e3) as i64, ((f % 1e3) * 1e6) as u32)
            } else {
                (f as i64, (f.fract() * 1e9) as u32)
            };
            Utc.timestamp_opt(secs, nanos).single()
        }
        _ => None,
    }
}

/// RFC 3339, or "YYYY-MM-DD HH:MM:SS[.fff]" taken as UTC.
pub fn parse_ts_str(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    let normalized = s.replace(',', ".");
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
    ] {
        if fmt.ends_with("%z") {
            if let Ok(dt) = DateTime::parse_from_str(&normalized, fmt) {
                return Some(dt.with_timezone(&Utc));
            }
        } else if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, fmt) {
            return Some(naive.and_utc());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::Level;

    #[test]
    fn json_line() {
        let r = parse_line(
            r#"{"time":"2026-12-01T10:00:00Z","level":"error","msg":"db timeout","route":"/pay","ms":512}"#,
        );
        assert_eq!(r.format, Format::Json);
        assert_eq!(r.level, Some(Level::Error));
        assert_eq!(r.message, "db timeout");
        assert_eq!(r.fields["route"], "/pay");
        assert_eq!(r.fields["ms"], "512");
        assert_eq!(r.ts.unwrap().to_rfc3339(), "2026-12-01T10:00:00+00:00");
    }

    #[test]
    fn json_epoch_millis_and_numeric_level() {
        let r = parse_line(r#"{"time":1764583200000,"level":40,"msg":"slow"}"#);
        assert_eq!(r.level, Some(Level::Warn));
        assert_eq!(r.ts.unwrap().to_rfc3339(), "2025-12-01T10:00:00+00:00");
    }

    #[test]
    fn logfmt_line_with_quotes() {
        let r = parse_line(
            r#"ts=2026-12-01T10:00:00Z level=warn msg="cache miss for \"user\"" key=u:42"#,
        );
        assert_eq!(r.format, Format::Logfmt);
        assert_eq!(r.level, Some(Level::Warn));
        assert_eq!(r.message, r#"cache miss for "user""#);
        assert_eq!(r.fields["key"], "u:42");
    }

    #[test]
    fn plain_text_with_timestamp_and_level() {
        let r = parse_line("2026-12-01 10:00:00,123 ERROR [worker-3] job 17 failed");
        assert_eq!(r.format, Format::Text);
        assert_eq!(r.level, Some(Level::Error));
        assert_eq!(r.message, "[worker-3] job 17 failed");
        assert!(r.ts.is_some());
    }

    #[test]
    fn plain_text_without_structure() {
        let r = parse_line("hello world");
        assert_eq!(
            (r.level, r.ts, r.message.as_str()),
            (None, None, "hello world")
        );
    }

    #[test]
    fn prose_with_an_equals_sign_is_not_logfmt() {
        let r = parse_line(
            "WARN the retry count went up because limit=3 was reached after a long wait",
        );
        assert_eq!(r.format, Format::Text);
        assert_eq!(r.level, Some(Level::Warn));
    }

    #[test]
    fn broken_json_falls_back_to_text() {
        let r = parse_line(r#"{"level":"info","msg":"cut off"#);
        assert_eq!(r.format, Format::Text);
    }
}
