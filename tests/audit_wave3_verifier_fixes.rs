use assert_cmd::Command;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use tempfile::TempDir;

fn engrams_ws(ws_root: &Path, db_path: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engrams"));
    cmd.arg("--workspace").arg(ws_root).arg("--db").arg(db_path);
    cmd.env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

fn run_json(cmd: &mut Command) -> Value {
    let assert = cmd.assert().success();
    serde_json::from_slice(&assert.get_output().stdout).expect("valid JSON stdout")
}

fn workspace() -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("engrams").join("context.db");
    (temp, db)
}

fn git_run(repo: &Path, args: &[&str]) {
    let out = StdCommand::new("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Wave3 Test")
        .env("GIT_AUTHOR_EMAIL", "wave3@example.com")
        .env("GIT_COMMITTER_NAME", "Wave3 Test")
        .env("GIT_COMMITTER_EMAIL", "wave3@example.com")
        .output()
        .expect("git command should execute");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn migrate_pre_v17_db_and_post_migrate_validation_succeed_without_stale_version_cache() {
    let (ws, db) = workspace();
    let root = ws.path();

    // Initialize latest DB, then rewind on-disk schema & user_version to v16.
    run_json(engrams_ws(root, &db).arg("init"));
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "DROP TABLE schema_prompt_notices;
             ALTER TABLE schema_proposals DROP COLUMN lens;
             ALTER TABLE schema_candidates ADD COLUMN notified_at TEXT;
             PRAGMA user_version = 16;",
        )
        .unwrap();
    }

    // Regular commands must reject the v16 DB before migration.
    let pre = engrams_ws(root, &db).arg("prime").output().unwrap();
    assert!(!pre.status.success());
    let pre_err: Value = serde_json::from_slice(&pre.stderr).unwrap();
    assert!(
        pre_err["error"].as_str().unwrap().contains("version 16"),
        "expected out-of-date error, got: {pre_err}"
    );

    // `migrate` opens with `is_migrate_or_init=true`, runs `run_migrations`, and calls
    // `validate_version(conn, false)` on the same connection in the same process.
    let migrated = run_json(engrams_ws(root, &db).arg("migrate"));
    assert_eq!(migrated["status"], "success");
    assert_eq!(migrated["version"], 17);

    // Subsequent commands validate cleanly against v17.
    let post = run_json(engrams_ws(root, &db).arg("prime"));
    assert!(post.is_object());
}

