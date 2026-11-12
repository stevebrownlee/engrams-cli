use std::path::Path;
use std::process::{Command, Output};

use rusqlite::Connection;
use serde_json::{json, Value};
use tempfile::TempDir;

fn engrams_cmd(db_path: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engrams"));
    cmd.arg("--db").arg(db_path);
    cmd.env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

fn engrams_ws_cmd(ws_root: &Path, db_path: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engrams"));
    cmd.current_dir(ws_root)
        .arg("--workspace")
        .arg(ws_root)
        .arg("--db")
        .arg(db_path)
        .env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

fn run_json(cmd: &mut Command) -> Value {
    let out = cmd.output().expect("spawn engrams");
    assert!(
        out.status.success(),
        "engrams exited {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("valid JSON stdout")
}

fn run_raw(cmd: &mut Command) -> Output {
    cmd.output().expect("spawn engrams")
}

fn git_init(repo: &Path) {
    for args in [
        &["init"][..],
        &["config", "user.name", "Wave1D Test"][..],
        &["config", "user.email", "wave1d@example.com"][..],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .expect("git init/config");
        assert!(out.status.success(), "git {:?} failed", args);
    }
}

fn git_commit_all(repo: &Path, msg: &str) {
    let add = Command::new("git")
        .args(["add", "."])
        .current_dir(repo)
        .output()
        .expect("git add");
    assert!(add.status.success());
    let commit = Command::new("git")
        .args(["commit", "-m", msg])
        .current_dir(repo)
        .output()
        .expect("git commit");
    assert!(commit.status.success());
}

#[test]
fn archived_items_hidden_by_default_and_surfaced_with_include_archived() {
    let ws_tmp = TempDir::new().unwrap();
    let ws = ws_tmp.path();
    let db = ws.join("engrams").join("context.db");

    git_init(ws);
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/lib.rs"), "pub fn v1() {}\n").unwrap();
    git_commit_all(ws, "initial");

    run_json(engrams_ws_cmd(ws, &db).arg("init"));

    let dec_live = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Wave1d live architecture choice",
        "--rationale",
        "Keep live items visible",
        "--tags",
        "wave1d,core",
        "--anchor",
        "src/lib.rs",
        "--pr",
        "https://github.com/example/repo/pull/10",
        "--force",
    ]));
    let dec_live_id = dec_live["id"].as_i64().unwrap();

    let dec_arch = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Wave1d archived legacy choice",
        "--rationale",
        "Soft archived by prune-decay",
        "--tags",
        "wave1d,legacy",
        "--anchor",
        "src/lib.rs",
        "--anchor",
        "src/missing_archived.rs",
        "--force",
    ]));
    let dec_arch_id = dec_arch["id"].as_i64().unwrap();

    let dec_sup = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Wave1d superseded choice",
        "--status",
        "superseded",
        "--tags",
        "wave1d",
        "--force",
    ]));
    let dec_sup_id = dec_sup["id"].as_i64().unwrap();

    let pat_live = run_json(engrams_ws_cmd(ws, &db).args([
        "pattern",
        "log",
        "--name",
        "wave1d-live-pattern",
        "--description",
        "Active pattern",
        "--tags",
        "wave1d,lint",
    ]));
    let pat_live_id = pat_live["id"].as_i64().unwrap();

    let pat_arch = run_json(engrams_ws_cmd(ws, &db).args([
        "pattern",
        "log",
        "--name",
        "wave1d-archived-pattern",
        "--description",
        "Archived pattern",
        "--tags",
        "wave1d,lint",
        "--anchor",
        "src/missing_pattern.rs",
    ]));
    let pat_arch_id = pat_arch["id"].as_i64().unwrap();

    let prog = run_json(engrams_ws_cmd(ws, &db).args([
        "progress",
        "log",
        "--status",
        "Done",
        "--description",
        "Seed progress evidence",
    ]));
    let prog_id = prog["id"].as_i64().unwrap();

    // Advance HEAD on src/lib.rs so anchored active decisions become stale.
    std::fs::write(ws.join("src/lib.rs"), "pub fn v2() {}\n").unwrap();
    git_commit_all(ws, "touch lib");

    // Soft-archive dec_arch and pat_arch; attach derived_from link to pat_arch
    // so an unarchived check would flag it in `unconfirmed_patterns`.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE decisions SET archived = 1 WHERE id = ?1",
            [dec_arch_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE system_patterns SET archived = 1, last_confirmed_at = NULL WHERE id = ?1",
            [pat_arch_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
             VALUES ('system_pattern', ?1, 'progress_entry', ?2, 'derived_from', '2026-01-01T00:00:00Z', 'manual')",
            [pat_arch_id.to_string(), prog_id.to_string()],
        )
        .unwrap();
    }

    // 1. Default `decision list`, `--all`, and `--filter` exclude archived items.
    let list_default = run_json(engrams_ws_cmd(ws, &db).args(["decision", "list"]));
    let ids_default: Vec<i64> = list_default
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_default, vec![dec_live_id]);
    assert_eq!(list_default[0]["anchors"], json!(["src/lib.rs"]));
    assert_eq!(
        list_default[0]["pr_urls"],
        json!(["https://github.com/example/repo/pull/10"])
    );

    let list_all = run_json(engrams_ws_cmd(ws, &db).args(["decision", "list", "--all"]));
    let ids_all: Vec<i64> = list_all
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_all, vec![dec_sup_id, dec_live_id]);

    let list_filtered =
        run_json(engrams_ws_cmd(ws, &db).args(["decision", "list", "--filter", "wave1d"]));
    let ids_filtered: Vec<i64> = list_filtered
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_filtered, vec![dec_live_id]);

    // 2. `--include-archived` surfaces archived items while preserving `status = 'active'` unless `--all`.
    let list_inc =
        run_json(engrams_ws_cmd(ws, &db).args(["decision", "list", "--include-archived"]));
    let ids_inc: Vec<i64> = list_inc
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_inc, vec![dec_arch_id, dec_live_id]);
    assert_eq!(list_inc[0]["archived"], json!(1));

    let list_all_inc =
        run_json(engrams_ws_cmd(ws, &db).args(["decision", "list", "--all", "--include-archived"]));
    let ids_all_inc: Vec<i64> = list_all_inc
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_all_inc, vec![dec_sup_id, dec_arch_id, dec_live_id]);

    let list_filtered_inc = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "list",
        "--filter",
        "wave1d",
        "--include-archived",
    ]));
    let ids_filtered_inc: Vec<i64> = list_filtered_inc
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids_filtered_inc, vec![dec_arch_id, dec_live_id]);

    // 3. `decision search` (full + snippets) excludes archived by default and includes with `--include-archived`.
    let search_default = run_json(engrams_ws_cmd(ws, &db).args(["decision", "search", "Wave1d"]));
    let search_ids: Vec<i64> = search_default
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(search_ids, vec![dec_live_id]);

    let search_snip_default =
        run_json(engrams_ws_cmd(ws, &db).args(["decision", "search", "Wave1d", "--snippets"]));
    assert_eq!(search_snip_default.as_array().unwrap().len(), 1);
    assert_eq!(search_snip_default[0]["id"], json!(dec_live_id));

    let search_inc = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "search",
        "Wave1d",
        "--include-archived",
    ]));
    let mut search_inc_ids: Vec<i64> = search_inc
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    search_inc_ids.sort_unstable();
    assert_eq!(search_inc_ids, vec![dec_live_id, dec_arch_id]);

    let search_snip_inc = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "search",
        "Wave1d",
        "--snippets",
        "--include-archived",
    ]));
    assert_eq!(search_snip_inc.as_array().unwrap().len(), 2);

    // 4. `pattern list` (unfiltered + `--tags`) excludes archived by default and includes with `--include-archived`.
    let pat_default = run_json(engrams_ws_cmd(ws, &db).args(["pattern", "list"]));
    let pat_ids: Vec<i64> = pat_default
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect();
    assert_eq!(pat_ids, vec![pat_live_id]);

    let pat_tagged =
        run_json(engrams_ws_cmd(ws, &db).args(["pattern", "list", "--tags", "wave1d"]));
    assert_eq!(pat_tagged.as_array().unwrap().len(), 1);
    assert_eq!(pat_tagged[0]["id"], json!(pat_live_id));

    let pat_inc = run_json(engrams_ws_cmd(ws, &db).args(["pattern", "list", "--include-archived"]));
    let pat_inc_ids: Vec<i64> = pat_inc
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect();
    assert_eq!(pat_inc_ids, vec![pat_arch_id, pat_live_id]);
    assert_eq!(pat_inc[0]["archived"], json!(1));

    let pat_tagged_inc = run_json(engrams_ws_cmd(ws, &db).args([
        "pattern",
        "list",
        "--tags",
        "wave1d",
        "--include-archived",
    ]));
    assert_eq!(pat_tagged_inc.as_array().unwrap().len(), 2);

    // 5. `doctor` ignores soft-archived decisions/patterns across active checks.
    let doc = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc["missing_anchor_paths"], json!([]));
    assert_eq!(doc["unlinked_decisions"], json!([]));
    assert_eq!(doc["unconfirmed_patterns"], json!([]));
    assert_eq!(doc["archived"], json!({ "decisions": 1, "patterns": 1 }));

    let stale = doc["stale_decisions"].as_array().unwrap();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["id"], json!(dec_live_id));

    let never_read_ids: Vec<(String, i64)> = doc["never_read"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["type"].as_str().unwrap().to_owned(),
                r["id"].as_i64().unwrap(),
            )
        })
        .collect();
    assert!(!never_read_ids.contains(&("decision".to_owned(), dec_arch_id)));
    assert!(!never_read_ids.contains(&("pattern".to_owned(), pat_arch_id)));
}

