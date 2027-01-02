use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;
use std::time::Duration;

use assert_cmd::Command;
use predicates::prelude::*;

fn logsift() -> Command {
    Command::cargo_bin("logsift").unwrap()
}

const APP: &str = "tests/data/app.jsonl";
const WORKER: &str = "tests/data/worker.log";

#[test]
fn search_by_level_across_formats() {
    logsift()
        .args([
            "search", "--level", "error", "--color", "never", APP, WORKER,
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("tests/data/app.jsonl:4:"))
        .stdout(predicate::str::contains("lost connection"))
        .stdout(predicate::str::contains("tests/data/worker.log:3:"))
        .stdout(predicate::str::contains("slow query").not());
}

#[test]
fn search_count_with_field_and_regex() {
    logsift()
        .args([
            "search",
            "-c",
            "--field",
            "route=/api/pay",
            "-e",
            "card declined",
            APP,
        ])
        .assert()
        .success()
        .stdout("2\n");
}

#[test]
fn search_time_window_and_exclude() {
    logsift()
        .args([
            "search",
            "-c",
            "--since",
            "2026-12-01T10:01:00Z",
            "--until",
            "2026-12-01T10:03:00Z",
            "-v",
            "healthz",
            APP,
        ])
        .assert()
        .success()
        .stdout("2\n");
}

#[test]
fn no_match_exits_1_like_grep() {
    logsift()
        .args(["search", "-e", "nothing-like-this", APP])
        .assert()
        .code(1)
        .stdout("");
}

#[test]
fn bad_regex_exits_2_with_message() {
    logsift()
        .args(["search", "-e", "(", APP])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("invalid regex"));
}

#[test]
fn json_output_is_normalised() {
    let out = logsift()
        .args([
            "search", "--json", "--limit", "1", "--level", "warn", WORKER,
        ])
        .output()
        .unwrap();
    let line: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(line["level"], "warn");
    assert_eq!(line["format"], "text");
    assert_eq!(line["message"], "[worker-1] retry 1 for job 17");
}

#[test]
fn reads_stdin_and_gzip() {
    logsift()
        .args(["search", "-c", "--level", "warn"])
        .write_stdin(std::fs::read_to_string(APP).unwrap())
        .assert()
        .success()
        .stdout("4\n");

    let dir = tempfile::tempdir().unwrap();
    let gz = dir.path().join("app.jsonl.gz");
    let mut enc = flate2::write::GzEncoder::new(
        std::fs::File::create(&gz).unwrap(),
        flate2::Compression::default(),
    );
    enc.write_all(&std::fs::read(APP).unwrap()).unwrap();
    enc.finish().unwrap();
    logsift()
        .args(["search", "-c", gz.to_str().unwrap()])
        .assert()
        .success()
        .stdout("7\n");
}

#[test]
fn summary_groups_patterns_and_finds_peak() {
    let out = logsift()
        .args(["summary", "--json", APP, WORKER])
        .output()
        .unwrap();
    assert!(out.status.success());
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["total"], 11);
    assert_eq!(r["by_level"]["error"], 3);
    assert_eq!(r["top"][0]["level"], "fatal");
    assert_eq!(r["top"][1]["pattern"], "payment <n> failed: card declined");
    assert_eq!(r["top"][1]["count"], 2);
    assert_eq!(r["error_rate_peak"]["errors"], 3);
}

#[test]
fn summary_text_output() {
    logsift()
        .args(["summary", "--top", "3", APP])
        .assert()
        .success()
        .stdout(predicate::str::contains("lines      7"))
        .stdout(predicate::str::contains(
            "levels     fatal 1, error 2, warn 1, info 3",
        ));
}

#[test]
fn fields_lists_structured_keys() {
    logsift()
        .args(["fields", APP, WORKER])
        .assert()
        .success()
        .stdout(predicate::str::contains("6  route"));
}

#[test]
fn missing_file_is_an_error() {
    logsift()
        .args(["search", "no/such.log"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot open"));
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

#[test]
fn one_missing_file_does_not_cost_the_others() {
    for args in [
        ["search", "-c", "no-such.log", APP],
        ["summary", "--json", "no-such.log", APP],
        ["fields", "--ignore-case", "no-such.log", APP],
    ] {
        let out = logsift().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!out.stdout.is_empty(), "{args:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("cannot open no-such.log"), "{err}");
    }
}

#[test]
fn a_gzip_file_cut_short_gives_what_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let cut = dir.path().join("rotating.gz");
    let lines: String = (0..20_000)
        .map(|i| {
            format!(
                "2026-12-01 10:00:00 ERROR job {} failed\n",
                i * 7919 % 10_007
            )
        })
        .collect();
    let whole = gzip(lines.as_bytes());
    std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
    let out = logsift()
        .args(["summary", "--json", cut.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("stopped reading"));
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!((5_000..15_000).contains(&r["total"].as_u64().unwrap()));
}

#[test]
fn gzip_through_a_pipe() {
    logsift()
        .args(["search", "-c"])
        .write_stdin(gzip(&std::fs::read(APP).unwrap()))
        .assert()
        .success()
        .stdout("7\n");
}

/// What `tail -F app.log | logsift search --level error` needs: the match shows while the pipe
/// is still open.
#[test]
fn a_match_shows_while_the_log_is_still_being_written() {
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin!("logsift"))
        .args(["search", "--level", "error"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let (send, arrived) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut first = String::new();
        stdout.read_line(&mut first).unwrap();
        send.send(first).unwrap();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        rest
    });
    writeln!(stdin, "INFO fine\nERROR disk full").unwrap();
    let first = arrived
        .recv_timeout(Duration::from_secs(20))
        .expect("the match is printed before the input ends");
    assert_eq!(first, "ERROR disk full\n");
    writeln!(stdin, "ERROR still full").unwrap();
    drop(stdin);
    assert_eq!(reader.join().unwrap(), "ERROR still full\n");
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_pattern_from_the_summary_finds_its_lines() {
    let p = "payment <n> failed: card declined";
    logsift()
        .args(["search", "-c", "--pattern", p, APP])
        .assert()
        .success()
        .stdout("2\n");
    logsift()
        .args(["search", "-c", "--not-pattern", p, APP])
        .assert()
        .success()
        .stdout("5\n");
}

#[test]
fn web_server_and_system_logs() {
    logsift()
        .args([
            "search",
            "--level",
            "error",
            "--json",
            "tests/data/access.log",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            r#""message":"POST /checkout 502""#,
        ));
    logsift()
        .args(["summary", "tests/data/access.log", "tests/data/syslog"])
        .assert()
        .success()
        .stdout(predicate::str::contains("GET /cart/<n> 200"))
        .stdout(predicate::str::contains(
            "Failed password for root from <ip> port <n> ssh2",
        ))
        .stdout(predicate::str::contains("app         sshd 3, kernel 1"));
}

#[test]
fn limits_and_times_at_the_edge() {
    logsift()
        .args(["search", "-n", "0", APP])
        .assert()
        .code(1)
        .stdout("");
    logsift()
        .args(["search", "--since", "99999999999999w", APP])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("too long ago"));
}
