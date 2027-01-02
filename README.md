<div align="center">

# Logsift

**Fast log search and summaries on the command line, in Rust: JSON, logfmt, nginx, syslog, containers and plain text, grouped into patterns. The same code runs in your browser.**

<p><a href="https://csjony.github.io/logsift/"><img alt="Try Logsift" src="https://img.shields.io/badge/Try%20Logsift-in%20your%20browser-1e293b?style=for-the-badge"></a></p>

<p><a href="https://github.com/csjony/logsift/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/csjony/logsift/actions/workflows/ci.yml/badge.svg"></a>
<a href="https://github.com/csjony/logsift/actions/workflows/pages.yml"><img alt="Demo site build" src="https://github.com/csjony/logsift/actions/workflows/pages.yml/badge.svg"></a><br>
<img alt="Rust" src="https://img.shields.io/badge/Rust-000000?style=flat-square&logo=rust&logoColor=white">
<img alt="WebAssembly" src="https://img.shields.io/badge/WebAssembly-654FF0?style=flat-square&logo=webassembly&logoColor=white">
<img alt="clap" src="https://img.shields.io/badge/clap-555555?style=flat-square">
<img alt="license MIT" src="https://img.shields.io/badge/license%20MIT-64748b?style=flat-square"></p>

</div>

> Portfolio project, built with AI-assisted engineering.

![Logsift walkthrough: an hour of logs, the minute the errors peak, and the payments service behind them](docs/walkthrough.gif)

The demo is the same Rust parser, filters and summary compiled to WebAssembly, opening with an hour of sample shop logs, or an hour on a web server where ssh passwords are being guessed and the kernel kills the app.

## For reviewers

**What it shows, in 30 seconds**

- Idiomatic Rust: a small library with a thin CLI on top, streaming input so big files don't load into memory.
- Nine kinds of line read into one record type, told apart line by line, so a server's nginx, ssh and application logs can be searched and summarised together.
- Care with what logs really are: a follow-mode pipe shows matches at once, memory stays bounded whatever arrives, a missing or cut-off file doesn't cost the answer from the others, and escape codes in a log can't drive your terminal.
- Grouping similar messages by fingerprinting what changes between them (ids, numbers, addresses).
- Unit, property and CLI tests, a dependency audit that also refuses unmaintained crates, and a WebAssembly build of the same library.

**Code worth reading**

| File | Why |
| --- | --- |
| [`src/parse.rs`](src/parse.rs) | One line of any kind to a record |
| [`src/fingerprint.rs`](src/fingerprint.rs) | Grouping similar messages into patterns |
| [`src/summary.rs`](src/summary.rs) | The summary: counts, levels, top patterns, and what it lets go of to stay small |
| [`src/input.rs`](src/input.rs) | Reading files, gzip and live pipes line by line |
| [`src/filter.rs`](src/filter.rs) | Filters by level, time and text |
| [`tests/cli.rs`](tests/cli.rs) | End-to-end tests of the command |

## Live demo

