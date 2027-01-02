//! Turns one line of JSON, logfmt, web server, syslog or plain text into a [`Record`].

use std::collections::BTreeMap;
use std::sync::LazyLock;

use jiff::{Timestamp, civil, fmt::strtime, tz::TimeZone};
use regex::Regex;
use serde_json::{Map, Value};

use crate::input::without_colours;
use crate::level::Level;
use crate::record::{Format, Record};

// In order of preference, for lines that have more than one.
const TS_KEYS: [&str; 7] = [
    "ts",
    "time",
    "timestamp",
    "@timestamp",
    "asctime",
    "t",
    "__REALTIME_TIMESTAMP", // journalctl -o json
];
const LEVEL_KEYS: [&str; 7] = [
    "level",
    "lvl",
    "severity",
    "levelname",
    "log.level",
    "severity_text",
    "PRIORITY",
];
const MSG_KEYS: [&str; 5] = ["msg", "message", "@message", "event", "MESSAGE"];
/// Objects inside objects become "http.status"; below this depth they stay JSON text.
const MAX_DEPTH: usize = 6;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("valid regex")
}

const ISO: &str =
    r"\d{4}[-/]\d{2}[-/]\d{2}[T\ ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|\ ?[+-]\d{2}:?\d{2})?";
const LEVEL: &str =
    "TRACE|DEBUG|INFO|NOTICE|WARN|WARNING|ERROR|ERR|FATAL|CRITICAL|CRIT|ALERT|EMERG|PANIC";

static TEXT_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?x)^
        \[?(?P<ts>{ISO})\]?\s*
        (?:
          -\s+(?P<logger>\S+)\s+-\s+(?P<l1>{LEVEL})\s+-\s+      # Python's usual format
          | (?: \[(?P<l2>(?i:{LEVEL}))\] | (?P<l3>{LEVEL}) ):?\s+
        )?
        (?P<msg>.*)$"
    ))
});

static LEVEL_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^(?:\[(?P<l1>(?i:{LEVEL}))\]:?|(?P<l2>{LEVEL}):?|(?P<l3>(?i:debug|info|warning|error|fatal|critical)):)\s+(?P<msg>.*)$"
    ))
});

static LOGFMT_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?P<key>[A-Za-z_][\w.@-]*)=(?:"(?P<quoted>(?:[^"\\]|\\.)*)"|(?P<bare>[^\s"]*))"#)
});

/// The "combined" format of nginx and Apache, and the shorter "common" one.
static ACCESS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?x)^(?P<client>\S+)\ \S+\ (?P<user>\S+)\ \[(?P<ts>\d{2}/[A-Za-z]{3}/\d{4}:\d{2}:\d{2}:\d{2}\ [+-]\d{4})\]
        \ "(?P<request>(?:[^"\\]|\\.)*)"\ (?P<status>\d{3})\ (?P<bytes>\d+|-)
        (?:\ "(?P<referer>(?:[^"\\]|\\.)*)"\ "(?P<agent>(?:[^"\\]|\\.)*)")?"#,
    )
});

/// What follows the level in nginx's error log: process, connection, message, then where it happened.
static NGINX_ERROR: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?P<pid>\d+)\#\d+: (?:\*\d+ )?(?P<msg>.*)$"));
static NGINX_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#", (?P<key>client|server|request|upstream|host|referrer): (?:"(?P<quoted>[^"]*)"|(?P<bare>[^,]*))"#,
    )
});

/// syslog as files have it: "Dec  1 10:00:00 web1 sshd[811]: ...", or with a full time, as newer
/// rsyslog writes it. The second kind needs a process number or a well-known name, since
/// "<time> word word: text" could be anything.
static SYSLOG: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?x)^(?:<(?P<pri>\d{1,3})>)?
        (?:
          (?P<old>[A-Z][a-z]{2}\ [\ \d]\d\ \d{2}:\d{2}:\d{2})\ (?P<host>\S+)\ (?P<app>[^\s:\[]+)(?:\[(?P<pid>\d+)\])?
          | (?P<iso>\d{4}-\d{2}-\d{2}T\S+)\ (?P<host2>\S+)\ (?:(?P<app2>[^\s:\[]+)\[(?P<pid2>\d+)\]|(?P<app3>kernel|sudo|su|CRON))
        ):\ ?(?P<msg>.*)$")
});

