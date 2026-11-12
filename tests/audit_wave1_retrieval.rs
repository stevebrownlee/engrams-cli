use assert_cmd::Command;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use tempfile::TempDir;

fn engrams(db_path: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engrams"));
    cmd.arg("--db").arg(db_path);
    cmd.env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

fn run_json(cmd: &mut Command) -> Value {
    let out = cmd.assert().success().get_output().stdout.clone();
    serde_json::from_slice(&out).expect("valid JSON stdout")
}

#[test]
fn brief_progress_entry_handles_null_and_integer_parent_id_with_neighbors() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("context.db");

    let root_prog = run_json(engrams(&db).args([
        "progress",
        "log",
        "--status",
        "InProgress",
        "--description",
        "Root retrieval milestone",
    ]));
    let root_id = root_prog["id"].as_i64().unwrap();

    let child_prog = run_json(engrams(&db).args([
        "progress",
        "log",
        "--status",
        "Done",
        "--description",
        "Child retrieval subtask",
        "--parent-id",
        &root_id.to_string(),
    ]));
    let child_id = child_prog["id"].as_i64().unwrap();

    run_json(engrams(&db).args([
        "anchor",
        "add",
        "--type",
        "progress-entry",
        "--id",
        &root_id.to_string(),
        "--path",
        "src/ops/brief.rs",
    ]));

    let dec = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Fix progress_entry brief existence and parent_id decoding",
    ]));
    let dec_id = dec["id"].as_i64().unwrap();

    run_json(engrams(&db).args([
        "link",
        "add",
        "--source-type",
        "progress-entry",
        "--source-id",
        &root_id.to_string(),
        "--target-type",
        "decision",
        "--target-id",
        &dec_id.to_string(),
        "--rel",
        "implements",
    ]));

    // 1. Progress entry with parent_id = NULL + anchor + 1-hop neighbor
    let root_brief = run_json(engrams(&db).args(["brief", &format!("progress-entry:{root_id}")]));
    assert_eq!(root_brief["node"], format!("progress_entry:{root_id}"));
    assert_eq!(root_brief["kind"], "progress_entry");
    assert_eq!(root_brief["brief"]["status"], "InProgress");
    assert_eq!(
        root_brief["brief"]["description"],
        "Root retrieval milestone"
    );
    assert!(
        root_brief["brief"]["parent_id"].is_null(),
        "NULL parent_id should be absent/null: {root_brief}"
    );
    assert_eq!(root_brief["brief"]["anchors"], json!(["src/ops/brief.rs"]));

    let neighbors = root_brief["neighbors"].as_array().unwrap();
    let dec_neighbor = neighbors
        .iter()
        .find(|n| n["node"] == format!("decision:{dec_id}"))
        .expect("linked decision neighbor must appear");
    assert_eq!(dec_neighbor["hop"], 1);
    assert_eq!(
        dec_neighbor["summary"],
        "Fix progress_entry brief existence and parent_id decoding"
    );

    // 2. Progress entry with integer parent_id
    let child_brief = run_json(engrams(&db).args(["brief", &format!("progress-entry:{child_id}")]));
    assert_eq!(child_brief["node"], format!("progress_entry:{child_id}"));
    assert_eq!(child_brief["brief"]["status"], "Done");
    assert_eq!(
        child_brief["brief"]["description"],
        "Child retrieval subtask"
    );
    assert_eq!(child_brief["brief"]["parent_id"], json!(root_id));

    // 3. Non-existent progress-entry fails cleanly
    engrams(&db)
        .args(["brief", "progress-entry:99999"])
        .assert()
        .failure();
}

