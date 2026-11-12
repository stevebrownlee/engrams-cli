use assert_cmd::Command;
use rusqlite::Connection;
use serde_json::Value;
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
        .env("GIT_AUTHOR_NAME", "Wave2 Test")
        .env("GIT_AUTHOR_EMAIL", "wave2@example.com")
        .env("GIT_COMMITTER_NAME", "Wave2 Test")
        .env("GIT_COMMITTER_EMAIL", "wave2@example.com")
        .output()
        .expect("git command should execute");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_repo(repo: &Path) {
    git_run(repo, &["init"]);
}

fn commit_files(repo: &Path, files: &[(&str, &str)], msg: &str) {
    for (rel, content) in files {
        let full = repo.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();
        git_run(repo, &["add", "-f", rel]);
    }
    git_run(repo, &["commit", "-m", msg]);
}

#[test]
fn coverage_reports_dead_anchors_without_diff_and_respects_path_scopes() {
    let ws = TempDir::new().unwrap();
    let db_dir = TempDir::new().unwrap();
    let db = db_dir.path().join("context.db");
    let root = ws.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("src_extra")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("src/live.rs"), "pub fn live() {}\n").unwrap();
    fs::write(root.join("src/deleted.rs"), "pub fn gone() {}\n").unwrap();
    fs::write(root.join("src_extra/sibling.rs"), "pub fn sib() {}\n").unwrap();
    fs::write(root.join("docs/removed.md"), "# gone\n").unwrap();

    let d1 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Anchor live and soon-deleted src files",
        "--rationale",
        "Verify coverage dead anchor detection without --diff",
        "--anchor",
        "src/live.rs",
        "--anchor",
        "src/deleted.rs",
    ]));
    let d1_id = d1["id"].as_i64().unwrap();

    let p1 = run_json(engrams_ws(root, &db).args([
        "pattern",
        "log",
        "--name",
        "Also anchors src/deleted.rs and sibling/docs paths",
        "--description",
        "Scope boundary check for dead anchors",
        "--anchor",
        "src/deleted.rs",
        "--anchor",
        "src_extra/sibling.rs",
        "--anchor",
        "docs/removed.md",
    ]));
    let p1_id = p1["id"].as_i64().unwrap();

    // Remove the anchored files on disk so they become dead anchors.
    fs::remove_file(root.join("src/deleted.rs")).unwrap();
    fs::remove_file(root.join("src_extra/sibling.rs")).unwrap();
    fs::remove_file(root.join("docs/removed.md")).unwrap();

    // Unscoped `coverage` (no `--diff`) must report all dead anchors in the workspace.
    let all_cov = run_json(engrams_ws(root, &db).arg("coverage"));
    assert_eq!(all_cov["files"], 1);
    assert_eq!(all_cov["anchored"], 1);
    assert_eq!(all_cov["anchored_pct"], 1.0);
    let all_dead = all_cov["dead_anchors"].as_array().unwrap();
    assert_eq!(
        all_dead.len(),
        4,
        "expected all 4 dead anchor rows: {all_dead:?}"
    );

    // Scoped `coverage src` and `coverage ./src/` must include `src/deleted.rs`
    // while excluding `src_extra/sibling.rs` (prefix boundary) and `docs/removed.md`.
    for scope in ["src", "./src/"] {
        let scoped = run_json(engrams_ws(root, &db).args(["coverage", scope]));
        assert_eq!(scoped["files"], 1);
        assert_eq!(scoped["anchored"], 1);
        let dead = scoped["dead_anchors"].as_array().unwrap();
        assert_eq!(
            dead.len(),
            2,
            "scope {scope} dead_anchors mismatch: {dead:?}"
        );
        assert_eq!(dead[0]["path"], "src/deleted.rs");
        assert_eq!(dead[0]["item_type"], "decision");
        assert_eq!(dead[0]["item_id"], d1_id);
        assert_eq!(dead[1]["path"], "src/deleted.rs");
        assert_eq!(dead[1]["item_type"], "system_pattern");
        assert_eq!(dead[1]["item_id"], p1_id);
    }

    // Exact missing-file scope still reports its dead anchors even when `files == 0`.
    let missing_file_cov = run_json(engrams_ws(root, &db).args(["coverage", "docs/removed.md"]));
    assert_eq!(missing_file_cov["files"], 0);
    assert!(missing_file_cov["anchored_pct"].is_null());
    let doc_dead = missing_file_cov["dead_anchors"].as_array().unwrap();
    assert_eq!(doc_dead.len(), 1);
    assert_eq!(doc_dead[0]["path"], "docs/removed.md");
    assert_eq!(doc_dead[0]["item_id"], p1_id);
}