#[test]
fn doctor_catches_dangling_schema_and_code_links_including_under_fix() {
    let ws_tmp = TempDir::new().unwrap();
    let ws = ws_tmp.path();
    let db = ws.join("engrams").join("context.db");

    git_init(ws);
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/main.rs"), "fn main() {}\n").unwrap();
    git_commit_all(ws, "initial");

    run_json(engrams_ws_cmd(ws, &db).arg("init"));

    let dec = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Anchor main entry point",
        "--anchor",
        "src/main.rs",
        "--pr",
        "https://github.com/example/repo/pull/1",
        "--force",
    ]));
    let dec_id = dec["id"].as_i64().unwrap();
    // Mark decision accessed so `never_read` stays clean.
    run_json(engrams_ws_cmd(ws, &db).args(["decision", "get", &dec_id.to_string()]));

    let (dead_schema_link_id, dead_code_link_id) = {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (id, uuid, name, summary, centroid_json, status, created_at, updated_at) \
             VALUES (10, 'u-schema-10', 'valid-schema', 'Valid', '{}', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schemas (id, uuid, name, summary, centroid_json, status, created_at, updated_at) \
             VALUES (20, 'u-schema-20', 'doomed-schema', 'Doomed', '{}', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO code_nodes (id, kind, path, symbol, first_seen, last_seen) \
             VALUES (200, 'file', 'src/deleted_node.rs', '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();

        // Valid member_of link -> schema:10
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
             VALUES ('decision', ?1, 'schema', '10', 'member_of', '2026-01-01T00:00:00Z', 'manual')",
            [dec_id.to_string()],
        )
        .unwrap();

        // Soon-to-be-dangling link -> schema:20
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
             VALUES ('decision', ?1, 'schema', '20', 'member_of', '2026-01-01T00:00:00Z', 'manual')",
            [dec_id.to_string()],
        )
        .unwrap();
        let schema_link_id = conn.last_insert_rowid();

        // Soon-to-be-dangling derived link -> code:200
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin, source) \
             VALUES ('decision', ?1, 'code', '200', 'anchored_to', '2026-01-01T00:00:00Z', 'derived', 'anchor')",
            [dec_id.to_string()],
        )
        .unwrap();
        let code_link_id = conn.last_insert_rowid();

        (schema_link_id, code_link_id)
    };

    // While schema:20 and code:200 exist, dangling_links is empty.
    let doc_clean = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc_clean["dangling_links"], json!([]));
    assert_eq!(doc_clean["ok"], json!(true));

    // Delete schema:20 and code:200 out from under context_links.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute("DELETE FROM schemas WHERE id = 20", [])
            .unwrap();
        conn.execute("DELETE FROM code_nodes WHERE id = 200", [])
            .unwrap();
    }

    let doc_dangling = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc_dangling["ok"], json!(false));
    assert_eq!(
        doc_dangling["dangling_links"],
        json!([
            {
                "id": dead_schema_link_id,
                "source": format!("decision:{dec_id}"),
                "target": "schema:20",
            },
            {
                "id": dead_code_link_id,
                "source": format!("decision:{dec_id}"),
                "target": "code:200",
            }
        ])
    );

    // `doctor --fix` runs cleanly without SQL errors and still flags the dangling links.
    let doc_fix = run_json(engrams_ws_cmd(ws, &db).args(["doctor", "--fix"]));
    assert!(doc_fix.get("fixed").is_some());
    assert_eq!(
        doc_fix["dangling_links"],
        json!([
            {
                "id": dead_schema_link_id,
                "source": format!("decision:{dec_id}"),
                "target": "schema:20",
            },
            {
                "id": dead_code_link_id,
                "source": format!("decision:{dec_id}"),
                "target": "code:200",
            }
        ])
    );
}

