use chrono::{DateTime, Utc};
use regex::Regex;

use crate::level::Level;
use crate::record::Record;

/// Every condition must hold for a record to match.
#[derive(Debug, Default)]
pub struct Filter {
    pub min_level: Option<Level>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// All patterns must match the raw line.
    pub include: Vec<Regex>,
    /// No pattern may match the raw line.
    pub exclude: Vec<Regex>,
    /// key=value pairs that must be present (exact match on structured fields).
    pub fields: Vec<(String, String)>,
}

impl Filter {
    pub fn matches(&self, raw: &str, r: &Record) -> bool {
        if let Some(min) = self.min_level {
            // Lines without a level are dropped once a level filter is set.
            if r.level.is_none_or(|l| l < min) {
                return false;
            }
        }
        if self.since.is_some() || self.until.is_some() {
            let Some(ts) = r.ts else { return false };
            if self.since.is_some_and(|s| ts < s) || self.until.is_some_and(|u| ts >= u) {
                return false;
            }
        }
        if !self.fields.iter().all(|(k, v)| r.fields.get(k) == Some(v)) {
            return false;
        }
        self.include.iter().all(|re| re.is_match(raw))
            && !self.exclude.iter().any(|re| re.is_match(raw))
    }

    /// True when a cheap substring test can rule lines out before parsing.
    pub fn is_empty(&self) -> bool {
        self.min_level.is_none()
            && self.since.is_none()
            && self.until.is_none()
            && self.include.is_empty()
            && self.exclude.is_empty()
            && self.fields.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse_line, parse_ts_str};

    #[test]
    fn level_time_regex_and_fields() {
        let line =
            r#"{"time":"2026-12-01T10:00:00Z","level":"error","msg":"db timeout","route":"/pay"}"#;
        let r = parse_line(line);
        let mut f = Filter {
            min_level: Some(Level::Warn),
            ..Default::default()
        };
        assert!(f.matches(line, &r));
        f.min_level = Some(Level::Fatal);
        assert!(!f.matches(line, &r));

        let f = Filter {
            since: parse_ts_str("2026-12-01T10:00:00Z"),
            until: parse_ts_str("2026-12-01T10:00:01Z"),
            ..Default::default()
        };
        assert!(f.matches(line, &r));

        let f = Filter {
            include: vec![Regex::new("time.?out").unwrap()],
            exclude: vec![Regex::new("/health").unwrap()],
            ..Default::default()
        };
        assert!(f.matches(line, &r));

        let f = Filter {
            fields: vec![("route".into(), "/cart".into())],
            ..Default::default()
        };
        assert!(!f.matches(line, &r));
    }

    #[test]
    fn time_filter_drops_lines_without_time() {
        let r = parse_line("just text");
        let f = Filter {
            since: parse_ts_str("2026-01-01T00:00:00Z"),
            ..Default::default()
        };
        assert!(!f.matches("just text", &r));
    }
}
