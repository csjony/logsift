# Logsift

**Find the line that matters in gigabytes of logs, and see what is going wrong at a glance.**

Logsift is a fast command-line tool for searching and summarising logs. It reads JSON lines, logfmt and plain-text logs (also mixed in one file, gzipped, or piped in), normalises timestamps and levels, and folds similar messages together so that "payment 1001 failed" and "payment 1002 failed" show up as one pattern with a count.

> Portfolio project by Md. Jamshedul Hoque, built with AI-assisted engineering, written in Rust.

[![CI](https://github.com/csjony/logsift/actions/workflows/ci.yml/badge.svg)](https://github.com/csjony/logsift/actions/workflows/ci.yml)

## Live demo

**[Try Logsift in your browser](https://csjony.github.io/logsift/)**: the same Rust parser, filters and summary, compiled to WebAssembly. It opens with an hour of sample shop logs that hide a payment outage; your own files stay on your machine.

- An **activity chart** of every line over time, with the matching ones stacked by level. Click a bar to zoom the search to that window.
- **Message patterns** with *Only* and *Hide* buttons that turn a pattern into the right regex filter.
- **Field values**: the most common values of each structured field (`service=payments 112`), one click to filter on them; id-like fields are recognised and left out.
- Click a line to see its parsed fields and the raw text. The equivalent CLI command updates as you go.

| The sample hour, with the outage in red | Zoomed to the worst minutes, one line opened |
|---|---|
| [![Overview](https://csjony.github.io/logsift/shots/overview.png)](https://csjony.github.io/logsift/) | [![Incident](https://csjony.github.io/logsift/shots/incident.png)](https://csjony.github.io/logsift/) |

## Examples

```console
$ logsift summary app.jsonl worker.log
lines      11
from       2026-12-01T10:00:00+00:00
to         2026-12-01T10:03:00+00:00
levels     fatal 1, error 3, warn 2, info 5
peak       3 errors in the minute from 2026-12-01T10:01:00+00:00
activity   ▃█▅▂  (one mark = 1 min)
errors      █▂

  count  level  pattern
      1  fatal  lost connection to <ip>
      2  error  payment <n> failed: card declined
      1  error  [worker-<n>] job <n> failed after <n> retries
      ...

  field       top values
  service     api 6, payments 3, worker 2
  route       /api/pay 3, /api/cart 2
```

The summary's `--json` report also has the activity timeline (at most 60 buckets of a round size, from one minute to a day) and every field's most common values. Distinct values are counted up to 500 per field, so memory stays bounded on huge files.

```bash
logsift search --level error --since 2h app.jsonl.gz          # errors in the last two hours
logsift search -e 'card declined' --field route=/api/pay app.jsonl
logsift search --json --level warn worker.log | jq .message   # normalised records
kubectl logs deploy/api | logsift summary --top 5             # stdin works everywhere
logsift fields app.jsonl                                      # which structured keys exist
```

## What it understands

| Input | Detection |
|---|---|
| JSON lines | Keys `time`/`ts`/`timestamp`/`@timestamp` (RFC 3339 or epoch s/ms/ns), `level`/`severity` (names or bunyan/pino numbers), `msg`/`message`. Everything else becomes a field. |
| logfmt | `key=value` and `key="quoted \"value\""` pairs, when they make up most of the line and include a level or message. Prose that happens to contain one `=` stays text. |
| Plain text | A leading timestamp (`2026-12-01 10:00:00,123`, ISO 8601, bracketed) and level word (`ERROR`, `[WARN]`, `CRITICAL:`). |
| Compression | gzip, detected from the file's magic bytes, not its name. |

Message patterns replace UUIDs, timestamps, IP addresses, emails, URLs, hex ids, quoted strings and numbers (with units like `ms`) with placeholders. The summary orders patterns by their worst level first, then by count, so one fatal error is not buried under a flood of info lines.

## Options

| Option | Meaning |
|---|---|
| `-l, --level <LEVEL>` | Minimum level (`trace` … `fatal`); lines without a level are dropped |
| `--since`, `--until` | RFC 3339 time, a date, or relative (`90s`, `15m`, `2h`, `3d`, `1w`) |
| `-e, --match <REGEX>` | Raw line must match (repeat for AND) |
| `-v, --exclude <REGEX>` | Raw line must not match |
| `-f, --field key=value` | Structured field must equal the value |
| `-i, --ignore-case` | For `--match` and `--exclude` |
| `search -c / -n N / --json` | Count only, stop after N matches, normalised JSON output |
| `summary --top N / --json` | Number of patterns, machine-readable report |

Exit codes follow grep: 0 when something matched, 1 when nothing did, 2 on errors. `logsift ... | head` exits cleanly.

## Performance

Measured on a 4-core cloud VM with a 128 MB file of one million JSON lines (release build):

| Command | Time |
|---|---|
| `logsift search -c --level error` | 0.46 s |
| `logsift summary` (parse, fingerprint and group every line) | 1.18 s |

Files are summarised in parallel (one thread per file with rayon) and merged; search streams in order with a buffered writer. `cargo bench` runs Criterion benchmarks for each parser and the summary.

## Install

```bash
cargo install --git https://github.com/csjony/logsift
```

Tagged releases attach prebuilt binaries for Linux, macOS (Apple silicon) and Windows.

## Development

```bash
cargo test            # unit, property (proptest) and CLI tests (assert_cmd)
cargo clippy --all-targets -- -D warnings
cargo bench
```

CI runs formatting, clippy, tests on Linux, macOS and Windows, checks the minimum supported Rust version (1.88) and compiles the benchmarks.

The browser demo lives in [`web/`](web): a small crate that wraps the library with `wasm-bindgen`, plus a static page. The *Demo site* workflow tests it, builds the WebAssembly, takes the screenshots above with Playwright and publishes the page to GitHub Pages.

```bash
cd web && cargo test && cargo build --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir site/pkg target/wasm32-unknown-unknown/release/logsift_web.wasm
python3 -m http.server -d site 8000   # http://localhost:8000
```

## License

MIT
