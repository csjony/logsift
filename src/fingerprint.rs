//! Groups similar messages by replacing the parts that change between
//! occurrences (ids, numbers, addresses) with placeholders.

use std::sync::LazyLock;

use regex::Regex;

use crate::record::{Format, Record};

static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
            "<uuid>",
        ),
        (
            r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2})?",
            "<time>",
        ),
        (r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?\b", "<ip>"),
        (r"\b[\w.+-]+@[\w-]+\.[\w.-]+\b", "<email>"),
        (r"https?://\S+", "<url>"),
        (r"\b0x[0-9a-fA-F]+\b|\b[0-9a-fA-F]{12,}\b", "<hex>"),
        (r#""[^"]*""#, "\"<str>\""),
        (r"\b\d+(?:\.\d+)?(?:ms|s|m|h|kb|mb|gb|b|%)?\b", "<n>"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).expect("valid regex"), r))
    .collect()
});

pub fn fingerprint(message: &str) -> String {
    let mut out = message.trim().to_string();
    for (re, repl) in RULES.iter() {
        if re.is_match(&out) {
            out = re.replace_all(&out, *repl).into_owned();
        }
    }
    out.chars().take(160).collect()
}

/// The pattern a record is grouped under. A request keeps its status: that /cart answered 502 and
/// not 200 is the point.
pub fn pattern_of(r: &Record) -> String {
    if r.format == Format::Access
        && let Some((request, status)) = r.message.rsplit_once(' ')
    {
        return format!("{} {status}", fingerprint(request));
    }
    fingerprint(&r.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_line;
    use proptest::prelude::*;

    #[test]
    fn same_shape_same_fingerprint() {
        let a = fingerprint("user 42 login failed from 10.0.0.7 after 350ms");
        let b = fingerprint("user 9001 login failed from 192.168.1.20 after 12ms");
        assert_eq!(a, b);
        assert_eq!(a, "user <n> login failed from <ip> after <n>");
    }

    #[test]
    fn ids_and_quoted_values() {
        assert_eq!(
            fingerprint(r#"order 3f2b1c4e-8a7d-4e21-9c55-1b2a3c4d5e6f rejected: "card declined""#),
            r#"order <uuid> rejected: "<str>""#
        );
    }

    #[test]
    fn a_request_keeps_its_status() {
        let line = r#"10.0.0.7 - - [01/Dec/2026:10:00:00 +0000] "GET /orders/812?page=2 HTTP/1.1" 502 157 "-" "curl/8""#;
        assert_eq!(pattern_of(&parse_line(line)), "GET /orders/<n> 502");
    }

    proptest! {
        #[test]
        fn fingerprint_is_idempotent(s in "\\PC{0,80}") {
            let once = fingerprint(&s);
            prop_assert_eq!(fingerprint(&once), once);
        }
    }
}