#[test]
fn brief_multi_hop_depth_1_2_3_emits_bare_refs_beyond_hop_1() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("context.db");

    let d1 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Gateway ingress authentication boundary",
    ]))["id"]
        .as_i64()
        .unwrap();
    let d2 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Token verifier middleware timeout budget",
    ]))["id"]
        .as_i64()
        .unwrap();
    let p1 = run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "hop-two-pattern",
        "--description",
        "Hop two pattern description",
    ]))["id"]
        .as_i64()
        .unwrap();
    let prog1 = run_json(engrams(&db).args([
        "progress",
        "log",
        "--status",
        "Done",
        "--description",
        "Hop three progress entry",
    ]))["id"]
        .as_i64()
        .unwrap();

    // Chain: decision:d1 -> decision:d2 -> system_pattern:p1 -> progress_entry:prog1
    run_json(engrams(&db).args([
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
        "depends_on",
    ]));
    run_json(engrams(&db).args([
        "link",
        "add",
        "--source-type",
        "decision",
        "--source-id",
        &d2.to_string(),
        "--target-type",
        "system-pattern",
        "--target-id",
        &p1.to_string(),
        "--rel",
        "implements",
    ]));
    run_json(engrams(&db).args([
        "link",
        "add",
        "--source-type",
        "system-pattern",
        "--source-id",
        &p1.to_string(),
        "--target-type",
        "progress-entry",
        "--target-id",
        &prog1.to_string(),
        "--rel",
        "relates_to",
    ]));

    // Materialize derived inverse edges to ensure cycle / bounce-back deduplication holds.
    run_json(engrams(&db).args(["graph", "rebuild", "--no-git"]));

    let target = format!("decision:{d1}");

    // Depth 1: only hop-1 neighbor, fully enriched.
    let b1 = run_json(engrams(&db).args(["brief", &target, "--depth", "1"]));
    assert_eq!(b1["depth"], 1);
    let n1 = b1["neighbors"].as_array().unwrap();
    assert_eq!(n1.len(), 1, "depth 1 must only include hop-1: {n1:?}");
    assert_eq!(n1[0]["node"], format!("decision:{d2}"));
    assert_eq!(n1[0]["hop"], 1);
    assert_eq!(n1[0]["summary"], "Token verifier middleware timeout budget");

    // Depth 2: hop-1 enriched + hop-2 bare ref (with `via`, without enrichment), no hop-3.
    let b2 = run_json(engrams(&db).args(["brief", &target, "--depth", "2"]));
    assert_eq!(b2["depth"], 2);
    let n2 = b2["neighbors"].as_array().unwrap();
    assert_eq!(n2.len(), 2, "depth 2 must include hop-1 and hop-2: {n2:?}");
    assert_eq!(n2[0]["node"], format!("decision:{d2}"));
    assert_eq!(n2[0]["hop"], 1);
    assert_eq!(n2[0]["summary"], "Token verifier middleware timeout budget");

    let hop2 = &n2[1];
    assert_eq!(hop2["hop"], 2);
    assert_eq!(hop2["node"], format!("system_pattern:{p1}"));
    assert_eq!(hop2["kind"], "system_pattern");
    assert_eq!(hop2["id"], p1.to_string());
    assert_eq!(hop2["rel"], "implements");
    assert_eq!(hop2["direction"], "outgoing");
    assert_eq!(hop2["via"], format!("decision:{d2}"));
    assert!(
        hop2.get("name").is_none() && hop2.get("description").is_none(),
        "hop-2 entry must stay a bare node ref without enrichment: {hop2}"
    );

    // Depth 3: adds hop-3 bare ref via system_pattern:p1, never re-emitting root or earlier hops.
    let b3 = run_json(engrams(&db).args(["brief", &target, "--depth", "3"]));
    assert_eq!(b3["depth"], 3);
    let n3 = b3["neighbors"].as_array().unwrap();
    assert_eq!(
        n3.len(),
        3,
        "depth 3 must include hops 1..=3 once each: {n3:?}"
    );
    let hop3 = &n3[2];
    assert_eq!(hop3["hop"], 3);
    assert_eq!(hop3["node"], format!("progress_entry:{prog1}"));
    assert_eq!(hop3["kind"], "progress_entry");
    assert_eq!(hop3["via"], format!("system_pattern:{p1}"));
    assert!(
        hop3.get("description").is_none(),
        "hop-3 entry must stay a bare node ref: {hop3}"
    );
}

