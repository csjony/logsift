//! Parses --since / --until values.

use jiff::{SignedDuration, Timestamp, civil, tz::TimeZone};

use crate::parse::parse_ts_str;

/// Accepts an RFC 3339 time, a date (midnight UTC), a time of day such as "14:15" (the last time
/// it was that time, in UTC) or a duration such as "90s", "15m", "2h", "3d" or "1w" counted back
/// from `now`.
pub fn parse_time_arg(s: &str, now: Timestamp) -> Result<Timestamp, String> {
    let s = s.trim();
    let bad = || format!("cannot read time {s:?}; use RFC 3339, a date, 14:15 or e.g. 15m");
    let utc = |d: civil::DateTime| d.to_zoned(TimeZone::UTC).map(|z| z.timestamp()).ok();
    if let Some(ts) = parse_ts_str(s) {
        return Ok(ts);
    }
    if let Ok(d) = civil::Date::strptime("%Y-%m-%d", s) {
        return utc(d.at(0, 0, 0, 0)).ok_or_else(bad);
    }
    if let Ok(t) = civil::Time::strptime("%H:%M", s) {
        let today = now.to_zoned(TimeZone::UTC).date();
        let at = utc(today.to_datetime(t)).ok_or_else(bad)?;
        return if at <= now {
            Ok(at)
        } else {
            at.checked_sub(SignedDuration::from_hours(24))
                .map_err(|_| bad())
        };
    }
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: i64 = num.parse().map_err(|_| bad())?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return Err(format!("unknown unit in {s:?}; use s, m, h, d or w")),
    };
    n.checked_mul(seconds)
        .and_then(|n| now.checked_sub(SignedDuration::from_secs(n)).ok())
        .ok_or_else(|| format!("{s:?} is too long ago"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Result<String, String> {
        parse_time_arg(s, "2026-12-01T12:00:00Z".parse().unwrap()).map(|t| t.to_string())
    }

    #[test]
    fn relative_and_absolute() {
        for (arg, want) in [
            ("15m", "2026-12-01T11:45:00Z"),
            ("2d", "2026-11-29T12:00:00Z"),
            ("2026-11-30", "2026-11-30T00:00:00Z"),
            ("2026-11-30T08:00:00+02:00", "2026-11-30T06:00:00Z"),
            ("2026-11-30 08:00", "2026-11-30T08:00:00Z"),
            ("11:30", "2026-12-01T11:30:00Z"),
            ("14:15", "2026-11-30T14:15:00Z"), // not yet today, so yesterday's
        ] {
            assert_eq!(at(arg).as_deref(), Ok(want), "{arg}");
        }
    }

    #[test]
    fn rejects_nonsense() {
        for s in [
            "soon",
            "5y",
            "25:00",
            "2026-13-01",
            "",
            "-5m",
            "99999999999999w",
            "9999999w",
        ] {
            assert!(at(s).is_err(), "{s}");
        }
    }
}