#[test]
fn doctor_deduplicates_git_diff_for_shared_sha_and_directory_anchors() {
    let ws_tmp = TempDir::new().unwrap();
    let ws = ws_tmp.path();
    let db = ws.join("engrams").join("context.db");

    git_init(ws);
    std::fs::create_dir_all(ws.join("pkg")).unwrap();
    std::fs::write(ws.join("pkg/a.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(ws.join("pkg/b.rs"), "pub fn b() {}\n").unwrap();
    std::fs::write(ws.join("untouched.rs"), "pub fn u() {}\n").unwrap();
    git_commit_all(ws, "base commit");

    run_json(engrams_ws_cmd(ws, &db).arg("init"));

    // Log 4 decisions sharing the exact same HEAD commit SHA:
    // d1: unanchored, d2: file anchor, d3: directory anchor, d4: untouched file anchor.
    let d1 = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Unanchored decision",
        "--force",
    ]));
    let d2 = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "File anchored decision",
        "--anchor",
        "pkg/a.rs",
        "--force",
    ]));
    let d3 = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Directory anchored decision",
        "--anchor",
        "pkg",
        "--force",
    ]));
    let d4 = run_json(engrams_ws_cmd(ws, &db).args([
        "decision",
        "log",
        "--summary",
        "Untouched file decision",
        "--anchor",
        "untouched.rs",
        "--force",
    ]));
    assert_eq!(d1["commit_sha"], d2["commit_sha"]);
    assert_eq!(d2["commit_sha"], d3["commit_sha"]);
    assert_eq!(d3["commit_sha"], d4["commit_sha"]);

    // Modify only pkg/a.rs and commit.
    std::fs::write(ws.join("pkg/a.rs"), "pub fn a_updated() {}\n").unwrap();
    git_commit_all(ws, "modify pkg/a.rs");

    let doc = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc["git"], json!("ok"));
    let stale = doc["stale_decisions"].as_array().unwrap();
    assert_eq!(stale.len(), 2);
    assert_eq!(stale[0]["id"], d2["id"]);
    assert_eq!(stale[0]["changed_paths"], json!(["pkg/a.rs"]));
    assert_eq!(stale[1]["id"], d3["id"]);
    assert_eq!(stale[1]["changed_paths"], json!(["pkg/a.rs"]));
}