/// A container's line as Kubernetes keeps it in /var/log/containers.
static CRI: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?P<ts>\d{4}-\d{2}-\d{2}T\S+) (?P<stream>stdout|stderr) [FP] (?P<line>.*)$")
});

/// Parse one line. Never fails: unknown shapes become a plain text record. Classic syslog has no
/// year in its times, so they are left out; [`parse_line_at`] can fill them in.
pub fn parse_line(line: &str) -> Record {
    parse(line, None, true)
}

/// Like [`parse_line`], for logs read at `now`: a time without a year is the latest one that isn't
/// in the future.
pub fn parse_line_at(line: &str, now: Timestamp) -> Record {
    parse(line, Some(now), true)
}

fn parse(line: &str, now: Option<Timestamp>, outer: bool) -> Record {
    let line = without_colours(line.trim_end_matches(['\r', '\n']));
    let line = line.as_ref();
    let first = line.as_bytes().first().copied().unwrap_or(b' ');
    if first == b'{' {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) {
            return match container_line(&map).filter(|_| outer) {
                Some((text, stream)) => {
                    let when = map.get("time").and_then(|t| parse_ts_str(t.as_str()?));
                    inside(parse(text, now, false), when, stream)
                }
                None => from_json(map),
            };
        }
    } else if line.contains("\" ") && line.contains("] \"") {
        if let Some(r) = parse_access(line) {
            return r;
        }
    } else if outer
        && first.is_ascii_digit()
        && (line.contains(" stdout ") || line.contains(" stderr "))
        && let Some(c) = CRI.captures(line)
    {
        let r = parse(&c["line"], now, false);
        return inside(r, parse_ts_str(&c["ts"]), &c["stream"]);
    }
    if line.contains('=')
        && let Some(r) = parse_logfmt(line)
    {
        return r;
    }
    if matches!(first, b'<' | b'A'..=b'Z' | b'0'..=b'9')
        && let Some(r) = parse_syslog(line, now)
    {
        return r;
    }
    parse_text(line)
}

/// Docker's json-file log wraps what the program wrote: {"log":"...\n","stream":"stdout","time":"..."}.
fn container_line(map: &Map<String, Value>) -> Option<(&str, &str)> {
    let text = map.get("log")?.as_str()?;
    Some((text, map.get("stream")?.as_str()?))
}

/// A line found inside a container's: the program's own time wins over when it was collected.
fn inside(mut r: Record, collected: Option<Timestamp>, stream: &str) -> Record {
    r.ts = r.ts.or(collected);
    r.fields
        .entry("stream".into())
        .or_insert_with(|| stream.into());
    r
}

fn flatten(
    prefix: &str,
    map: Map<String, Value>,
    depth: usize,
    out: &mut BTreeMap<String, String>,
) {
    for (k, v) in map {
        let key = if prefix.is_empty() {
            k
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::Null => {}
            Value::Object(inner) if depth < MAX_DEPTH => flatten(&key, inner, depth + 1, out),
            Value::String(s) => {
                out.insert(key, s);
            }
            other => {
                out.insert(key, other.to_string());
            }
        }
    }
}

fn from_json(map: Map<String, Value>) -> Record {
    let mut fields = BTreeMap::new();
    flatten("", map, 0, &mut fields);
    // What can't be read as a time or level stays a field, rather than disappear.
    let ts = take(&mut fields, &TS_KEYS, parse_ts_str);
    let level = take(&mut fields, &LEVEL_KEYS, |v| v.parse().ok());
    let message = MSG_KEYS.iter().find_map(|k| fields.remove(*k));
    Record {
        ts,
        level,
        message: message.unwrap_or_default(),
        fields,
        format: Format::Json,
    }
}

/// Removes and returns the first of `keys` that `read` can make sense of.
fn take<T>(
    from: &mut BTreeMap<String, String>,
    keys: &[&str],
    read: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    let (key, value) = keys.iter().find_map(|k| Some((*k, read(from.get(*k)?)?)))?;
    from.remove(key);
    Some(value)
}