#[test]
fn coverage_multi_source_bfs_computes_exact_hop_distances() {
    let (ws, db) = workspace();
    let root = ws.path();
    init_git_repo(root);

    // Build a chain:
    //   decision -> hop1.rs (1 hop) --co_changes--> hop2.rs (2 hops) --co_changes--> hop3.rs (3 hops)
    //   system_pattern -> pat_hop1.rs (1 hop)
    //   isolated.rs (unreachable -> omitted from hops)
    commit_files(
        root,
        &[
            ("src/hop1.rs", "pub fn h1() {}\n"),
            ("src/hop2.rs", "pub fn h2() {}\n"),
        ],
        "cochange hop1+hop2 #1",
    );
    commit_files(
        root,
        &[
            ("src/hop1.rs", "pub fn h1() { let _ = 1; }\n"),
            ("src/hop2.rs", "pub fn h2() { let _ = 1; }\n"),
        ],
        "cochange hop1+hop2 #2",
    );
    commit_files(
        root,
        &[
            ("src/hop2.rs", "pub fn h2() { let _ = 2; }\n"),
            ("src/hop3.rs", "pub fn h3() {}\n"),
        ],
        "cochange hop2+hop3 #1",
    );
    commit_files(
        root,
        &[
            ("src/hop2.rs", "pub fn h2() { let _ = 3; }\n"),
            ("src/hop3.rs", "pub fn h3() { let _ = 3; }\n"),
        ],
        "cochange hop2+hop3 #2",
    );
    commit_files(
        root,
        &[
            ("src/pat_hop1.rs", "pub fn ph1() {}\n"),
            ("src/isolated.rs", "pub fn iso() {}\n"),
        ],
        "add pattern-anchored and isolated files",
    );

    run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Anchor hop1 directly",
        "--rationale",
        "Seed Decision at distance 0 in multi-source BFS",
        "--anchor",
        "src/hop1.rs",
    ]));
    run_json(engrams_ws(root, &db).args([
        "pattern",
        "log",
        "--name",
        "Anchor pat_hop1 directly",
        "--description",
        "Seed SystemPattern at distance 0 in multi-source BFS",
        "--anchor",
        "src/pat_hop1.rs",
    ]));

    let rebuilt = run_json(engrams_ws(root, &db).args(["graph", "rebuild", "--min-cochange", "2"]));
    assert_eq!(rebuilt["edges_by_source"]["anchor"], 2);
    assert_eq!(rebuilt["edges_by_source"]["cochange"], 2);

    let c_hop1 = run_json(engrams_ws(root, &db).args(["coverage", "src/hop1.rs"]));
    assert_eq!(c_hop1["median_hops"], 1.0);

    let c_pat = run_json(engrams_ws(root, &db).args(["coverage", "src/pat_hop1.rs"]));
    assert_eq!(c_pat["median_hops"], 1.0);

    let c_hop2 = run_json(engrams_ws(root, &db).args(["coverage", "src/hop2.rs"]));
    assert_eq!(c_hop2["median_hops"], 2.0);

    let c_hop3 = run_json(engrams_ws(root, &db).args(["coverage", "src/hop3.rs"]));
    assert_eq!(c_hop3["median_hops"], 3.0);

    let c_iso = run_json(engrams_ws(root, &db).args(["coverage", "src/isolated.rs"]));
    assert!(c_iso["median_hops"].is_null());

    // Aggregate over [1.0, 2.0, 3.0] + unreachable isolated.rs -> median of [1.0, 2.0, 3.0] is 2.0.
    let c_chain = run_json(engrams_ws(root, &db).args([
        "coverage",
        "src/hop1.rs",
        "src/hop2.rs",
        "src/hop3.rs",
        "src/isolated.rs",
    ]));
    assert_eq!(c_chain["files"], 4);
    assert_eq!(c_chain["anchored"], 1);
    assert_eq!(c_chain["median_hops"], 2.0);
}