#[test]
fn report_topics_and_activity_return_expected_shapes() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("report.db");

    run_json(engrams_cmd(&db).arg("init"));
    run_json(engrams_cmd(&db).args([
        "active-context",
        "update",
        "--content",
        r#"{"focus":"wave1d"}"#,
    ]));

    let d1 = run_json(engrams_cmd(&db).args([
        "decision",
        "log",
        "--summary",
        "Report live decision",
        "--contract",
        "fn handle() -> Result<Value>",
        "--tags",
        "report,wave1d",
        "--importance",
        "8",
        "--force",
    ]));
    let d2 = run_json(engrams_cmd(&db).args([
        "decision",
        "log",
        "--summary",
        "Report archived decision",
        "--force",
    ]));
    let p1 = run_json(engrams_cmd(&db).args([
        "pattern",
        "log",
        "--name",
        "report-live-pattern",
        "--description",
        "Live pattern",
        "--tags",
        "report",
    ]));
    let p2 = run_json(engrams_cmd(&db).args([
        "pattern",
        "log",
        "--name",
        "report-archived-pattern",
        "--description",
        "Archived pattern",
    ]));
    let prog = run_json(engrams_cmd(&db).args([
        "progress",
        "log",
        "--status",
        "InProgress",
        "--description",
        "Testing report dispatch",
    ]));
    run_json(engrams_cmd(&db).args([
        "custom",
        "set",
        "--category",
        "bench",
        "--key",
        "target",
        "--value",
        r#"{"ms":1}"#,
        "--json",
    ]));
    run_json(engrams_cmd(&db).args([
        "link",
        "add",
        "--source-type",
        "progress-entry",
        "--source-id",
        &prog["id"].as_i64().unwrap().to_string(),
        "--target-type",
        "decision",
        "--target-id",
        &d1["id"].as_i64().unwrap().to_string(),
        "--rel",
        "implements",
    ]));

    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE decisions SET archived = 1 WHERE id = ?1",
            [d2["id"].as_i64().unwrap()],
        )
        .unwrap();
        conn.execute(
            "UPDATE system_patterns SET archived = 1 WHERE id = ?1",
            [p2["id"].as_i64().unwrap()],
        )
        .unwrap();
    }

    let rep_decisions = run_json(engrams_cmd(&db).args(["report", "decisions", "--limit", "10"]));
    let dec_arr = rep_decisions.as_array().unwrap();
    assert_eq!(dec_arr.len(), 1);
    assert_eq!(dec_arr[0]["id"], d1["id"]);
    assert_eq!(
        dec_arr[0]["contract"],
        json!("fn handle() -> Result<Value>")
    );
    assert_eq!(dec_arr[0]["importance"], json!(8));

    let rep_patterns = run_json(engrams_cmd(&db).args(["report", "patterns", "--limit=-1"]));
    let pat_arr = rep_patterns.as_array().unwrap();
    assert_eq!(pat_arr.len(), 1);
    assert_eq!(pat_arr[0]["id"], p1["id"]);

    let rep_progress = run_json(engrams_cmd(&db).args(["report", "progress"]));
    assert_eq!(rep_progress.as_array().unwrap().len(), 1);

    let rep_links = run_json(engrams_cmd(&db).args(["report", "links"]));
    assert!(!rep_links.as_array().unwrap().is_empty());

    let rep_ctx = run_json(engrams_cmd(&db).args(["report", "context"]));
    assert_eq!(rep_ctx["content"]["focus"], json!("wave1d"));

    let rep_full = run_json(engrams_cmd(&db).args(["report", "--limit=-1"]));
    assert_eq!(rep_full["decisions"].as_array().unwrap().len(), 1);
    assert_eq!(rep_full["patterns"].as_array().unwrap().len(), 1);
    assert_eq!(rep_full["progress"].as_array().unwrap().len(), 1);

    let act = run_json(engrams_cmd(&db).args(["activity", "--hours", "24"]));
    assert_eq!(act["decisions"].as_array().unwrap().len(), 1);
    assert_eq!(act["decisions"][0]["id"], d1["id"]);
    assert_eq!(act["patterns"].as_array().unwrap().len(), 1);
    assert_eq!(act["patterns"][0]["id"], p1["id"]);
    assert_eq!(act["progress"].as_array().unwrap().len(), 1);
    assert_eq!(act["custom_data"].as_array().unwrap().len(), 1);
}