**[Try Logsift in your browser](https://csjony.github.io/logsift/)**: the same Rust parser, filters and summary, compiled to WebAssembly. It opens with an hour of sample shop logs that hide a payment outage, and one click goes straight to it. A second sample is a web server's hour: nginx, ssh and the kernel in one file. Your own files stay on your machine.

- An **activity chart** of every line over time, with the matching ones stacked by level. Click a bar to zoom the search to that window.
- **Message patterns** with *Only these* and *Hide* buttons, the same as `--pattern` and `--not-pattern`.
- **Field values**: the most common values of each structured field (`service=payments 112`), one click to filter on them; id-like fields are recognised and left out.
- Click a line to see its parsed fields and the raw text. The equivalent CLI command updates as you go.

| The sample hour, with the outage in red | Zoomed to the worst minutes, errors only |
|---|---|
| [![Overview](https://csjony.github.io/logsift/shots/overview.png)](https://csjony.github.io/logsift/) | [![Incident](https://csjony.github.io/logsift/shots/incident.png)](https://csjony.github.io/logsift/) |

## Examples

```console
$ logsift summary app.jsonl worker.log --top 4
lines      11
from       2026-12-01T10:00:00Z
to         2026-12-01T10:03:00Z
levels     fatal 1, error 3, warn 2, info 5
peak       3 errors in the minute from 2026-12-01T10:01:00Z
activity   █▆▄▃  (one mark = 1 min)
errors      █ ▄

  count  level  pattern
      1  fatal  lost connection to <ip>
      2  error  payment <n> failed: card declined
      1  error  [worker-<n>] job <n> failed after <n> retries
      1  warn   [worker-<n>] retry <n> for job <n>

  field       top values
  route       /api/pay 3, /api/orders 2, /healthz 1
  port        8080 1
  queue       emails 1
```

The summary's `--json` report also has the activity timeline (at most 60 buckets of a round size, from a minute up) and every field's most common values. Memory stays bounded on huge files: up to 500 distinct values per field and 1,000 fields, and when a log has more than 10,000 different messages the mildest and rarest are only counted.

```bash
logsift search --level error --since 2h app.jsonl.gz          # errors in the last two hours
logsift search -e 'card declined' --field route=/api/pay app.jsonl
logsift search --json --level warn worker.log | jq .message   # normalised records
kubectl logs deploy/api | logsift summary --top 5             # stdin works everywhere
tail -F app.log | logsift search --level error                # matches show as they happen
logsift summary /var/log/nginx/*.log* /var/log/auth.log       # different formats, rotated and gzipped files too
logsift search --pattern 'payment <n> failed: card declined' app.jsonl   # a pattern copied from the summary
logsift search --field client=203.0.113.9 access.log          # everything one address asked for
logsift fields app.jsonl                                      # which structured keys exist
```

## What it understands

| Input | Detection |
|---|---|
| JSON lines | Keys `time`/`ts`/`timestamp`/`@timestamp`/`asctime` (RFC 3339, or epoch s/ms/µs/ns), `level`/`severity`/`levelname` (names or bunyan/pino numbers), `msg`/`message`. Everything else becomes a field, and nested objects become dotted ones: `http.response.status`. `journalctl -o json` too. |
| logfmt | `key=value` and `key="quoted \"value\""` pairs, when they make up most of the line and include a level or message. Prose that happens to contain one `=` stays text. |
| nginx and Apache access logs | The combined and common formats: client, method, path, query, status, bytes, referrer and agent as fields. 5xx counts as an error, 4xx as a warning, and patterns keep the status: `GET /cart/<n> 502`. |
| nginx error log | Level, message, and client, request, upstream and host as fields. |
| syslog | `Dec  1 10:00:00 web1 sshd[811]: ...` and the newer ISO 8601 form, with host, app and pid. The classic form has no year, so it gets the latest one that isn't in the future. A level only when the line has one. |
| Containers | Docker's json-file and Kubernetes' `/var/log/containers`: the program's own line is read, whatever its format. |
| Plain text | A leading timestamp (`2026-12-01 10:00:00,123`, ISO 8601, bracketed) and level word (`ERROR`, `[warn]`, `CRITICAL:`), Python's `time - name - LEVEL - message`, and colour codes around any of it. |
| Compression | gzip, told by its first two bytes, in files and through a pipe. |

Times without a zone are taken as UTC. A stack trace's lines have no level of their own, so `--level error` shows the error and not the trace under it.

Message patterns replace UUIDs, timestamps, IP addresses, emails, URLs, hex ids, quoted strings and numbers (with units like `ms`) with placeholders. The summary orders patterns by level, worst first, then by count, so one fatal error is not buried under a flood of info lines.

## Options

| Option | Meaning |
|---|---|
| `-l, --level <LEVEL>` | Minimum level (`trace` … `fatal`); lines without a level are dropped |
| `--since`, `--until` | RFC 3339 time, a date, a time of day (`14:15` UTC, the last time it was) or relative (`90s`, `15m`, `2h`, `3d`, `1w`) |
| `-e, --match <REGEX>` | Raw line must match (repeat for AND) |
| `-v, --exclude <REGEX>` | Raw line must not match |
| `-p, --pattern`, `--not-pattern` | A message pattern as the summary prints it |
| `-f, --field key=value` | Structured field must equal the value |
| `-i, --ignore-case` | For `--match` and `--exclude` |
| `search -c / -n N / --json` | Count only, stop after N matches, normalised JSON output |
| `summary --top N / --json` | Number of patterns, machine-readable report |

Exit codes follow grep: 0 when something matched, 1 when nothing did, 2 on errors, also when only one of several files couldn't be read. `logsift ... | head` exits cleanly.

## Performance

Measured on a 4-core cloud VM with a 130 MB file of one million JSON lines (release build, one file so one core):

| Command | Time |
|---|---|
| `logsift search -c --level error` | 0.8 s |
| `logsift summary` (parse, fingerprint and group every line) | 1.6 s |

Files are summarised in parallel (one thread per file with rayon) and merged; search streams in order with a buffered writer. `cargo bench` runs Criterion benchmarks for each parser and the summary.

## Install

```bash
cargo install --git https://github.com/csjony/logsift
```

Pushing a version tag builds binaries for Linux, macOS (Apple silicon) and Windows; none has been tagged yet.

## Development

```bash
cargo test            # unit, property (proptest) and CLI tests (assert_cmd)
cargo clippy --all-targets -- -D warnings
cargo bench
```

CI runs formatting, clippy, tests on Linux, macOS and Windows, checks the minimum supported Rust version (1.88), audits the dependencies and compiles the benchmarks.

The browser demo lives in [`web/`](web): a small crate that wraps the library with `wasm-bindgen`, plus a static page. The *Demo site* workflow tests it, builds the WebAssembly, takes the screenshots above with Playwright and publishes the page to GitHub Pages.

```bash
cd web && cargo test && cargo build --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir site/pkg target/wasm32-unknown-unknown/release/logsift_web.wasm
python3 -m http.server -d site 8000   # http://localhost:8000
```

## License

MIT