fn parse_logfmt(line: &str) -> Option<Record> {
    let mut fields = BTreeMap::new();
    let mut covered = 0usize;
    for cap in LOGFMT_PAIR.captures_iter(line) {
        let key = cap["key"].to_string();
        let value = match (cap.name("quoted"), cap.name("bare")) {
            (Some(q), _) => unescape(q.as_str()),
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
    let ts = take(&mut fields, &TS_KEYS, parse_ts_str);
    let level = take(&mut fields, &LEVEL_KEYS, |v| v.parse().ok());
    let message = MSG_KEYS.iter().find_map(|k| fields.remove(*k));
    Some(Record {
        ts,
        level,
        message: message.unwrap_or_default(),
        fields,
        format: Format::Logfmt,
    })
}

/// Undoes \", \\, \n and \t in one pass, so an escaped backslash before a quote stays what it was.
fn unescape(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(e @ ('"' | '\\')) => out.push(e),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

fn parse_access(line: &str) -> Option<Record> {
    let c = ACCESS.captures(line)?;
    let ts = strtime::parse("%d/%b/%Y:%H:%M:%S %z", &c["ts"])
        .and_then(|t| t.to_timestamp())
        .ok();
    let status = &c["status"];
    let mut fields = BTreeMap::new();
    let mut put = |k: &str, v: Option<&str>| {
        if let Some(v) = v.filter(|v| !v.is_empty() && *v != "-") {
            fields.insert(k.to_string(), v.to_string());
        }
    };
    for k in ["client", "user", "status", "bytes", "referer", "agent"] {
        put(k, c.name(k).map(|m| m.as_str()));
    }
    // "GET /cart?id=7 HTTP/1.1". Scanners also send things that aren't a request at all.
    let request = &c["request"];
    let mut parts = request.split(' ');
    let message = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(method), Some(target), Some(proto), None) if proto.starts_with("HTTP/") => {
            let (path, query) = target.split_once('?').unwrap_or((target, ""));
            put("method", Some(method));
            put("path", Some(path));
            put("query", Some(query));
            format!("{method} {path} {status}")
        }
        _ => format!("{request} {status}"),
    };
    let level = match status.as_bytes()[0] {
        b'5' => Level::Error,
        b'4' => Level::Warn,
        _ => Level::Info,
    };
    Some(Record {
        ts,
        level: Some(level),
        message,
        fields,
        format: Format::Access,
    })
}

fn parse_syslog(line: &str, now: Option<Timestamp>) -> Option<Record> {
    // Cheap to rule out: a month's name, "<priority>", or a full ISO time.
    let b = line.as_bytes();
    let plausible = match b[0] {
        b'<' => true,
        b'A'..=b'Z' => b.get(3) == Some(&b' ') && b.get(9) == Some(&b':'),
        _ => b.get(10) == Some(&b'T'),
    };
    if !plausible {
        return None;
    }
    let c = SYSLOG.captures(line)?;
    let group = |names: [&str; 3]| {
        names
            .into_iter()
            .find_map(|n| c.name(n))
            .map(|m| m.as_str().to_string())
    };
    let ts = match c.name("iso") {
        // Not a time after all ("2026-12-01T10:00:00,123 ..."): leave it to the plain text rules.
        Some(iso) => Some(parse_ts_str(iso.as_str())?),
        None => now.and_then(|now| year_from(&c["old"], now)),
    };
    let text = &c["msg"];
    let from_priority = c
        .name("pri")
        .and_then(|p| p.as_str().parse::<u32>().ok())
        .and_then(|p| (p % 8).to_string().parse().ok());
    let (level, message) = match LEVEL_ONLY.captures(text) {
        Some(m) => (level_in(&m), m["msg"].to_string()),
        None => (None, text.to_string()),
    };
    let mut fields = BTreeMap::new();
    for (k, v) in [
        ("host", group(["host", "host2", "host2"])),
        ("app", group(["app", "app2", "app3"])),
        ("pid", group(["pid", "pid2", "pid2"])),
    ] {
        if let Some(v) = v {
            fields.insert(k.to_string(), v);
        }
    }
    Some(Record {
        ts,
        level: from_priority.or(level),
        message,
        fields,
        format: Format::Syslog,
    })
}

/// "Dec  1 10:00:00" in the latest year that doesn't put it in the future, taken as UTC. A day of
/// slack covers servers on local time.
fn year_from(s: &str, now: Timestamp) -> Option<Timestamp> {
    let latest = now.as_second() + 86_400;
    let year = now.to_zoned(TimeZone::UTC).year();
    // Eight years back always holds a 29 February.
    (0..=8)
        .map(|back| year + 1 - back)
        .filter_map(|y| civil::DateTime::strptime("%Y %b %e %H:%M:%S", format!("{y} {s}")).ok())
        .filter_map(|d| d.to_zoned(TimeZone::UTC).ok())
        .map(|z| z.timestamp())
        .find(|t| t.as_second() <= latest)
}

fn level_in(c: &regex::Captures) -> Option<Level> {
    ["l1", "l2", "l3"]
        .iter()
        .find_map(|n| c.name(n))
        .and_then(|m| m.as_str().parse().ok())
}

fn parse_text(line: &str) -> Record {
    let (mut ts, mut level, mut message) = (None, None, line.to_string());
    let mut fields = BTreeMap::new();
    if let Some(c) = TEXT_PREFIX.captures(line) {
        ts = parse_ts_str(&c["ts"]);
        level = level_in(&c);
        message = c["msg"].to_string();
        if let Some(l) = c.name("logger") {
            fields.insert("logger".into(), l.as_str().into());
        }
        if c.name("l2").is_some()
            && let Some(n) = NGINX_ERROR.captures(&message)
        {
            fields.insert("pid".into(), n["pid"].into());
            let all = n["msg"].to_string();
            let mut end = all.len();
            for p in NGINX_PAIR.captures_iter(&all) {
                end = end.min(p.get(0).map_or(end, |m| m.start()));
                let v = p.name("quoted").or(p.name("bare"));
                fields.insert(p["key"].into(), v.map_or("", |m| m.as_str()).into());
            }
            message = all[..end].to_string();
        }
    } else if let Some(c) = LEVEL_ONLY.captures(line) {
        level = level_in(&c);
        message = c["msg"].to_string();
    }
    Record {
        ts,
        level,
        message,
        fields,
        format: Format::Text,
    }
}

/// Seconds, milliseconds, microseconds or nanoseconds since 1970, told apart by size. Anything
/// that would be before 1973 is some other number: a duration, a counter.
fn epoch(n: i64) -> Option<Timestamp> {
    match n {
        100_000_000..100_000_000_000 => Timestamp::from_second(n).ok(),
        100_000_000_000..100_000_000_000_000 => Timestamp::from_millisecond(n).ok(),
        100_000_000_000_000..100_000_000_000_000_000 => Timestamp::from_microsecond(n).ok(),
        100_000_000_000_000_000.. => Timestamp::from_nanosecond(n.into()).ok(),
        _ => None,
    }
}

fn epoch_seconds(f: f64) -> Option<Timestamp> {
    if !(1e8..1e11).contains(&f) {
        return None;
    }
    // Microseconds are as fine as a float this size gets.
    Timestamp::from_microsecond((f * 1e6).round() as i64).ok()
}

/// RFC 3339, "YYYY-MM-DD HH:MM[:SS[.fff]]" taken as UTC, or seconds since 1970.
pub fn parse_ts_str(s: &str) -> Option<Timestamp> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() >= 9 && b.iter().all(|c| c.is_ascii_digit()) {
        return epoch(s.parse().ok()?);
    }
    if b.len() > 11 && b[10] == b'.' && b[..10].iter().all(|c| c.is_ascii_digit()) {
        return epoch_seconds(s.parse().ok()?);
    }
    // From here it has to start like a date and go on to a time.
    if b.len() < 16 || !b[0].is_ascii_digit() || b[13] != b':' {
        return None;
    }
    if let Ok(ts) = s.parse::<Timestamp>() {
        return Some(ts);
    }
    // "2026/12/01 10:00:00,123 +0100": slashes, a comma, a space before the offset.
    let (date, time) = s.split_at_checked(10)?;
    let tidy = format!("{}{}", date.replace('/', "-"), time.replace(',', "."));
    let (main, offset) = match tidy.rfind(" +").or(tidy.rfind(" -")) {
        Some(i) if i > 10 => (&tidy[..i], &tidy[i + 1..]),
        _ => (tidy.as_str(), ""),
    };
    if let Ok(ts) = format!("{main}{offset}").parse::<Timestamp>() {
        return Some(ts);
    }
    let local: civil::DateTime = main.parse().ok()?;
    offset
        .is_empty()
        .then(|| local.to_zoned(TimeZone::UTC).ok())
        .flatten()
        .map(|z| z.timestamp())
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
        assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T10:00:00Z");
    }

    #[test]
    fn json_epoch_millis_and_numeric_level() {
        let r = parse_line(r#"{"time":1764583200000,"level":40,"msg":"slow"}"#);
        assert_eq!(r.level, Some(Level::Warn));
        assert_eq!(r.ts.unwrap().to_string(), "2025-12-01T10:00:00Z");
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

    fn at(s: &str) -> Option<String> {
        parse_ts_str(s).map(|t| t.to_string())
    }

    #[test]
    fn times_as_programs_write_them() {
        let want = Some("2026-12-01T10:00:00.5Z".to_string());
        for s in [
            "2026-12-01T10:00:00.5Z",
            "2026-12-01 10:00:00.5",
            "2026-12-01 10:00:00,500",
            "2026/12/01 10:00:00.500",
            "2026-12-01T11:00:00.5+01:00",
            "2026-12-01 11:00:00,500 +0100",
            "2026-12-01T05:30:00.5-0430",
            "1796119200.5",
            "1796119200500",
            "1796119200500000",
            "1796119200500000000",
        ] {
            assert_eq!(at(s), want, "{s}");
        }
        for s in [
            "12",
            "20261",
            "2026-12-01",
            "2026-13-01 10:00:00",
            "not a time at all",
            "é026-12-01T10:00:00",
        ] {
            assert_eq!(at(s), None, "{s}");
        }
    }

    #[test]
    fn nested_objects_become_dotted_fields() {
        let r = parse_line(
            r#"{"@timestamp":"2026-12-01T10:00:00Z","log":{"level":"error"},"message":"x","http":{"response":{"status":502}},"tags":["a","b"]}"#,
        );
        assert_eq!(r.level, Some(Level::Error));
        assert_eq!(r.fields["http.response.status"], "502");
        assert_eq!(r.fields["tags"], r#"["a","b"]"#);
    }

    #[test]
    fn the_message_wins_over_the_event_name() {
        let r = parse_line(r#"{"event":"login","msg":"ada signed in","level":"loud","t":5}"#);
        assert_eq!(r.message, "ada signed in");
        // What can't be read as a level or a time isn't thrown away.
        assert_eq!((r.level, r.ts), (None, None));
        assert_eq!(
            (&*r.fields["level"], &*r.fields["t"], &*r.fields["event"]),
            ("loud", "5", "login")
        );
        let r = parse_line("ts=yesterday level=loud msg=hi n=1");
        assert_eq!(
            (&*r.fields["ts"], &*r.fields["level"]),
            ("yesterday", "loud")
        );
    }

    #[test]
    fn an_escaped_backslash_before_a_quote() {
        let r = parse_line(r#"level=info msg="open C:\\logs\\" n=1"#);
        assert_eq!(r.message, r"open C:\logs\");
    }

    #[test]
    fn nginx_access_line() {
        let r = parse_line(
            r#"203.0.113.9 - ada [01/Dec/2026:11:00:00 +0100] "POST /cart/7?ref=mail HTTP/2.0" 502 157 "https://shop.example/" "Mozilla/5.0 (X11)" 0.204"#,
        );
        assert_eq!(r.format, Format::Access);
        assert_eq!(r.level, Some(Level::Error));
        assert_eq!(r.message, "POST /cart/7 502");
        assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T10:00:00Z");
        let want = [
            ("agent", "Mozilla/5.0 (X11)"),
            ("bytes", "157"),
            ("client", "203.0.113.9"),
            ("method", "POST"),
            ("path", "/cart/7"),
            ("query", "ref=mail"),
            ("referer", "https://shop.example/"),
            ("status", "502"),
            ("user", "ada"),
        ];
        assert!(
            r.fields
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .eq(want)
        );
        // A scanner speaking TLS to the plain port.
        let r = parse_line(
            r#"198.51.100.4 - - [01/Dec/2026:10:00:00 +0000] "\x16\x03\x01" 400 157 "-" "-""#,
        );
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Warn), r"\x16\x03\x01 400")
        );
    }

    #[test]
    fn nginx_error_line() {
        let r = parse_line(
            r#"2026/12/01 10:00:00 [error] 812#812: *57 connect() failed (111: Connection refused) while connecting to upstream, client: 203.0.113.9, server: shop.example, request: "GET /cart HTTP/1.1", upstream: "http://127.0.0.1:3000/cart", host: "shop.example""#,
        );
        assert_eq!(r.level, Some(Level::Error));
        assert_eq!(
            r.message,
            "connect() failed (111: Connection refused) while connecting to upstream"
        );
        assert_eq!(r.fields["upstream"], "http://127.0.0.1:3000/cart");
        assert_eq!(
            (&*r.fields["client"], &*r.fields["pid"]),
            ("203.0.113.9", "812")
        );
    }

    #[test]
    fn syslog_lines() {
        let now: Timestamp = "2027-01-02T09:00:00Z".parse().unwrap();
        let p = |l: &str| parse_line_at(l, now);
        let r = p(
            "Dec  1 10:00:00 web1 sshd[811]: Failed password for root from 203.0.113.9 port 4022 ssh2",
        );
        assert_eq!(r.format, Format::Syslog);
        // Last December, not the one to come.
        assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T10:00:00Z");
        assert_eq!(
            (&*r.fields["host"], &*r.fields["app"], &*r.fields["pid"]),
            ("web1", "sshd", "811")
        );
        assert!(r.message.starts_with("Failed password"));
        assert_eq!(
            p("Jan  2 08:59:00 web1 cron[1]: x").ts.unwrap().to_string(),
            "2027-01-02T08:59:00Z"
        );
        assert_eq!(
            p("Feb 29 08:00:00 web1 cron[1]: x").ts.unwrap().to_string(),
            "2024-02-29T08:00:00Z"
        );
        // Without a clock there is no year to put it in.
        assert_eq!(parse_line("Dec  1 10:00:00 web1 sshd[811]: x").ts, None);

        let r = p("<11>Dec  1 10:00:00 web1 backup: disk full");
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Error), "disk full")
        );
        let r = p("2026-12-01T10:00:00.123456+01:00 web1 systemd[1]: error: unit failed");
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Error), "unit failed")
        );
        assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T09:00:00.123456Z");
        // Not syslog, though it has a time, two words and a colon.
        let r = p("2026-12-01T10:00:00Z connection refused: retrying");
        assert_eq!(
            (r.format, r.message.as_str()),
            (Format::Text, "connection refused: retrying")
        );
    }

    #[test]
    fn a_line_inside_a_containers_log() {
        let docker = parse_line(
            r#"{"log":"{\"level\":\"error\",\"msg\":\"db timeout\"}\n","stream":"stderr","time":"2026-12-01T10:00:00.5Z"}"#,
        );
        let cri =
            parse_line(r#"2026-12-01T10:00:00.5Z stderr F {"level":"error","msg":"db timeout"}"#);
        for r in [docker, cri] {
            assert_eq!(
                (r.level, r.message.as_str()),
                (Some(Level::Error), "db timeout")
            );
            assert_eq!(r.fields["stream"], "stderr");
            assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T10:00:00.5Z");
        }
    }

    #[test]
    fn journald_json() {
        let r = parse_line(
            r#"{"__REALTIME_TIMESTAMP":"1796119200000000","PRIORITY":"3","MESSAGE":"Out of memory","_SYSTEMD_UNIT":"shop.service"}"#,
        );
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Error), "Out of memory")
        );
        assert_eq!(r.ts.unwrap().to_string(), "2026-12-01T10:00:00Z");
    }

    #[test]
    fn colours_and_pythons_format() {
        let r = parse_line("2026-12-01 10:00:00 \x1b[31mERROR\x1b[0m disk full");
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Error), "disk full")
        );
        let r = parse_line("2026-12-01 10:00:00,123 - shop.pay - WARNING - slow bank");
        assert_eq!(
            (r.level, r.message.as_str()),
            (Some(Level::Warn), "slow bank")
        );
        assert_eq!(r.fields["logger"], "shop.pay");
    }

    proptest::proptest! {
        /// Whatever arrives, a line is a record: no panic, and nothing that looks like a time slips.
        #[test]
        fn never_panics(s in "\\PC{0,120}", cut in 0usize..200) {
            let now = "2027-01-02T09:00:00Z".parse().unwrap();
            parse_line_at(&s, now);
            for real in [
                r#"{"time":"2026-12-01T10:00:00Z","level":"error","msg":"é"}"#,
                r#"1.2.3.4 - - [01/Dec/2026:10:00:00 +0000] "GET / HTTP/1.1" 200 5 "-" "é""#,
                "<11>Dec  1 10:00:00 web1 sshd[811]: é",
                "2026/12/01 10:00:00 [error] 812#812: *57 é, client: 1.2.3.4",
            ] {
                let end = (0..=cut.min(real.len())).rev().find(|i| real.is_char_boundary(*i)).unwrap();
                parse_line_at(&format!("{}{s}", &real[..end]), now);
            }
        }
    }
}