#[test]
fn graph_model_loads_schemas_table_and_agrees_with_prime_and_doctor() {
    let (ws, db) = workspace();
    let root = ws.path();
    init_git_repo(root);
    commit_files(root, &[("src/lib.rs", "pub fn init() {}\n")], "initial");

    let d1 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Schema member decision",
        "--rationale",
        "Linked to schema:2",
    ]));
    let d1_id = d1["id"].as_i64().unwrap();

    let d2 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Unrelated telemetry retention window policy",
        "--rationale",
        "Remains an unlinked orphan node in graph",
        "--force",
    ]));
    let d2_id = d2["id"].as_i64().unwrap();

    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, centroid_json, created_at, updated_at) \
             VALUES ('u-s1', 'orphan-schema', 'unlinked schema', '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let s1_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, centroid_json, created_at, updated_at) \
             VALUES ('u-s2', 'linked-schema', 'linked schema', '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let s2_id = conn.last_insert_rowid();
        assert_eq!(s1_id, 1);
        assert_eq!(s2_id, 2);
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin, weight) \
             VALUES ('decision', ?1, 'schema', ?2, 'member_of', '2026-01-01T00:00:00Z', 'manual', 1.0)",
            rusqlite::params![d1_id.to_string(), s2_id.to_string()],
        )
        .unwrap();
    }

    run_json(engrams_ws(root, &db).args(["graph", "rebuild", "--no-git"]));

    // 1. `graph stats` counts both schemas (including the unlinked one) in `nodes.by_type.schema`.
    let stats = run_json(engrams_ws(root, &db).args(["graph", "stats"]));
    assert_eq!(stats["nodes"]["total"], 4);
    assert_eq!(stats["nodes"]["by_type"]["decision"], 2);
    assert_eq!(stats["nodes"]["by_type"]["schema"], 2);

    // 2. `graph orphans` surfaces `schema:1` and `decision:d2`, excluding linked `schema:2` and `decision:d1`.
    let orphans = run_json(engrams_ws(root, &db).args(["graph", "orphans"]));
    let orphan_list: Vec<&str> = orphans["orphans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["node"].as_str().unwrap())
        .collect();
    assert!(
        orphan_list.contains(&"schema:1"),
        "orphans: {orphan_list:?}"
    );
    assert!(
        orphan_list.contains(&format!("decision:{d2_id}").as_str()),
        "orphans: {orphan_list:?}"
    );
    assert!(!orphan_list.contains(&"schema:2"));
    assert!(!orphan_list.contains(&format!("decision:{d1_id}").as_str()));

    // 3. `doctor` agrees on `orphan_nodes`.
    let doc = run_json(engrams_ws(root, &db).arg("doctor"));
    let doc_orphans: Vec<&str> = doc["orphan_nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(doc_orphans.contains(&"schema:1"));
    assert!(!doc_orphans.contains(&"schema:2"));

    // 4. `graph neighbors --node schema:2` resolves `schema` kind and reports `decision:1`.
    let nbrs = run_json(engrams_ws(root, &db).args(["graph", "neighbors", "--node", "schema:2"]));
    assert_eq!(nbrs["neighbors"][0]["node"], format!("decision:{d1_id}"));

    // 5. `prime` uses the cached summary (4 nodes), then invalidates and recomputes
    //    (5 nodes) when a new `schemas` row is inserted without running `graph rebuild`.
    let prime_before = run_json(engrams_ws(root, &db).arg("prime"));
    assert_eq!(prime_before["graph"]["nodes"], 4);

    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, centroid_json, created_at, updated_at) \
             VALUES ('u-s3', 'fresh-schema', 'added post-rebuild', '{}', '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z')",
            [],
        )
        .unwrap();
    }

    let prime_after = run_json(engrams_ws(root, &db).arg("prime"));
    assert_eq!(prime_after["graph"]["nodes"], 5);
}

