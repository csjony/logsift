use std::fmt;
use std::str::FromStr;

use serde::Serialize;

/// Log severity, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

impl Level {
    pub const ALL: [Level; 6] = [
        Level::Trace,
        Level::Debug,
        Level::Info,
        Level::Warn,
        Level::Error,
        Level::Fatal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
            Level::Fatal => "fatal",
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Level {
    type Err = String;

    /// Accepts the names used by common loggers, in any case, plus syslog
    /// style numbers (0 emergency .. 7 debug) and bunyan/pino numbers (10..60).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lower = s.trim().to_ascii_lowercase();
        let level = match lower.as_str() {
            "trace" | "trc" | "verbose" | "10" => Level::Trace,
            "debug" | "dbg" | "d" | "7" | "20" => Level::Debug,
            "info" | "inf" | "i" | "information" | "informational" | "notice" | "6" | "5"
            | "30" => Level::Info,
            "warn" | "warning" | "wrn" | "w" | "4" | "40" => Level::Warn,
            "error" | "err" | "e" | "3" | "50" => Level::Error,
            "fatal" | "critical" | "crit" | "panic" | "emerg" | "emergency" | "alert" | "0"
            | "1" | "2" | "60" => Level::Fatal,
            _ => return Err(format!("unknown level {s:?}")),
        };
        Ok(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_aliases_and_numbers() {
        assert_eq!("WARNING".parse::<Level>().unwrap(), Level::Warn);
        assert_eq!("err".parse::<Level>().unwrap(), Level::Error);
        assert_eq!("50".parse::<Level>().unwrap(), Level::Error);
        assert_eq!("crit".parse::<Level>().unwrap(), Level::Fatal);
        assert!("loud".parse::<Level>().is_err());
    }

    #[test]
    fn levels_are_ordered() {
        assert!(Level::Warn > Level::Info && Level::Fatal > Level::Error);
    }
}
