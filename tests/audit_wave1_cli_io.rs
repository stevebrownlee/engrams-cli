use assert_cmd::Command;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::{json, Value};
use std::path::Path;
use std::str::FromStr;
use tempfile::TempDir;

fn engrams(db_path: &Path) -> Command {
    let mut cmd = Command::cargo_bin("engrams").unwrap();
    cmd.arg("--db").arg(db_path);
    cmd.env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

#[test]
fn test_error_json_escaping_special_chars() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("e.db");

    engrams(&db).arg("init").assert().success();

    let tricky = "bad\\slash\nnewline\rcarriage\ttab\"quote\x07bell";
    let out = engrams(&db)
        .args(["usage", "--since", tricky])
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert!(out.stdout.is_empty());

    let err_json: Value = serde_json::from_slice(&out.stderr)
        .expect("stderr error output must always be valid JSON even with control/escape chars");
    let msg = err_json["error"]
        .as_str()
        .expect("stderr JSON must carry string 'error' field");
    assert!(
        msg.contains(tricky),
        "error string should round-trip special characters intact, got: {msg:?}"
    );
}

#[test]
fn test_usage_since_2w_returns_recent_records() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("e.db");

    engrams(&db)
        .args([
            "decision",
            "log",
            "--summary",
            "Wave 1A telemetry decision",
            "--rationale",
            "Ensure usage --since 2w queries past 14 days",
            "--tags",
            "telemetry,cli",
        ])
        .assert()
        .success();

    // Seed an older row (30 days ago) directly in SQLite to verify the window excludes it.
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let stale_ts = (Utc::now() - Duration::days(30)).to_rfc3339_opts(SecondsFormat::Secs, true);
        conn.execute(
            "INSERT INTO usage_log (timestamp, command, arg, hits, miss, session) \
             VALUES (?1, 'query', 'ancient_query', 0, 1, NULL)",
            rusqlite::params![stale_ts],
        )
        .unwrap();
    }

    // Trigger live retrieval calls that record into usage_log at Utc::now().
    engrams(&db).args(["query", "telemetry"]).assert().success();
    engrams(&db)
        .args(["query", "nonexistent_vocabulary_token_xyz"])
        .assert()
        .success();

    let before = Utc::now();
    let out = engrams(&db)
        .args(["usage", "--since", "2w"])
        .output()
        .unwrap();
    assert!(out.status.success());

    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let total_calls = report["total_calls"].as_i64().unwrap();
    assert_eq!(
        total_calls, 2,
        "expected 2 recent calls within 2w (excluding 30d-old row), got: {report}"
    );
    assert_eq!(report["commands"]["query"]["calls"], 2);
    assert_eq!(report["commands"]["query"]["zero_hit"], 1);

    let since_str = report["since"].as_str().unwrap();
    let since_dt = DateTime::<Utc>::from_str(since_str).unwrap();
    assert!(
        since_dt < before,
        "--since 2w timestamp ({since_str}) must be in the past (< {before})"
    );

    let misses_out = engrams(&db)
        .args(["usage", "--since", "2w", "--misses"])
        .output()
        .unwrap();
    assert!(misses_out.status.success());
    let misses_json: Value = serde_json::from_slice(&misses_out.stdout).unwrap();
    let misses = misses_json["misses"].as_array().unwrap();
    assert_eq!(misses.len(), 1);
    assert_eq!(misses[0]["query"], "nonexistent_vocabulary_token_xyz");
}

fn legacy_compact_render(val: &Value, indent: usize) -> Vec<u8> {
    const COMPACT_LINE_MAX: usize = 500;
    let mut out = Vec::new();
    fn go(out: &mut Vec<u8>, val: &Value, indent: usize) {
        let single = serde_json::to_string(val).unwrap_or_default();
        if indent + single.len() <= COMPACT_LINE_MAX {
            out.extend_from_slice(single.as_bytes());
            return;
        }
        match val {
            Value::Array(arr) if !arr.is_empty() => {
                out.extend_from_slice(b"[\n");
                let child_indent = indent + 1;
                for (i, item) in arr.iter().enumerate() {
                    out.resize(out.len() + child_indent, b' ');
                    go(out, item, child_indent);
                    if i + 1 < arr.len() {
                        out.extend_from_slice(b",\n");
                    } else {
                        out.extend_from_slice(b"\n");
                    }
                }
                out.resize(out.len() + indent, b' ');
                out.extend_from_slice(b"]");
            }
            Value::Object(map) if !map.is_empty() => {
                out.extend_from_slice(b"{\n");
                let child_indent = indent + 1;
                let len = map.len();
                for (i, (k, v)) in map.iter().enumerate() {
                    out.resize(out.len() + child_indent, b' ');
                    let k_json = serde_json::to_string(k).unwrap_or_default();
                    out.extend_from_slice(k_json.as_bytes());
                    out.extend_from_slice(b":");
                    go(out, v, child_indent + k_json.len() + 1);
                    if i + 1 < len {
                        out.extend_from_slice(b",\n");
                    } else {
                        out.extend_from_slice(b"\n");
                    }
                }
                out.resize(out.len() + indent, b' ');
                out.extend_from_slice(b"}");
            }
            _ => out.extend_from_slice(single.as_bytes()),
        }
    }
    go(&mut out, val, indent);
    out.push(b'\n');
    out
}

