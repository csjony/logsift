use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::{Args, Parser, Subcommand, ValueEnum};
use rayon::prelude::*;
use regex::Regex;

use logsift::filter::Filter;
use logsift::input::{for_each_line, open};
use logsift::level::Level;
use logsift::parse::parse_line;
use logsift::summary::Summary;
use logsift::timearg::parse_time_arg;

/// Search and summarise logs in JSON, logfmt or plain text. Gzip files and
/// stdin ("-") work too. Formats are detected per line, so mixed files are fine.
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
    /// Only lines at or after this time (RFC 3339, a date, or 15m / 2h / 3d ago).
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
    fn build(&self) -> Result<(Filter, Vec<String>)> {
        let now = Utc::now();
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
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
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

/// Returns whether anything matched.
fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Command::Search {
            filter,
            json,
            count,
            limit,
            no_filename,
            color,
        } => {
            let (filter, files) = filter.build()?;
            search(
                &filter,
                &files,
                json,
                count,
                limit,
                !no_filename && files.len() > 1,
                color,
            )
        }
        Command::Summary { filter, top, json } => {
            let (filter, files) = filter.build()?;
            let summaries = files
                .par_iter()
                .map(|path| {
                    let mut s = Summary::default();
                    for_each_line(open(path)?, |_, line| {
                        let r = parse_line(line);
                        if filter.matches(line, &r) {
                            s.add(&r);
                        }
                        true
                    })?;
                    Ok(s)
                })
                .collect::<Result<Vec<_>>>()?;
            let report = summaries
                .into_iter()
                .fold(Summary::default(), Summary::merge)
                .report(top);
            let mut out = io::stdout().lock();
            if json {
                serde_json::to_writer_pretty(&mut out, &report)?;
                writeln!(out)?;
            } else {
                out.write_all(report.render_text().as_bytes())?;
            }
            Ok(report.total > 0)
        }
        Command::Fields { filter } => {
            let (filter, files) = filter.build()?;
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for path in &files {
                for_each_line(open(path)?, |_, line| {
                    let r = parse_line(line);
                    if filter.matches(line, &r) {
                        for k in r.fields.keys() {
                            *counts.entry(k.clone()).or_default() += 1;
                        }
                    }
                    true
                })?;
            }
            let mut out = io::stdout().lock();
            let mut sorted: Vec<_> = counts.into_iter().collect();
            sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            for (k, n) in &sorted {
                writeln!(out, "{n:>9}  {k}")?;
            }
            Ok(!sorted.is_empty())
        }
    }
}

fn search(
    filter: &Filter,
    files: &[String],
    json: bool,
    count_only: bool,
    limit: Option<u64>,
    with_name: bool,
    color: Color,
) -> Result<bool> {
    let colored = match color {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut matched = 0u64;
    let mut write_err: Option<io::Error> = None;
    for path in files {
        for_each_line(open(path)?, |line_no, line| {
            let r = parse_line(line);
            if !filter.matches(line, &r) {
                return true;
            }
            matched += 1;
            if !count_only {
                let res = if json {
                    serde_json::to_writer(&mut out, &r)
                        .map_err(io::Error::other)
                        .and_then(|_| writeln!(out))
                } else {
                    let prefix = if with_name {
                        format!("{path}:{line_no}:")
                    } else {
                        String::new()
                    };
                    let (start, end) = if colored { paint(r.level) } else { ("", "") };
                    writeln!(out, "{prefix}{start}{line}{end}")
                };
                if let Err(e) = res {
                    write_err = Some(e);
                    return false;
                }
            }
            limit.is_none_or(|l| matched < l)
        })?;
        if write_err.is_some() || limit.is_some_and(|l| matched >= l) {
            break;
        }
    }
    if let Some(e) = write_err {
        return Err(e.into());
    }
    if count_only {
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