#[test]
fn query_miss_guidance_sums_shared_tags_without_duplicates_and_reuses_schemas() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("context.db");

    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Alpha storage layout",
        "--tags",
        "shared-tag,dec-only",
    ]));
    run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Beta indexing strategy",
        "--tags",
        "shared-tag",
    ]));

    run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "pat-one",
        "--description",
        "First pattern",
        "--tags",
        "shared-tag,pat-only",
    ]));
    run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "pat-two",
        "--description",
        "Second pattern",
        "--tags",
        "shared-tag",
    ]));
    run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "pat-three",
        "--description",
        "Third pattern",
        "--tags",
        "pat-only",
    ]));

    // Seed an active schema whose centroid matches `zzzunmatchedtoken` while FTS has 0 hits.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, status, centroid_json, created_at, updated_at, kind) \
             VALUES ('s-uuid-1', 'zero-hit-pack', 'Fires when querying unmatched token: guide agent', \
             'active', '{\"tags\":{\"zzzunmatchedtoken\":3},\"anchors\":{}}', \
             '2026-11-12T00:00:00Z', '2026-11-12T00:00:00Z', 'schema')",
            [],
        )
        .unwrap();
    }

    let miss = run_json(engrams(&db).args(["query", "zzzunmatchedtoken", "--full"]));
    assert_eq!(miss["results"], json!([]));

    let top_tags = miss["miss_guidance"]["top_tags"].as_array().unwrap();
    let mut seen_tags = HashSet::new();
    for entry in top_tags {
        let tag = entry["tag"].as_str().unwrap();
        assert!(
            seen_tags.insert(tag.to_string()),
            "duplicate tag '{tag}' in miss_guidance.top_tags: {top_tags:?}"
        );
    }

    assert_eq!(
        top_tags[0],
        json!({"tag": "shared-tag", "count": 4}),
        "shared-tag must sum 2 decision hits + 2 pattern hits: {top_tags:?}"
    );
    assert_eq!(top_tags[1], json!({"tag": "pat-only", "count": 2}));
    assert_eq!(top_tags[2], json!({"tag": "dec-only", "count": 1}));

    // Verify centroid schema match surfaces in both schema_matches and miss_guidance.schema_centroids.
    let schema_matches = miss["schema_matches"].as_array().unwrap();
    assert_eq!(schema_matches.len(), 1);
    assert_eq!(schema_matches[0]["name"], "zero-hit-pack");
    assert_eq!(
        miss["miss_guidance"]["schema_centroids"],
        miss["schema_matches"]
    );
}