#[test]
fn prime_invalidates_cached_graph_summary_on_unlinked_row_deletion_and_hits_cache_after_rebuild() {
    let (ws, db) = workspace();
    let root = ws.path();
    git_run(root, &["init"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn core() {}\n").unwrap();
    git_run(root, &["add", "src/lib.rs"]);
    git_run(root, &["commit", "-m", "initial"]);

    let d1 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Linked primary architecture choice",
        "--rationale",
        "Has both a manual link, an anchor, and a PR link",
        "--anchor",
        "src/lib.rs",
        "--pr",
        "https://github.com/example/repo/pull/42",
    ]))["id"]
        .as_i64()
        .unwrap();

    let d2 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Linked secondary storage choice",
        "--rationale",
        "Connected to d1 so link_count > 0",
        "--force",
    ]))["id"]
        .as_i64()
        .unwrap();

    run_json(engrams_ws(root, &db).args([
        "link",
        "add",
        "--source-type",
        "decision",
        "--source-id",
        &d1.to_string(),
        "--target-type",
        "decision",
        "--target-id",
        &d2.to_string(),
        "--rel",
        "relates_to",
    ]));

    // Unlinked custom_data and unlinked decision to test deletion invalidation while link_count > 0.
    run_json(engrams_ws(root, &db).args([
        "custom",
        "set",
        "--category",
        "scratch",
        "--key",
        "ephemeral",
        "--value",
        "\"to-be-deleted\"",
    ]));
    let d3 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Unlinked standalone third decision",
        "--rationale",
        "Will be deleted without touching context_links",
        "--force",
    ]))["id"]
        .as_i64()
        .unwrap();

    run_json(engrams_ws(root, &db).args(["graph", "rebuild"]));

    // Verify `last_rebuild_at >= MAX(code_nodes.last_seen)` and stamp a sentinel density
    // into `summary_json` (keeping `nodes` and `edges` intact) to prove cache HIT first.
    let expected_initial_nodes: i64;
    {
        let conn = Connection::open(&db).unwrap();
        let (rebuilt_at, max_code_seen, raw_summary): (String, Option<String>, String) = conn
            .query_row(
                "SELECT last_rebuild_at, (SELECT MAX(last_seen) FROM code_nodes), summary_json \
                 FROM graph_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        if let Some(code_seen) = max_code_seen {
            assert!(
                rebuilt_at >= code_seen,
                "last_rebuild_at ({rebuilt_at}) must not precede code_nodes.last_seen ({code_seen})"
            );
        }
        let mut summary: Value = serde_json::from_str(&raw_summary).unwrap();
        expected_initial_nodes = summary["nodes"].as_i64().unwrap();
        summary["density"] = json!(0.987654);
        conn.execute(
            "UPDATE graph_meta SET summary_json = ?1 WHERE id = 1",
            [summary.to_string()],
        )
        .unwrap();
    }

    // 1. Cache HIT when no rows were added/deleted (even with non-base `pr` link endpoint!).
    let prime_cached = run_json(engrams_ws(root, &db).arg("prime"));
    assert_eq!(prime_cached["graph"]["nodes"], expected_initial_nodes);
    assert_eq!(prime_cached["graph"]["density"], 0.987654);

    // 2. Delete unlinked `custom_data`: `link_count` (> 0) and `MAX(ts)` do NOT increase,
    //    yet `expected_nodes` drops by 1 -> `prime` MUST invalidate the cache immediately!
    run_json(engrams_ws(root, &db).args([
        "custom",
        "delete",
        "--category",
        "scratch",
        "--key",
        "ephemeral",
    ]));
    let prime_after_custom_del = run_json(engrams_ws(root, &db).arg("prime"));
    assert_eq!(
        prime_after_custom_del["graph"]["nodes"],
        expected_initial_nodes - 1
    );
    assert_ne!(prime_after_custom_del["graph"]["density"], 0.987654);

    // 3. Rebuild again, then delete unlinked `decision` d3 -> `prime` invalidates again!
    run_json(engrams_ws(root, &db).args(["graph", "rebuild"]));
    run_json(engrams_ws(root, &db).args(["decision", "delete", &d3.to_string()]));
    let prime_after_dec_del = run_json(engrams_ws(root, &db).arg("prime"));
    assert_eq!(
        prime_after_dec_del["graph"]["nodes"],
        expected_initial_nodes - 2
    );
}

#[test]
fn check_reports_both_single_line_and_multiline_regex_hits_in_same_file() {
    let (ws, db) = workspace();
    let root = ws.path();
    fs::create_dir_all(root.join("src")).unwrap();
    // Line 2 is a single-line match; lines 6-7 form a multiline match of the exact same regex.
    fs::write(
        root.join("src/mixed.rs"),
        "pub fn demo() {\n    bad_call(1);\n    let ok = 2;\n    let _ = ok;\n    bad_call(\n        2\n    );\n}\n",
    )
    .unwrap();

    run_json(engrams_ws(root, &db).args([
        "pattern",
        "log",
        "--name",
        "No bad_call invocations",
        "--description",
        "Catch both single-line and multiline bad_call",
        "--check-kind",
        "regex",
        "--check",
        r"bad_call\(\s*\d+\s*\)",
        "--severity",
        "error",
        "--anchor",
        "src",
    ]));

    let out = engrams_ws(root, &db)
        .args(["check", "--paths", "src/mixed.rs"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "violations must exit 1: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let lines: Vec<i64> = report["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            assert_eq!(v["file"], "src/mixed.rs");
            v["line"].as_i64().unwrap()
        })
        .collect();
    assert_eq!(lines, vec![2, 5]);
}