#[test]
fn batch_deferred_side_effects_preserves_output_rules_coanchors_and_rollback() {
    let ws_tmp = TempDir::new().unwrap();
    let ws = ws_tmp.path();
    let db = ws.join("engrams").join("context.db");

    git_init(ws);
    std::fs::write(ws.join("README.md"), "# batch test\n").unwrap();
    git_commit_all(ws, "init");

    run_json(engrams_ws_cmd(ws, &db).arg("init"));
    run_json(engrams_ws_cmd(ws, &db).args(["install", "--harness", "omp"]));

    // 1. Batch-insert 3 patterns (2 checkable regex + 1 prose) sharing 2 tags.
    let pattern_items = json!([
        {
            "name": "no-dbg-macro",
            "description": "Forbid dbg! in production",
            "tags": ["rust", "hygiene"],
            "check_kind": "regex",
            "check_expr": "dbg!\\(",
            "severity": "error"
        },
        {
            "name": "no-todo-macro",
            "description": "Forbid todo! in production",
            "tags": ["rust", "hygiene"],
            "check_kind": "regex",
            "check_expr": "todo!\\(",
            "severity": "warn"
        },
        {
            "name": "prose-only-convention",
            "description": "Shared tags without check_kind",
            "tags": ["rust", "hygiene"]
        }
    ]);
    let batch_pat = run_json(engrams_ws_cmd(ws, &db).args([
        "batch",
        "--type",
        "pattern",
        "--items",
        &pattern_items.to_string(),
    ]));
    assert_eq!(batch_pat, json!({ "created": 3, "ids": [1, 2, 3] }));

    // Rules directory is written once and completely fresh according to `doctor` + manifest.
    let doc = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc["rules"]["exported"], json!(true));
    assert_eq!(doc["rules"]["stale"], json!(false));
    assert_eq!(doc["rules"]["unexported"], json!([]));
    let manifest_raw =
        std::fs::read_to_string(ws.join(".omp/rules/.engrams-manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest["rules"].as_array().unwrap().len(), 2);

    // Co-anchor `relates_to` edges exist across all 3 pairs of patterns (3 edges, weight 2.0).
    {
        let conn = Connection::open(&db).unwrap();
        let co_edges: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM context_links WHERE origin = 'derived' AND source = 'co_anchor' AND relationship_type = 'relates_to' AND weight = 2.0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(co_edges, 3);
    }

    // 2. Batch-insert 2 decisions sharing `["rust", "hygiene"]` -> FTS indexed + co-anchor edges to patterns & each other.
    let decision_items = json!([
        {
            "summary": "Batch decision alpha",
            "rationale": "Testing deferred batch co-anchors",
            "details": "Alpha implementation",
            "tags": ["rust", "hygiene"]
        },
        {
            "summary": "Batch decision beta",
            "rationale": "Testing FTS trigger in batch",
            "tags": ["rust", "hygiene"]
        }
    ]);
    let batch_dec = run_json(engrams_ws_cmd(ws, &db).args([
        "batch",
        "--type",
        "decision",
        "--items",
        &decision_items.to_string(),
    ]));
    assert_eq!(batch_dec, json!({ "created": 2, "ids": [1, 2] }));

    let search_alpha = run_json(engrams_ws_cmd(ws, &db).args(["decision", "search", "alpha"]));
    assert_eq!(search_alpha.as_array().unwrap().len(), 1);
    assert_eq!(search_alpha[0]["id"], json!(1));
    assert!(search_alpha[0]["commit_sha"].as_str().is_some());

    {
        let conn = Connection::open(&db).unwrap();
        // 5 items all sharing ["rust", "hygiene"] -> C(5, 2) = 10 total co_anchor edges.
        let total_co_edges: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM context_links WHERE origin = 'derived' AND source = 'co_anchor'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(total_co_edges, 10);
    }

    // 3. Invalid regex in batch item #2 rolls back item #1 and leaves .omp/rules untouched.
    let bad_patterns = json!([
        {
            "name": "should-rollback-pattern",
            "check_kind": "regex",
            "check_expr": "panic!\\(",
            "severity": "error"
        },
        {
            "name": "broken-regex-pattern",
            "check_kind": "regex",
            "check_expr": "(unclosed",
            "severity": "error"
        }
    ]);
    let bad_out = run_raw(engrams_ws_cmd(ws, &db).args([
        "batch",
        "--type",
        "pattern",
        "--items",
        &bad_patterns.to_string(),
    ]));
    assert!(!bad_out.status.success());

    let pat_list = run_json(engrams_ws_cmd(ws, &db).args(["pattern", "list"]));
    assert_eq!(pat_list.as_array().unwrap().len(), 3);
    let doc_after_fail = run_json(engrams_ws_cmd(ws, &db).arg("doctor"));
    assert_eq!(doc_after_fail["rules"]["stale"], json!(false));
    let manifest_after_fail: Value = serde_json::from_str(
        &std::fs::read_to_string(ws.join(".omp/rules/.engrams-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest_after_fail["rules"].as_array().unwrap().len(), 2);

    // 4. Progress & custom-data batches preserve exact output shape.
    let prog_items = json!([
        { "status": "Todo", "description": "Step 1" },
        { "status": "Done", "description": "Step 2", "parent_id": 1 }
    ]);
    let batch_prog = run_json(engrams_ws_cmd(ws, &db).args([
        "batch",
        "--type",
        "progress",
        "--items",
        &prog_items.to_string(),
    ]));
    assert_eq!(batch_prog, json!({ "created": 2, "ids": [1, 2] }));

    let custom_items = json!([
        { "category": "cfg", "key": "k1", "value": "v1" },
        { "category": "cfg", "key": "k2", "value": { "nested": true }, "json": true }
    ]);
    let batch_custom = run_json(engrams_ws_cmd(ws, &db).args([
        "batch",
        "--type",
        "custom-data",
        "--items",
        &custom_items.to_string(),
    ]));
    assert_eq!(batch_custom, json!({ "created": 2, "ids": [1, 2] }));
}
