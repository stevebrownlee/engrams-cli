//! Wave 1E (`transfer-schemas`) audit & regression suite.
//!
//! Covers all 5 Wave 1E deliverables end-to-end:
//! 1. `export` stale `.md` pruning (P0 Bug 1.8 zombie prevention) + borrowed YAML fidelity
//! 2. `import` cached statements + memoized `code::upsert_file` deduplication
//! 3. `schemas::retrieval` sargable index joins (`EXPLAIN QUERY PLAN` + composite reads)
//! 4. `schemas::{gates,prompts,propose,confirm}` zero-alloc Jaccard, single-pass
//!    `claimed_territory`, cached `confirmed_schemas`, and UTC timestamp fast path
//! 5. `schemas::{scan,kind,list}` SQL pushdown / batched `kind` classification /
//!    single-schema `show` counts, and `consolidate` inverted-index `merge_suggestions`

use assert_cmd::Command;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use tempfile::TempDir;

fn engrams(db: &Path) -> Command {
    let mut cmd = Command::cargo_bin("engrams").unwrap();
    cmd.arg("--db").arg(db).env("NO_COLOR", "1");
    cmd
}

fn run_json(cmd: &mut Command) -> Value {
    let out = cmd.assert().success().get_output().stdout.clone();
    serde_json::from_slice(&out).unwrap()
}