#[cfg(unix)]
#[test]
fn check_ast_batch_attributes_symlinked_paths_to_nested_mod_rs_not_root_mod_rs() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let real_ws = tmp.path().join("real_ws");
    fs::create_dir_all(real_ws.join("src/ops")).unwrap();
    fs::write(real_ws.join("mod.rs"), "pub fn clean_root() {}\n").unwrap();
    fs::write(
        real_ws.join("src/ops/mod.rs"),
        "// line 1\n// line 2\n// line 3\npub fn target_hit() {}\n",
    )
    .unwrap();

    let link_ws = tmp.path().join("link_ws");
    std::os::unix::fs::symlink(&real_ws, &link_ws).unwrap();
    let db = tmp.path().join("context.db");

    // Mock `sg` binary that canonicalizes input paths (simulating `/var` -> `/private/var`)
    // and emits a stream JSON match ONLY for `src/ops/mod.rs` at 0-based line 3 (1-based line 4).
    let bin_dir = tmp.path().join("mock_bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let sg_script = bin_dir.join("sg");
    let canon_nested = fs::canonicalize(real_ws.join("src/ops/mod.rs")).unwrap();
    let script_body = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"ast-grep 0.30.0\"\n  exit 0\nfi\nprintf '{{\"file\":\"{}\",\"range\":{{\"start\":{{\"line\":3}}}}}}\\n'\n",
        canon_nested.display()
    );
    fs::write(&sg_script, script_body).unwrap();
    let mut perms = fs::metadata(&sg_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&sg_script, perms).unwrap();

    run_json(engrams_ws(&link_ws, &db).args([
        "pattern",
        "log",
        "--name",
        "AST nested mod attribution",
        "--description",
        "Must attribute hit to src/ops/mod.rs rather than root mod.rs",
        "--check-kind",
        "ast",
        "--check",
        "pub fn target_hit() {}",
        "--severity",
        "error",
    ]));

    let orig_path = std::env::var("PATH").unwrap_or_default();
    let out = engrams_ws(&link_ws, &db)
        .env("PATH", format!("{}:{}", bin_dir.display(), orig_path))
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let violations = report["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1, "unexpected violations: {violations:?}");
    assert_eq!(violations[0]["file"], "src/ops/mod.rs");
    assert_eq!(violations[0]["line"], 4);
}

#[test]
fn schema_member_anchors_and_advise_reject_non_canonical_text_ids() {
    let (ws, db) = workspace();
    let root = ws.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/aaa.rs"), "pub fn a() {}\n").unwrap();
    fs::write(root.join("src/zzz.rs"), "pub fn z() {}\n").unwrap();

    let d1 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Decision 1 anchored to src/aaa.rs",
        "--rationale",
        "Verify CAST('1abc' AS INTEGER) does not false-join decision 1",
        "--anchor",
        "src/aaa.rs",
    ]))["id"]
        .as_i64()
        .unwrap();
    assert_eq!(d1, 1);

    let d2 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--force",
        "--summary",
        "Decision 2 anchored to src/zzz.rs",
        "--rationale",
        "Canonical integer member of schema 1",
        "--anchor",
        "src/zzz.rs",
    ]))["id"]
        .as_i64()
        .unwrap();
    assert_eq!(d2, 2);

    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, centroid_json, created_at, updated_at) \
             VALUES ('u-s1', 'strict-cast-schema', 'When editing src, check strict id join', '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        // Corrupted/non-canonical `source_item_id = '1abc'` casts to integer 1 in SQLite
        // unless guarded by `AND l.source_item_id = CAST(a.item_id AS TEXT)`.
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin, weight) \
             VALUES ('decision', '1abc', 'schema', '1', 'member_of', '2026-01-01T00:00:00Z', 'manual', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin, weight) \
             VALUES ('decision', '2', 'schema', '1', 'member_of', '2026-01-01T00:00:00Z', 'manual', 1.0)",
            [],
        )
        .unwrap();
    }

    let brief = run_json(engrams_ws(root, &db).args(["brief", "schema:1"]));
    let anchors = brief["brief"]["anchors"].as_array().unwrap();
    assert_eq!(
        anchors,
        &[serde_json::json!("src/zzz.rs")],
        "non-canonical '1abc' link must not pull decision:1 ('src/aaa.rs') into member_anchors"
    );

    let advise_a = run_json(engrams_ws(root, &db).args(["advise", "src/aaa.rs"]));
    assert!(
        advise_a["schemas"].as_array().unwrap().is_empty(),
        "advising src/aaa.rs must not surface schema:1 via '1abc': {advise_a}"
    );

    let advise_z = run_json(engrams_ws(root, &db).args(["advise", "src/zzz.rs"]));
    let schemas_z = advise_z["schemas"].as_array().unwrap();
    assert_eq!(schemas_z.len(), 1);
    assert_eq!(schemas_z[0]["id"], 1);
    assert_eq!(schemas_z[0]["matched_by"]["value"], "src/zzz.rs");
}
