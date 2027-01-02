use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use jiff::Timestamp;
use rayon::prelude::*;
use regex::Regex;

use logsift::filter::Filter;
use logsift::input::{Event, Input, for_each_event, for_each_line, for_terminal, open};
use logsift::level::Level;
use logsift::parse::parse_line_at;
use logsift::summary::Summary;
use logsift::timearg::parse_time_arg;

/// Search and summarise logs: JSON, logfmt, nginx and Apache, syslog, Docker and
/// Kubernetes, or plain text. Gzip and stdin ("-") work too. Formats are detected per line, so mixed files are fine.
#[derive(Parser)]
#[command(name = "logsift", version, about, propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the lines that match the filters.
    Search {
        #[command(flatten)]
        filter: FilterArgs,
        /// Print normalised records as JSON lines instead of the raw lines.
        #[arg(long)]
        json: bool,
        /// Only print how many lines matched.
        #[arg(short = 'c', long)]
        count: bool,
        /// Stop after this many matches.
        #[arg(short = 'n', long)]
        limit: Option<u64>,
        /// Never prefix lines with file name and line number.
        #[arg(long)]
        no_filename: bool,
        #[arg(long, value_enum, default_value_t = Color::Auto)]
        color: Color,
    },
    /// Counts by level, the busiest error minute, and the most common
    /// message patterns (numbers, ids and addresses folded together).
    Summary {
        #[command(flatten)]
        filter: FilterArgs,
        /// How many message patterns to show.
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
    /// List structured field names and how often each appears.
    Fields {
        #[command(flatten)]
        filter: FilterArgs,
    },
}

#[derive(Args)]
struct FilterArgs {
    /// Files to read; "-" or none reads stdin.
    files: Vec<String>,
    /// Minimum level: trace, debug, info, warn, error or fatal.
    #[arg(short, long)]
    level: Option<Level>,
    /// Only lines at or after this time (RFC 3339, a date, 14:15, or 15m / 2h / 3d ago).
    #[arg(long)]
    since: Option<String>,
    /// Only lines before this time.
    #[arg(long)]
    until: Option<String>,
    /// Regex the raw line must match (repeat for AND).
    #[arg(short = 'e', long = "match")]
    include: Vec<String>,
    /// Regex the raw line must not match (repeatable).
    #[arg(short = 'v', long = "exclude")]
    exclude: Vec<String>,
    /// Message pattern to show, as the summary prints it (repeat for any of them).
    #[arg(short, long = "pattern")]
    pattern: Vec<String>,
    /// Message pattern to leave out (repeatable).
    #[arg(long = "not-pattern")]
    not_pattern: Vec<String>,
    /// Structured field that must equal a value, as key=value (repeatable).
    #[arg(short, long = "field")]
    field: Vec<String>,
    /// Case-insensitive --match and --exclude.
    #[arg(short, long)]
    ignore_case: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Color {
    Auto,
    Always,
    Never,
}

impl FilterArgs {
    fn build(&self, now: Timestamp) -> Result<(Filter, Vec<String>)> {
        let regex = |p: &String| {
            let p = if self.ignore_case {
                format!("(?i){p}")
            } else {
                p.clone()
            };
            Regex::new(&p).with_context(|| format!("invalid regex {p:?}"))
        };
        let fields = self
            .field
            .iter()
            .map(|kv| {
                kv.split_once('=')
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .with_context(|| format!("--field {kv:?} must look like key=value"))
            })
            .collect::<Result<_>>()?;
        let time = |s: &Option<String>| {
            s.as_deref()
                .map(|v| parse_time_arg(v, now))
                .transpose()
                .map_err(anyhow::Error::msg)
        };
        let filter = Filter {
            min_level: self.level,
            since: time(&self.since)?,
            until: time(&self.until)?,
            include: self.include.iter().map(regex).collect::<Result<_>>()?,
            exclude: self.exclude.iter().map(regex).collect::<Result<_>>()?,
            fields,
            patterns: self.pattern.clone(),
            not_patterns: self.not_pattern.clone(),
        };
        let files = if self.files.is_empty() {
            vec!["-".to_string()]
        } else {
            self.files.clone()
        };
        Ok((filter, files))
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            // A closed pipe (logsift ... | head) is not an error.
            if e.downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe)
            {
                return ExitCode::SUCCESS;
            }
            eprintln!("logsift: {e:#}");
            ExitCode::from(2)
        }
    }
}

/// Files that couldn't be read, or not to the end. They are reported as they turn up and the rest
/// goes on: one rotated file shouldn't cost the answer from the other forty.
#[derive(Default)]
struct Problems(AtomicBool);

impl Problems {
    fn report(&self, e: &anyhow::Error) {
        self.0.store(true, Ordering::Relaxed);
        eprintln!("logsift: {e:#}");
    }

    fn open(&self, path: &str) -> Option<Input> {
        open(path).inspect_err(|e| self.report(e)).ok()
    }