fn explain_details(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    stmt.query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

#[test]
fn export_delete_reexport_import_prunes_stale_md_and_prevents_zombie_resurrection() {
    let temp = TempDir::new().unwrap();
    let src_db = temp.path().join("src.db");
    let dst_db = temp.path().join("dst.db");
    let export_dir = temp.path().join("export_bundle");

    // 1. Seed multiple rows across all exported entity & context tables, including
    // YAML edge-case strings (booleans/null-like keywords, colons, quotes).
    run_json(engrams(&src_db).args([
        "product-context",
        "update",
        "--content",
        r#"{"vision":"zero-cost"}"#,
    ]));
    run_json(engrams(&src_db).args([
        "active-context",
        "update",
        "--content",
        r#"{"focus":"wave1e"}"#,
    ]));

    for (summary, tag, anchor) in [
        (
            "Keep primary architecture decision: TRUE",
            "True",
            "src/keep_a.rs",
        ),
        (
            "Keep secondary architecture decision",
            "Null",
            "src/keep_b.rs",
        ),
        (
            "Keep tertiary architecture decision",
            "wave1",
            "src/keep_c.rs",
        ),
        (
            "Zombie decision slated for deletion",
            "zombie",
            "src/zombie.rs",
        ),
    ] {
        run_json(engrams(&src_db).args([
            "decision",
            "log",
            "--summary",
            summary,
            "--rationale",
            "Rationale with: colon and \"quotes\" and 'apostrophes'",
            "--tags",
            tag,
            "--anchor",
            anchor,
            "--force",
        ]));
    }

    for (name, desc) in [
        ("keep-pattern", "Retained pattern rule"),
        ("zombie-pattern", "Deleted pattern rule"),
    ] {
        run_json(engrams(&src_db).args([
            "pattern",
            "log",
            "--name",
            name,
            "--description",
            desc,
            "--tags",
            "policy",
        ]));
    }

    for desc in ["Retained progress entry", "Deleted progress entry"] {
        run_json(engrams(&src_db).args([
            "progress",
            "log",
            "--status",
            "Done",
            "--description",
            desc,
        ]));
    }

    for (key, val) in [("keep-key", r#""yes""#), ("zombie-key", r#""no""#)] {
        run_json(engrams(&src_db).args([
            "custom",
            "set",
            "--category",
            "cfg",
            "--key",
            key,
            "--value",
            val,
        ]));
    }

    run_json(engrams(&src_db).args([
        "link",
        "add",
        "--source-type",
        "decision",
        "--source-id",
        "1",
        "--target-type",
        "system-pattern",
        "--target-id",
        "1",
        "--rel",
        "implements",
    ]));
    let zombie_link = run_json(engrams(&src_db).args([
        "link",
        "add",
        "--source-type",
        "decision",
        "--source-id",
        "4",
        "--target-type",
        "system-pattern",
        "--target-id",
        "2",
        "--rel",
        "implements",
    ]));
    let zombie_link_id = zombie_link["id"].as_i64().unwrap();

    // Create two proposals and confirm the first into an active schema; also add a second
    // schema + proposal to delete before the second export.
    run_json(engrams(&src_db).args([
        "schema",
        "propose",
        "--name",
        "retained-schema",
        "--statement",
        "Exported bundles mirror only live database entities across runs",
        "--trigger",
        "exporting into a pre-existing directory",
        "--rule",
        "prune markdown files not written in the current run",
        "--members",
        "decision:1,decision:2,decision:3",
    ]));
    run_json(engrams(&src_db).args(["schema", "confirm", "proposal:1"]));

    {
        let conn = Connection::open(&src_db).unwrap();
        conn.execute(
            "INSERT INTO schemas (id, uuid, name, summary, status, centroid_json, created_at, updated_at) \
             VALUES (2, 'zombie-schema-uuid', 'zombie-schema', 'When z: drop', 'active', '{}', \
                     '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_proposals \
             (id, uuid, name, statement, summary, scope_json, members_json, evidence_json, source_kind, created_at) \
             VALUES (2, 'zombie-prop-uuid', 'zombie-prop', 'Zombie claim', 'When z: drop', \
                     '{\"tags\":[],\"paths\":[]}', '[\"decision:4\"]', \
                     '{\"notes\":1,\"files\":1,\"days\":1,\"contrary\":0}', 'manual', '2026-10-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
             VALUES ('2026-10-05T00:00:00Z', 'prime', NULL, 'schema', 1)",
            [],
        )
        .unwrap();
    }

    let zombie_anchor_id: i64 = {
        let conn = Connection::open(&src_db).unwrap();
        conn.query_row(
            "SELECT id FROM item_anchors WHERE item_type = 'decision' AND item_id = 4",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };

    // 2. First export: populates every subdirectory + manifest + retrieval_surfaces.json.
    run_json(engrams(&src_db).args(["export", "--path", export_dir.to_str().unwrap()]));
    assert!(export_dir.join("manifest.json").exists());
    assert!(export_dir.join("product_context.md").exists());
    assert!(export_dir.join("active_context.md").exists());
    assert!(export_dir.join("decisions/4.md").exists());
    assert!(export_dir.join("patterns/2.md").exists());
    assert!(export_dir.join("progress/2.md").exists());
    assert!(export_dir.join("custom_data/2.md").exists());
    assert!(export_dir
        .join(format!("links/{zombie_link_id}.md"))
        .exists());
    assert!(export_dir
        .join(format!("anchors/{zombie_anchor_id}.md"))
        .exists());
    assert!(export_dir.join("schemas/2.md").exists());
    assert!(export_dir.join("schema_proposals/2.md").exists());
    assert!(export_dir.join("schemas/retrieval_surfaces.json").exists());

    // Plant an extra orphan markdown file in `decisions/` as well.
    std::fs::write(export_dir.join("decisions/9999.md"), "---\nid: 9999\n---\n").unwrap();

    // 3. Delete rows across every table (including product_context) in `src_db`.
    {
        let conn = Connection::open(&src_db).unwrap();
        conn.execute("DELETE FROM context_links WHERE id = ?1", [zombie_link_id])
            .unwrap();
        conn.execute_batch(
            "DELETE FROM product_context;
             DELETE FROM item_anchors WHERE item_type = 'decision' AND item_id = 4;
             DELETE FROM decisions WHERE id = 4;
             DELETE FROM system_patterns WHERE id = 2;
             DELETE FROM progress_entries WHERE id = 2;
             DELETE FROM custom_data WHERE id = 2;
             DELETE FROM schemas WHERE id = 2;
             DELETE FROM schema_proposals WHERE id = 2;",
        )
        .unwrap();
    }

    // 4. Re-export into the SAME directory: stale `.md` files must be pruned,
    // while `manifest.json`, `schemas/retrieval_surfaces.json`, and live `.md` stay.
    run_json(engrams(&src_db).args(["export", "--path", export_dir.to_str().unwrap()]));
    assert!(!export_dir.join("product_context.md").exists());
    assert!(export_dir.join("active_context.md").exists());
    assert!(!export_dir.join("decisions/4.md").exists());
    assert!(!export_dir.join("decisions/9999.md").exists());
    assert!(!export_dir.join("patterns/2.md").exists());
    assert!(!export_dir.join("progress/2.md").exists());
    assert!(!export_dir.join("custom_data/2.md").exists());
    assert!(!export_dir
        .join(format!("links/{zombie_link_id}.md"))
        .exists());
    assert!(!export_dir
        .join(format!("anchors/{zombie_anchor_id}.md"))
        .exists());
    assert!(!export_dir.join("schemas/2.md").exists());
    assert!(!export_dir.join("schema_proposals/2.md").exists());
    assert!(export_dir.join("manifest.json").exists());
    assert!(export_dir.join("schemas/retrieval_surfaces.json").exists());
    assert!(export_dir.join("decisions/1.md").exists());
    assert!(export_dir.join("schemas/1.md").exists());

    // 5. Import into a fresh DB: deleted rows must NOT be resurrected, and YAML
    // special-scalar strings ("True", "Null", colons/quotes) round-trip intact.
    let imp = run_json(engrams(&dst_db).args(["import", "--path", export_dir.to_str().unwrap()]));
    assert_eq!(imp["imported"]["decisions"], 3);
    assert_eq!(imp["imported"]["patterns"], 1);
    assert_eq!(imp["imported"]["progress"], 1);
    assert_eq!(imp["imported"]["custom_data"], 1);
    assert_eq!(imp["imported"]["schemas"], 1);
    assert_eq!(imp["imported"]["schema_proposals"], 1);

    let dst = Connection::open(&dst_db).unwrap();
    let count = |table: &str| -> i64 {
        dst.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count("product_context"), 0);
    assert_eq!(count("decisions"), 3);
    assert_eq!(count("system_patterns"), 1);
    assert_eq!(count("progress_entries"), 1);
    assert_eq!(count("custom_data"), 1);
    assert_eq!(count("schemas"), 1);
    assert_eq!(count("schema_proposals"), 1);

    let (sum1, tags1): (String, String) = dst
        .query_row(
            "SELECT summary, tags FROM decisions WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sum1, "Keep primary architecture decision: TRUE");
    assert_eq!(tags1, r#"["True"]"#);
}

#[test]
fn import_memoizes_code_upsert_across_links_schemas_and_surfaces() {
    let ws = TempDir::new().unwrap();
    let src_dir = ws.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::write(
        src_dir.join("hot.rs"),
        "//! Hot module doc\npub fn compute_fast() -> usize { 42 }\n",
    )
    .unwrap();

    let src_db = ws.path().join("src.db");
    let dst_db = ws.path().join("dst.db");
    let export_dir = ws.path().join("bundle");

    for i in 1..=5 {
        run_json(
            Command::cargo_bin("engrams")
                .unwrap()
                .arg("--workspace")
                .arg(ws.path())
                .arg("--db")
                .arg(&src_db)
                .args([
                    "decision",
                    "log",
                    "--summary",
                    &format!("Decision {i} referencing hot module #{i}"),
                    "--anchor",
                    "src/hot.rs",
                    "--force",
                ]),
        );
    }

    // Attach schema membership and multiple retrieval_surfaces rows to the same code node.
    {
        let conn = Connection::open(&src_db).unwrap();
        let code_id: i64 = conn
            .query_row(
                "SELECT id FROM code_nodes WHERE kind = 'file' AND path = 'src/hot.rs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO schemas (id, uuid, name, summary, status, centroid_json, created_at, updated_at) \
             VALUES (1, 's-hot', 'hot-schema', 'When editing hot.rs: keep zero-alloc', 'active', '{}', \
                     '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
             VALUES ('code', ?1, 'schema', '1', 'member_of', '2026-10-01T00:00:00Z', 'manual')",
            [code_id.to_string()],
        )
        .unwrap();
        for n in 1..=6 {
            conn.execute(
                "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
                 VALUES (?1, 'relevant', 'src/hot.rs', 'code', ?2)",
                rusqlite::params![format!("2026-10-0{n}T00:00:00Z"), code_id],
            )
            .unwrap();
        }
    }

    run_json(engrams(&src_db).args(["export", "--path", export_dir.to_str().unwrap()]));
    run_json(
        Command::cargo_bin("engrams")
            .unwrap()
            .arg("--workspace")
            .arg(ws.path())
            .arg("--db")
            .arg(&dst_db)
            .args(["import", "--path", export_dir.to_str().unwrap()]),
    );

    let dst = Connection::open(&dst_db).unwrap();
    let code_rows: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM code_nodes WHERE kind = 'file' AND path = 'src/hot.rs'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(code_rows, 1, "code::upsert_file must deduplicate to 1 row");
    let surf_rows: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM retrieval_surfaces WHERE node_kind = 'code'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(surf_rows, 6);
}

#[test]
fn retrieval_queries_use_sargable_anchor_and_link_indexes_and_preserve_brief_results() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("sargable.db");

    for (summary, path) in [
        ("First schema member decision", "src/alpha.rs"),
        ("Second schema member decision", "src/beta.rs"),
        ("Third schema member decision", "src/gamma.rs"),
    ] {
        run_json(engrams(&db).args([
            "decision",
            "log",
            "--summary",
            summary,
            "--anchor",
            path,
            "--force",
        ]));
    }
    run_json(engrams(&db).args([
        "schema",
        "propose",
        "--name",
        "sargable-alpha",
        "--statement",
        "Anchor joins cast the text link id to integer so item_anchors index seeks",
        "--trigger",
        "joining context_links against item_anchors",
        "--rule",
        "keep item_anchors columns unwrapped on the equality predicate",
        "--members",
        "decision:1,decision:2,decision:3",
    ]));
    run_json(engrams(&db).args(["schema", "confirm", "proposal:1"]));

    // Add a neighboring schema sharing 2 members with schema 1 via SQL to test neighborhood.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (id, uuid, name, summary, status, centroid_json, created_at, updated_at) \
             VALUES (2, 's-neighbor', 'sargable-beta', 'When joining links: avoid string concat', 'active', '{}', \
                     '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z')",
            [],
        )
        .unwrap();
        for did in ["1", "2"] {
            conn.execute(
                "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
                 VALUES ('decision', ?1, 'schema', '2', 'member_of', '2026-10-01T00:00:00Z', 'manual')",
                [did],
            )
            .unwrap();
        }

        // Verify EXPLAIN QUERY PLAN for `member_anchors`:
        let ma_plan = explain_details(
            &conn,
            "SELECT DISTINCT a.path FROM context_links l \
             JOIN item_anchors a ON a.item_type = l.source_item_type \
              AND a.item_id = CAST(l.source_item_id AS INTEGER) \
             WHERE l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' AND l.target_item_id = CAST(1 AS TEXT) \
             ORDER BY a.path",
        );
        assert!(
            ma_plan.iter().any(|d| {
                d.contains("(item_type=? AND item_id=?)")
                    && (d.contains("idx_anchors_item")
                        || d.contains("sqlite_autoindex_item_anchors_1"))
            }),
            "member_anchors must index-seek item_anchors: {ma_plan:?}"
        );
        assert!(
            !ma_plan.iter().any(|d| d.starts_with("SCAN a")),
            "member_anchors must not full-scan item_anchors: {ma_plan:?}"
        );

        // Verify EXPLAIN QUERY PLAN for `active_for_members`:
        let afm_plan = explain_details(
            &conn,
            "SELECT s.id, s.name, s.statement, s.summary, s.scope_json, s.kind, MIN(a.path) \
             FROM schemas s \
             JOIN context_links l ON l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' AND l.target_item_id = s.id \
             LEFT JOIN item_anchors a ON a.item_type = l.source_item_type \
              AND a.item_id = CAST(l.source_item_id AS INTEGER) \
             WHERE s.status = 'active' AND (l.source_item_type = 'decision' AND l.source_item_id = '1') \
             GROUP BY s.id ORDER BY s.id",
        );
        assert!(
            afm_plan.iter().any(|d| {
                d.contains("(item_type=? AND item_id=?)")
                    && (d.contains("idx_anchors_item")
                        || d.contains("sqlite_autoindex_item_anchors_1"))
            }),
            "active_for_members must index-seek item_anchors: {afm_plan:?}"
        );
        assert!(
            !afm_plan.iter().any(|d| d.starts_with("SCAN a")),
            "active_for_members must not full-scan item_anchors: {afm_plan:?}"
        );

        // Verify EXPLAIN QUERY PLAN for `neighborhood`:
        let nh_plan = explain_details(
            &conn,
            "SELECT s.id, s.name, COUNT(*) AS shared \
             FROM ( \
               SELECT DISTINCT source_item_type, source_item_id FROM context_links \
               WHERE relationship_type = 'member_of' \
                 AND target_item_type = 'schema' AND target_item_id = CAST(1 AS TEXT) \
             ) m \
             JOIN context_links l ON l.source_item_type = m.source_item_type \
              AND l.source_item_id = m.source_item_id \
              AND l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' \
             JOIN schemas s ON s.id = CAST(l.target_item_id AS INTEGER) \
              AND l.target_item_id = CAST(s.id AS TEXT) \
             WHERE s.id != 1 \
             GROUP BY s.id ORDER BY shared DESC, s.id LIMIT 5",
        );
        assert!(nh_plan.iter().any(|d| d.contains("ix_links_target")));
        assert!(nh_plan.iter().any(|d| d.contains("ix_links_source")));
    }

    let brief = run_json(engrams(&db).args(["brief", "schema:1"]));
    assert_eq!(
        brief["brief"]["anchors"],
        json!(["src/alpha.rs", "src/beta.rs", "src/gamma.rs"])
    );
    assert_eq!(
        brief["brief"]["related_schemas"],
        json!([{"id": 2, "name": "sargable-beta", "shared_members": 2}])
    );

    let advise = run_json(engrams(&db).args(["advise", "src/alpha.rs"]));
    let schema_names: Vec<&str> = advise["schemas"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(schema_names.contains(&"sargable-alpha"));
}

#[test]
fn territory_gates_and_prompts_recurrence_preserve_semantics() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("gates_prompts.db");

    // Seed 6 distinct decisions across distinct files and tags.
    for i in 1..=6 {
        let tag = if i <= 4 {
            "cluster-alpha"
        } else {
            "cluster-beta"
        };
        run_json(engrams(&db).args([
            "decision",
            "log",
            "--summary",
            &format!("Distinct architectural constraint number {i} for module {i}"),
            "--tags",
            tag,
            "--anchor",
            &format!("src/mod_{i}.rs"),
            "--force",
        ]));
    }

    // Preview `schema prompts` is strictly read-only (Decision #100): calling twice returns
    // identical prompts without recording `schema_prompt_notices`.
    let p1 = run_json(engrams(&db).args(["schema", "prompts"]));
    let p2 = run_json(engrams(&db).args(["schema", "prompts"]));
    assert_eq!(p1, p2);
    assert_eq!(p1["prompts"].as_array().unwrap().len(), 1);
    assert_eq!(p1["prompts"][0]["source"]["ref"], "cluster-alpha");

    // Confirm a schema covering {decision:1, decision:2, decision:3, decision:4}.
    run_json(engrams(&db).args([
        "schema",
        "propose",
        "--name",
        "alpha-practice",
        "--statement",
        "Alpha subsystem modules isolate state transitions behind pure functions",
        "--trigger",
        "editing alpha subsystem modules",
        "--rule",
        "keep state transitions pure and deterministic",
        "--members",
        "decision:1,decision:2,decision:3,decision:4",
    ]));
    run_json(engrams(&db).args(["schema", "confirm", "proposal:1"]));

    // Subset {1,2,3} of {1,2,3,4} MUST be blocked by single-pass `claimed_territory`!
    engrams(&db)
        .args([
            "schema",
            "propose",
            "--name",
            "alpha-subset",
            "--statement",
            "Subset claim over already covered alpha notes",
            "--trigger",
            "editing alpha subset",
            "--rule",
            "do not duplicate territory",
            "--members",
            "decision:1,decision:2,decision:3",
        ])
        .assert()
        .failure();

    // Superset {1,2,3,4,5} MUST also be blocked by `claimed_territory` (b_subset_of_a / J=0.8 >= 0.7)!
    engrams(&db)
        .args([
            "schema",
            "propose",
            "--name",
            "alpha-superset",
            "--statement",
            "Superset claim swallowing existing alpha schema",
            "--trigger",
            "editing alpha superset",
            "--rule",
            "extend existing schema instead",
            "--members",
            "decision:1,decision:2,decision:3,decision:4,decision:5",
        ])
        .assert()
        .failure();

    // Partial overlap below 0.7 and non-subset ({decision:4, decision:5, decision:6} vs {1,2,3,4}:
    // intersection = 1, union = 6, Jaccard = 1/6 < 0.7, neither is subset) MUST succeed!
    let ok_partial = run_json(engrams(&db).args([
        "schema",
        "propose",
        "--name",
        "beta-bridge",
        "--statement",
        "Beta boundary modules validate inputs before crossing into alpha",
        "--trigger",
        "touching beta boundary handlers",
        "--rule",
        "validate inputs at boundary before invoking alpha",
        "--members",
        "decision:4,decision:5,decision:6",
    ]));
    assert_eq!(ok_partial["inserted"], true);

    // After alpha-practice is confirmed, `schema prompts` no longer prompts for `cluster-alpha`.
    let p_after = run_json(engrams(&db).args(["schema", "prompts"]));
    assert!(p_after["prompts"].as_array().unwrap().is_empty());
}

#[test]
fn scan_batches_kind_classification_and_show_queries_single_schema_counts() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("scan_show.db");

    {
        let conn = Connection::open(&db).unwrap();
        // Initialize DB via doctor/prime first so migrations & schema exist.
        drop(conn);
    }
    run_json(engrams(&db).args(["doctor"]));

    {
        let conn = Connection::open(&db).unwrap();
        // Cluster 1 (schema): checkable pattern + 2 decisions, recurring >14 days apart.
        conn.execute(
            "INSERT INTO system_patterns (id, uuid, timestamp, name, description, check_kind) \
             VALUES (1, 'p1', '2026-01-01T00:00:00Z', 'borrowed-params', 'Use borrowed ToSql slices', 'regex')",
            [],
        )
        .unwrap();
        for id in 1..=2 {
            conn.execute(
                "INSERT INTO decisions (id, uuid, timestamp, summary, tags) \
                 VALUES (?1, ?2, '2026-01-02T00:00:00Z', ?3, '[\"perf\"]')",
                rusqlite::params![id, format!("d{id}"), format!("Perf decision {id}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
                 VALUES ('decision', ?1, 'src/ops/mod.rs', '2026-01-02T00:00:00Z')",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
                 VALUES ('2026-02-15T00:00:00Z', 'advise', 'src/ops/mod.rs', 'decision', ?1)",
                [id],
            )
            .unwrap();
        }
        for (st, sid, tt, tid) in [
            ("decision", "1", "decision", "2"),
            ("decision", "1", "system_pattern", "1"),
            ("decision", "2", "system_pattern", "1"),
        ] {
            conn.execute(
                "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp) \
                 VALUES (?1, ?2, ?3, ?4, 'relates_to', '2026-01-02T00:00:00Z')",
                rusqlite::params![st, sid, tt, tid],
            )
            .unwrap();
        }

        // Cluster 2 (inventory): 3 linked code file nodes.
        for cid in 1..=3 {
            conn.execute(
                "INSERT INTO code_nodes (id, kind, path, symbol, first_seen, last_seen) \
                 VALUES (?1, 'file', ?2, '', '2026-01-05T00:00:00Z', '2026-01-05T00:00:00Z')",
                rusqlite::params![cid, format!("docs/note-{cid}.md")],
            )
            .unwrap();
        }
        for (a, b) in [("1", "2"), ("1", "3"), ("2", "3")] {
            conn.execute(
                "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp) \
                 VALUES ('code', ?1, 'code', ?2, 'relates_to', '2026-01-05T00:00:00Z')",
                rusqlite::params![a, b],
            )
            .unwrap();
        }
    }

    // Run 3 scans to clear stability >= 3.
    run_json(engrams(&db).args(["schema", "scan"]));
    run_json(engrams(&db).args(["schema", "scan"]));
    let s3 = run_json(engrams(&db).args(["schema", "scan"]));
    let cands = s3["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 2);
    assert_eq!(cands[0]["kind"], "schema");
    assert_eq!(cands[0]["reward_hits"], 2);
    assert_eq!(cands[1]["kind"], "inventory");

    // Seed two confirmed schemas with different member counts and guided surface counts
    // to verify `schema show` reports exact single-schema counts.
    {
        let conn = Connection::open(&db).unwrap();
        for (sid, name) in [(1_i64, "target-one"), (2_i64, "distractor-two")] {
            conn.execute(
                "INSERT INTO schemas (id, uuid, name, summary, summary_source, status, centroid_json, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 'When x: y', 'agent', 'active', '{}', '2026-03-01T00:00:00Z', '2026-03-01T00:00:00Z')",
                rusqlite::params![sid, format!("uuid-{sid}"), name],
            )
            .unwrap();
        }
        // Schema 1 has 2 members and 3 guided surfaces; Schema 2 has 1 member and 7 guided surfaces.
        for did in ["1", "2"] {
            conn.execute(
                "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
                 VALUES ('decision', ?1, 'schema', '1', 'member_of', '2026-03-01T00:00:00Z', 'manual')",
                [did],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin) \
             VALUES ('system_pattern', '1', 'schema', '2', 'member_of', '2026-03-01T00:00:00Z', 'manual')",
            [],
        )
        .unwrap();
        for i in 0..3 {
            conn.execute(
                "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
                 VALUES (?1, 'prime', NULL, 'schema', 1)",
                [format!("2026-03-02T00:00:0{i}Z")],
            )
            .unwrap();
        }
        for i in 0..7 {
            conn.execute(
                "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
                 VALUES (?1, 'prime', NULL, 'schema', 2)",
                [format!("2026-03-03T00:00:0{i}Z")],
            )
            .unwrap();
        }
    }

    let shown_1 = run_json(engrams(&db).args(["schema", "show", "target-one"]));
    assert_eq!(shown_1["schema"]["id"], 1);
    assert_eq!(shown_1["schema"]["member_count"], 2);
    assert_eq!(shown_1["schema"]["guided"], 3);

    let shown_2 = run_json(engrams(&db).args(["schema", "show", "distractor-two"]));
    assert_eq!(shown_2["schema"]["id"], 2);
    assert_eq!(shown_2["schema"]["member_count"], 1);
    assert_eq!(shown_2["schema"]["guided"], 7);
}

#[test]
fn consolidate_merge_suggestions_matches_tags_and_anchors_while_excluding_inactive() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("consolidate.db");

    // Pair (1, 2): near-duplicate summaries sharing tag "rusqlite".
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prepare cached rusqlite statements outside hot import loops",
        "--tags",
        "rusqlite,import",
        "--force",
    ]));
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prepare cached rusqlite statements before executing bulk import rows",
        "--tags",
        "rusqlite,perf",
        "--force",
    ]));

    // Pair (3, 4): near-duplicate summaries with NO tags, sharing file anchor only.
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prune stale markdown artifacts from entity export subdirectories",
        "--anchor",
        "src/ops/transfer/export.rs",
        "--force",
    ]));
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prune stale markdown files from export subdirectories on re-export",
        "--anchor",
        "src/ops/transfer/export.rs",
        "--force",
    ]));

    // Decision 5: superseded near-duplicate of 1 — must NOT appear in merge_suggestions!
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prepare cached rusqlite statements outside import loops legacy",
        "--tags",
        "rusqlite",
        "--force",
    ]));
    run_json(engrams(&db).args(["decision", "supersede", "5", "--by", "1"]));

    // Decision 6: archived near-duplicate of 1 — must NOT appear in merge_suggestions!
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Prepare cached rusqlite statements outside import loops archived",
        "--tags",
        "rusqlite",
        "--force",
    ]));
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute("UPDATE decisions SET archived = 1 WHERE id = 6", [])
            .unwrap();
    }

    let out = run_json(engrams(&db).args(["consolidate"]));
    let pairs: BTreeSet<(i64, i64)> = out["merge_suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["source"].as_i64().unwrap(), m["target"].as_i64().unwrap()))
        .collect();

    assert_eq!(pairs, BTreeSet::from([(1, 2), (3, 4)]));
    // Ordering must be strictly ascending by (source, target).
    let raw_pairs: Vec<(i64, i64)> = out["merge_suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["source"].as_i64().unwrap(), m["target"].as_i64().unwrap()))
        .collect();
    assert_eq!(raw_pairs, vec![(1, 2), (3, 4)]);
}