#[test]
fn rebuild_inverted_coanchor_and_memoized_cochange_produce_exact_deterministic_edges() {
    let (ws, db) = workspace();
    let root = ws.path();
    init_git_repo(root);

    // Commit 1..3: `src/a.rs` and `src/b.rs` co-change 3 times; `dist/gen.js`
    // (generated) and `src/ephemeral.rs` (deleted before rebuild) must be filtered.
    for round in 1..=3 {
        commit_files(
            root,
            &[
                (
                    "src/a.rs",
                    &format!("//! Module A doc\npub fn alpha_{round}() {{}}\n"),
                ),
                (
                    "src/b.rs",
                    &format!("//! Module B doc\npub struct Beta{round};\n"),
                ),
                ("dist/gen.js", &format!("function bundle{round}() {{}}\n")),
                ("src/ephemeral.rs", &format!("pub fn temp_{round}() {{}}\n")),
            ],
            &format!("cochange round {round}"),
        );
    }
    fs::remove_file(root.join("src/ephemeral.rs")).unwrap();
    git_run(root, &["add", "-A"]);
    git_run(root, &["commit", "-m", "delete ephemeral"]);

    let d1 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Core graph indexing contract",
        "--rationale",
        "Shared anchor and tags",
        "--tags",
        "alpha,beta",
        "--anchor",
        "src/a.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    // Shares 1 anchor (`src/a.rs`) + 0 tags with d1 -> weight 1.0.
    let d2 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Secondary anchor consumer on src/a.rs",
        "--rationale",
        "Shares only src/a.rs anchor",
        "--tags",
        "gamma",
        "--anchor",
        "src/a.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    // Shares 0 anchors + only 1 tag (`alpha`) -> must NOT emit a `co_anchor` edge!
    let _d3 = run_json(engrams_ws(root, &db).args([
        "decision",
        "log",
        "--summary",
        "Single-tag neighbor below threshold",
        "--rationale",
        "One shared tag without shared anchor must not link",
        "--tags",
        "alpha",
        "--anchor",
        "src/b.rs",
    ]));

    // Pattern shares 0 anchors + 2 tags (`alpha,beta`) with d1 -> weight 2.0.
    let p1 = run_json(engrams_ws(root, &db).args([
        "pattern",
        "log",
        "--name",
        "Alpha-Beta pattern",
        "--description",
        "Two shared tags qualify for co_anchor edge",
        "--tags",
        "alpha,beta,delta",
    ]))["id"]
        .as_i64()
        .unwrap();

    let rebuilt = run_json(engrams_ws(root, &db).args(["graph", "rebuild", "--min-cochange", "2"]));
    assert_eq!(rebuilt["edges_by_source"]["anchor"], 3);
    assert_eq!(rebuilt["edges_by_source"]["co_anchor"], 2);
    assert_eq!(rebuilt["edges_by_source"]["cochange"], 1);

    // Inspect persisted derived edges and code_nodes enrichment directly.
    let conn = Connection::open(&db).unwrap();
    let co_anchor_rows: Vec<(String, String, String, String, f64)> = conn
        .prepare(
            "SELECT source_item_type, source_item_id, target_item_type, target_item_id, weight \
             FROM context_links WHERE origin = 'derived' AND source = 'co_anchor' \
             ORDER BY source_item_type, CAST(source_item_id AS INTEGER), target_item_type, CAST(target_item_id AS INTEGER)",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();

    assert_eq!(
        co_anchor_rows,
        vec![
            (
                "decision".to_string(),
                d1.to_string(),
                "decision".to_string(),
                d2.to_string(),
                1.0,
            ),
            (
                "decision".to_string(),
                d1.to_string(),
                "system_pattern".to_string(),
                p1.to_string(),
                2.0,
            ),
        ]
    );

    struct CodeRow {
        path: String,
        symbols: Option<String>,
        module_doc: Option<String>,
        line_count: Option<i64>,
    }

    let code_rows: Vec<CodeRow> = conn
        .prepare("SELECT path, symbols, module_doc, line_count FROM code_nodes ORDER BY path ASC")
        .unwrap()
        .query_map([], |r| {
            Ok(CodeRow {
                path: r.get(0)?,
                symbols: r.get(1)?,
                module_doc: r.get(2)?,
                line_count: r.get(3)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(code_rows.len(), 2);
    assert_eq!(code_rows[0].path, "src/a.rs");
    assert!(code_rows[0].symbols.as_deref().unwrap().contains("alpha_3"));
    assert_eq!(code_rows[0].module_doc.as_deref(), Some("Module A doc"));
    assert_eq!(code_rows[0].line_count, Some(2));
    assert_eq!(code_rows[1].path, "src/b.rs");
    assert!(code_rows[1].symbols.as_deref().unwrap().contains("Beta3"));
    assert_eq!(code_rows[1].module_doc.as_deref(), Some("Module B doc"));
    assert_eq!(code_rows[1].line_count, Some(2));
    drop(conn);

    // Repeated `schema scan` invocations over the compact `NodeKey` Louvain graph
    // must keep identical cluster signatures/densities and advance stability_count 1 -> 2.
    let scan1 = run_json(engrams_ws(root, &db).args(["schema", "scan"]));
    let scan2 = run_json(engrams_ws(root, &db).args(["schema", "scan"]));
    let sigs1: Vec<(&str, Option<f64>, Option<i64>)> = scan1["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["cluster_sig"].as_str().unwrap(),
                c["density"].as_f64(),
                c["stability_count"].as_i64(),
            )
        })
        .collect();
    let sigs2: Vec<(&str, Option<f64>, Option<i64>)> = scan2["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["cluster_sig"].as_str().unwrap(),
                c["density"].as_f64(),
                c["stability_count"].as_i64(),
            )
        })
        .collect();
    assert!(!sigs1.is_empty());
    assert_eq!(sigs1.len(), sigs2.len());
    for ((sig1, dens1, stab1), (sig2, dens2, stab2)) in sigs1.iter().zip(sigs2.iter()) {
        assert_eq!(sig1, sig2);
        assert_eq!(dens1, dens2);
        assert_eq!(*stab1, Some(1));
        assert_eq!(*stab2, Some(2));
    }
}
