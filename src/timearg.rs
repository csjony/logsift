//! Parses --since / --until values.

use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::parse::parse_ts_str;

/// Accepts an RFC 3339 time, a date (midnight UTC) or a relative duration
/// such as "90s", "15m", "2h", "3d" or "1w" counted back from `now`.
pub fn parse_time_arg(s: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let s = s.trim();
    if let Some(ts) = parse_ts_str(s) {
        return Ok(ts);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).expect("midnight").and_utc());
    }
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: i64 = num
        .parse()
        .map_err(|_| format!("cannot read time {s:?}; use RFC 3339, a date or e.g. 15m"))?;
    let d = match unit {
        "s" => Duration::seconds(n),
        "m" => Duration::minutes(n),
        "h" => Duration::hours(n),
        "d" => Duration::days(n),
        "w" => Duration::weeks(n),
        _ => return Err(format!("unknown unit in {s:?}; use s, m, h, d or w")),
    };
    Ok(now - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        parse_ts_str("2026-12-01T12:00:00Z").unwrap()
    }

    #[test]
    fn relative_and_absolute() {
        assert_eq!(
            parse_time_arg("15m", now()).unwrap().to_rfc3339(),
            "2026-12-01T11:45:00+00:00"
        );
        assert_eq!(
            parse_time_arg("2d", now()).unwrap().to_rfc3339(),
            "2026-11-29T12:00:00+00:00"
        );
        assert_eq!(
            parse_time_arg("2026-11-30", now()).unwrap().to_rfc3339(),
            "2026-11-30T00:00:00+00:00"
        );
        assert_eq!(
            parse_time_arg("2026-11-30T08:00:00+02:00", now())
                .unwrap()
                .to_rfc3339(),
            "2026-11-30T06:00:00+00:00"
        );
    }

    #[test]
    fn rejects_nonsense() {
        assert!(parse_time_arg("soon", now()).is_err());
        assert!(parse_time_arg("5y", now()).is_err());
    }
}