    fn check(&self, path: &str, read: io::Result<()>) {
        if let Err(e) = read {
            self.report(&anyhow::Error::new(e).context(format!("stopped reading {path}")));
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let now = Timestamp::now();
    let problems = Problems::default();
    let found = match cli.command {
        Command::Search {
            filter,
            json,
            count,
            limit,
            no_filename,
            color,
        } => {
            let (filter, files) = filter.build(now)?;
            let show = Show {
                json,
                count,
                limit: limit.unwrap_or(u64::MAX),
                names: !no_filename && files.len() > 1,
                color,
            };
            search(&filter, &files, &show, now, &problems)?
        }
        Command::Summary { filter, top, json } => {
            let (filter, files) = filter.build(now)?;
            let report = files
                .par_iter()
                .map(|path| {
                    let mut s = Summary::default();
                    if let Some(mut input) = problems.open(path) {
                        let read = for_each_line(&mut input, |_, line| {
                            let r = parse_line_at(line, now);
                            if filter.matches(line, &r) {
                                s.add(&r);
                            }
                            true
                        });
                        problems.check(path, read);
                    }
                    s
                })
                .reduce(Summary::default, Summary::merge)
                .report(top);
            let mut out = io::stdout().lock();
            if json {
                serde_json::to_writer_pretty(&mut out, &report)?;
                writeln!(out)?;
            } else {
                let text = report.render_text();
                let text = if out.is_terminal() {
                    text.lines()
                        .flat_map(|l| [for_terminal(l), "\n".into()])
                        .collect()
                } else {
                    text
                };
                out.write_all(text.as_bytes())?;
            }
            report.total > 0
        }
        Command::Fields { filter } => {
            let (filter, files) = filter.build(now)?;
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for path in &files {
                let Some(mut input) = problems.open(path) else {
                    continue;
                };
                let read = for_each_line(&mut input, |_, line| {
                    let r = parse_line_at(line, now);
                    if filter.matches(line, &r) {
                        for k in r.fields.into_keys() {
                            *counts.entry(k).or_default() += 1;
                        }
                    }
                    true
                });
                problems.check(path, read);
            }
            let mut out = io::stdout().lock();
            let mut sorted: Vec<_> = counts.into_iter().collect();
            sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            for (k, n) in &sorted {
                writeln!(out, "{n:>9}  {k}")?;
            }
            !sorted.is_empty()
        }
    };
    Ok(match (problems.0.into_inner(), found) {
        (true, _) => ExitCode::from(2),
        (_, true) => ExitCode::SUCCESS,
        (_, false) => ExitCode::from(1),
    })
}

/// How `search` prints.
struct Show {
    json: bool,
    count: bool,
    limit: u64,
    names: bool,
    color: Color,
}

/// Returns whether anything matched.
fn search(
    filter: &Filter,
    files: &[String],
    show: &Show,
    now: Timestamp,
    problems: &Problems,
) -> Result<bool> {
    let terminal = io::stdout().is_terminal();
    let colored = match show.color {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => terminal && std::env::var_os("NO_COLOR").is_none(),
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut matched = 0u64;
    for path in files {
        if matched >= show.limit {
            break;
        }
        let Some(mut input) = problems.open(path) else {
            continue;
        };
        let mut written: io::Result<()> = Ok(());
        let read = for_each_event(&mut input, |event| {
            let (line_no, line) = match event {
                Event::Line(n, line) => (n, line),
                // `tail -F app.log | logsift search` shows a match when it happens, not when
                // eight kilobytes of them have collected.
                Event::Idle => {
                    written = out.flush();
                    return written.is_ok();
                }
            };
            let r = parse_line_at(line, now);
            if !filter.matches(line, &r) {
                return true;
            }
            matched += 1;
            if !show.count {
                written = if show.json {
                    serde_json::to_writer(&mut out, &r)
                        .map_err(io::Error::from)
                        .and_then(|_| writeln!(out))
                } else {
                    let prefix = if show.names {
                        format!("{path}:{line_no}:")
                    } else {
                        String::new()
                    };
                    let (start, end) = if colored { paint(r.level) } else { ("", "") };
                    let line = if terminal {
                        for_terminal(line)
                    } else {
                        Cow::Borrowed(line)
                    };
                    writeln!(out, "{prefix}{start}{line}{end}")
                };
            }
            written.is_ok() && matched < show.limit
        });
        written?;
        problems.check(path, read);
    }
    if show.count {
        writeln!(out, "{matched}")?;
    }
    out.flush()?;
    Ok(matched > 0)
}

fn paint(level: Option<Level>) -> (&'static str, &'static str) {
    match level {
        Some(Level::Fatal | Level::Error) => ("\x1b[31m", "\x1b[0m"),
        Some(Level::Warn) => ("\x1b[33m", "\x1b[0m"),
        Some(Level::Debug | Level::Trace) => ("\x1b[2m", "\x1b[0m"),
        _ => ("", ""),
    }
}