#[test]
fn prime_transitive_supersedes_enrichment_and_graph_summary_cache_invalidation() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("context.db");

    // 3-step supersedes chain: d3 -> d2 -> d1, plus independent active d4.
    let d1 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Generation 1 legacy transport",
        "--importance",
        "9",
    ]))["id"]
        .as_i64()
        .unwrap();
    let d2 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Generation 2 transitional transport",
        "--supersedes",
        &d1.to_string(),
    ]))["id"]
        .as_i64()
        .unwrap();
    let d3 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Generation 3 streaming transport",
        "--supersedes",
        &d2.to_string(),
    ]))["id"]
        .as_i64()
        .unwrap();
    let d4 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Active retrieval optimization contract",
        "--anchor",
        "src/ops/prime.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    run_json(engrams(&db).args([
        "pr",
        "add",
        "--type",
        "decision",
        "--id",
        &d4.to_string(),
        "--pr",
        "https://github.com/org/engrams/pull/101",
    ]));

    let pat_id = run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "enrich-by-move",
        "--description",
        "Consume lookup maps via remove()",
        "--check-kind",
        "regex",
        "--check",
        "\\.get\\(&.*\\)\\.cloned\\(\\)",
        "--severity",
        "error",
        "--anchor",
        "src/ops/prime.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    run_json(engrams(&db).args([
        "pr",
        "add",
        "--type",
        "system-pattern",
        "--id",
        &pat_id.to_string(),
        "--pr",
        "https://github.com/org/engrams/pull/102",
    ]));

    // Populate graph_meta.summary_json via rebuild.
    run_json(engrams(&db).args(["graph", "rebuild", "--no-git"]));

    let prime1 = run_json(engrams(&db).arg("prime"));
    let decs = prime1["decisions"].as_array().unwrap();
    let ids: Vec<i64> = decs.iter().map(|d| d["id"].as_i64().unwrap()).collect();
    assert_eq!(
        ids.len(),
        4,
        "all 4 decisions (2 active + 2 demoted) present"
    );

    let pos = |target: i64| ids.iter().position(|&x| x == target).unwrap();
    assert!(
        pos(d3) < pos(d2) && pos(d3) < pos(d1),
        "active d3 must precede demoted chain: {ids:?}"
    );
    assert!(
        pos(d4) < pos(d2) && pos(d4) < pos(d1),
        "active d4 must precede demoted chain: {ids:?}"
    );

    let row_d2 = decs.iter().find(|d| d["id"] == d2).unwrap();
    assert_eq!(row_d2["status"], "superseded");
    assert_eq!(row_d2["superseded_by"], d3);

    let row_d1 = decs.iter().find(|d| d["id"] == d1).unwrap();
    assert_eq!(row_d1["status"], "superseded");
    assert_eq!(
        row_d1["superseded_by"], d2,
        "2-hop superseded d1 must record its direct superseder d2"
    );

    let row_d4 = decs.iter().find(|d| d["id"] == d4).unwrap();
    assert_eq!(row_d4["anchors"], json!(["src/ops/prime.rs"]));
    assert_eq!(
        row_d4["pr_urls"],
        json!(["https://github.com/org/engrams/pull/101"])
    );

    let pats = prime1["patterns"].as_array().unwrap();
    assert_eq!(pats.len(), 1);
    assert_eq!(pats[0]["anchors"], json!(["src/ops/prime.rs"]));
    assert_eq!(
        pats[0]["pr_urls"],
        json!(["https://github.com/org/engrams/pull/102"])
    );
    assert!(pats[0]["effective_confidence"].as_f64().unwrap() > 0.9);

    let nodes_before = prime1["graph"]["nodes"].as_i64().unwrap();
    let edges_before = prime1["graph"]["edges"].as_i64().unwrap();
    assert!(nodes_before >= 5);
    assert!(edges_before >= 4);

    // Mutate the graph after rebuild (even within the same second!) and verify prime invalidates stale summary_json.
    let d5 = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Post-rebuild decision invalidating cached summary",
    ]))["id"]
        .as_i64()
        .unwrap();
    run_json(engrams(&db).args([
        "link",
        "add",
        "--source-type",
        "decision",
        "--source-id",
        &d5.to_string(),
        "--target-type",
        "decision",
        "--target-id",
        &d4.to_string(),
        "--rel",
        "depends_on",
    ]));

    let prime2 = run_json(engrams(&db).arg("prime"));
    assert!(
        prime2["graph"]["nodes"].as_i64().unwrap() > nodes_before,
        "stale summary_json must fall back to live graph summary: before={nodes_before}, after={}",
        prime2["graph"]["nodes"]
    );
    assert!(
        prime2["graph"]["edges"].as_i64().unwrap() > edges_before,
        "stale summary_json must reflect new edge count: before={edges_before}, after={}",
        prime2["graph"]["edges"]
    );
}

#[test]
fn advise_surfaces_pattern_and_decision_constraints_without_duplicate_reads() {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("context.db");

    let pat_id = run_json(engrams(&db).args([
        "pattern",
        "log",
        "--name",
        "borrowed-sql-params",
        "--description",
        "Borrow dynamic SQL parameters via Vec<&dyn ToSql>",
        "--tags",
        "perf,sql",
        "--check-kind",
        "regex",
        "--check",
        "Vec<Box<dyn.*ToSql>>",
        "--severity",
        "error",
        "--anchor",
        "src/ops/advise.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    let dec_id = run_json(engrams(&db).args([
        "decision",
        "log",
        "--summary",
        "Advise keeps output constraints-only",
        "--rationale",
        "Compact pre-edit payload",
        "--anchor",
        "src/ops/advise.rs",
    ]))["id"]
        .as_i64()
        .unwrap();

    let out = run_json(engrams(&db).args(["advise", "src/ops/advise.rs"]));
    let constraints = out["constraints"].as_array().unwrap();
    assert_eq!(constraints.len(), 2);

    assert_eq!(constraints[0]["type"], "pattern");
    assert_eq!(constraints[0]["id"], pat_id);
    assert_eq!(constraints[0]["tags"], json!(["perf", "sql"]));

    assert_eq!(constraints[1]["type"], "decision");
    assert_eq!(constraints[1]["id"], dec_id);
    assert_eq!(
        constraints[1]["summary"],
        "Advise keeps output constraints-only"
    );
}