#[test]
fn test_compact_output_byte_for_byte_equivalence_and_line_bounds() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("e.db");

    // Seed decisions with long prose, escapes, control-like sequences, and emojis.
    let long_rationale = format!(
        "Detailed rationale with \"quotes\", \\backslashes\\, newlines\nand emojis 🦀🚀: {}",
        "x".repeat(420)
    );
    for idx in 0..4 {
        engrams(&db)
            .args([
                "decision",
                "log",
                "--summary",
                &format!("Compact decision #{idx} {}", "s".repeat(60)),
                "--rationale",
                &long_rationale,
                "--tags",
                "compact,perf",
                "--force",
            ])
            .assert()
            .success();
    }

    // Store nested JSON via `custom set --json` so `custom get` (single-item get, no prose clamp)
    // exercises `write_line_safe_json` on nested arrays, objects, empty containers, and boundaries.
    let payload = json!({
        "empty_arr": [],
        "empty_obj": {},
        "boundary_items": [
            {"a": "v".repeat(220), "b": "w".repeat(220)},
            {"nested": [{"k1": "m".repeat(180)}, {"k2": "n".repeat(180)}, {"k3": "p".repeat(180)}]},
            {"esc\"key\\name": "value with \"quotes\" and 🦀"}
        ]
    });
    engrams(&db)
        .args([
            "custom",
            "set",
            "--category",
            "bench",
            "--key",
            "nested",
            "--value",
            &payload.to_string(),
            "--json",
        ])
        .assert()
        .success();

    let custom_compact = engrams(&db)
        .args([
            "--compact",
            "custom",
            "get",
            "--category",
            "bench",
            "--key",
            "nested",
        ])
        .output()
        .unwrap();
    assert!(custom_compact.status.success());
    let parsed_custom: Value = serde_json::from_slice(&custom_compact.stdout).unwrap();
    let expected_bytes = legacy_compact_render(&parsed_custom, 0);
    assert_eq!(
        custom_compact.stdout, expected_bytes,
        "--compact custom get must be byte-for-byte identical to reference renderer"
    );

    // Verify `--compact prime` and `--compact decision list` keep all lines <= 500 bytes
    // and match the reference compact renderer on their clamped/null-stripped Value.
    for args in [
        &["--compact", "prime"][..],
        &["--compact", "decision", "list"][..],
    ] {
        let out = engrams(&db).args(args).output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout.clone()).unwrap();
        assert!(text.ends_with('\n'));
        let val: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out.stdout, legacy_compact_render(&val, 0));
        for line in text.lines() {
            assert!(
                line.len() <= 500,
                "line for {args:?} exceeded 500 bytes ({}): {line}",
                line.len()
            );
        }
    }
}

#[test]
fn test_machine_hooks_skip_update_checker_and_pr_validation_shape() {
    let temp = TempDir::new().unwrap();
    let ws = temp.path();
    let db_dir = ws.join("engrams");
    std::fs::create_dir_all(&db_dir).unwrap();
    let db = db_dir.join("context.db");

    engrams(&db).arg("init").assert().success();

    // Seed a fresh release_cache.json advertising a newer version so no network call is needed,
    // while any command that instantiates UpdateChecker prints an update notice to stderr.
    let cache_path = db_dir.join("release_cache.json");
    let fresh_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    std::fs::write(
        &cache_path,
        serde_json::to_string(&json!({
            "last_check_timestamp": fresh_ts,
            "latest_version": "99.99.99"
        }))
        .unwrap(),
    )
    .unwrap();

    let run_with_checker_enabled = |args: &[&str]| {
        let mut cmd = Command::cargo_bin("engrams").unwrap();
        cmd.arg("--db")
            .arg(&db)
            .arg("--workspace")
            .arg(ws)
            .env_remove("ENGRAMS_NO_UPDATE_CHECK")
            .env_remove("NO_UPDATE_CHECK")
            .env_remove("CI")
            .args(args)
            .output()
            .unwrap()
    };

    // Control: regular user command reads cache and prints update notification.
    let list_out = run_with_checker_enabled(&["decision", "list"]);
    assert!(list_out.status.success());
    let list_stderr = String::from_utf8_lossy(&list_out.stderr);
    assert!(
        list_stderr.contains("99.99.99"),
        "expected decision list to emit update notification from fresh cache, got: {list_stderr:?}"
    );

    // Machine hooks (`advise` and `check`) must skip UpdateChecker completely.
    let sample_file = ws.join("sample.rs");
    std::fs::write(&sample_file, "fn ok() {}\n").unwrap();

    let advise_out = run_with_checker_enabled(&["advise", sample_file.to_str().unwrap()]);
    assert!(advise_out.status.success());
    assert!(
        advise_out.stderr.is_empty(),
        "advise must skip UpdateChecker, got stderr: {:?}",
        String::from_utf8_lossy(&advise_out.stderr)
    );

    let check_out = run_with_checker_enabled(&["check", "--paths", sample_file.to_str().unwrap()]);
    assert!(check_out.status.success());
    assert!(
        check_out.stderr.is_empty(),
        "check must skip UpdateChecker, got stderr: {:?}",
        String::from_utf8_lossy(&check_out.stderr)
    );

    // Verify PrValidation #[derive(Serialize)] preserves exact JSON field shape on session close.
    let close_out = engrams(&db)
        .args([
            "session",
            "close",
            "--reads-skipped",
            "2",
            "--reads-required",
            "1",
            "--pr",
            "https://github.com/example/repo/pull/99",
        ])
        .output()
        .unwrap();
    assert!(close_out.status.success());
    let close_json: Value = serde_json::from_slice(&close_out.stdout).unwrap();
    assert_eq!(close_json["closed"], false);
    assert_eq!(
        close_json["pr_validation"],
        json!({
            "gate_ok": false,
            "linked_decision": false,
            "anchored_code_files": []
        })
    );
}
