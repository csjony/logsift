use std::io::Write;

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
