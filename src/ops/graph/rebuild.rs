//! Derived-edge sources and graph rebuild/ingest/touch.
//!
//! Derived edges live in `context_links` tagged `origin='derived'` with the
//! producing source name in `source`. A partial unique index
//! (`ix_links_derived_uniq`) makes writes idempotent via `INSERT OR IGNORE`.
//! `rebuild` is the source of truth for exact weights; `touch_item` keeps the
//! graph warm incrementally on writes.

use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::path::Path;

use crate::models::{FxHashMap, FxHashSet};
use crate::ops::git;

use super::code;
use super::rel;

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub struct DerivedEdge {
    pub src_type: Cow<'static, str>,
    pub src_id: String,
    pub tgt_type: Cow<'static, str>,
    pub tgt_id: String,
    pub rel: Cow<'static, str>,
    pub weight: f64,
}

pub trait EdgeSource {
    fn name(&self) -> &'static str; // stored in context_links.source
    fn emit(&self, conn: &Connection) -> Result<Vec<DerivedEdge>>;
}

const INSERT_DERIVED: &str = "INSERT OR IGNORE INTO context_links \
     (source_item_type, source_item_id, target_item_type, target_item_id, \
     relationship_type, description, timestamp, origin, source, weight) \
     VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 'derived', ?7, ?8)";

fn insert_edges(conn: &Connection, source: &str, edges: &[DerivedEdge], ts: &str) -> Result<()> {
    if edges.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(INSERT_DERIVED)?;
    for e in edges {
        stmt.execute(params![
            e.src_type.as_ref(),
            e.src_id,
            e.tgt_type.as_ref(),
            e.tgt_id,
            e.rel.as_ref(),
            ts,
            source,
            e.weight
        ])?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// AnchorSource: item_anchors rows → anchored_to edges to code file nodes
// ---------------------------------------------------------------------------

pub struct AnchorSource<'a> {
    pub root: Option<&'a Path>,
}

impl EdgeSource for AnchorSource<'_> {
    fn name(&self) -> &'static str {
        "anchor"
    }

    fn emit(&self, conn: &Connection) -> Result<Vec<DerivedEdge>> {
        let ts = now();
        let mut stmt =
            conn.prepare("SELECT item_type, item_id, path FROM item_anchors ORDER BY id ASC")?;
        let rows: Vec<(String, i64, String)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);

        let mut file_ids: FxHashMap<String, i64> = FxHashMap::default();
        let mut edges = Vec::with_capacity(rows.len());
        for (item_type, item_id, path) in rows {
            let fid = if let Some(&cached) = file_ids.get(path.as_str()) {
                cached
            } else {
                let id = code::upsert_file(conn, &path, &ts, self.root)?;
                file_ids.insert(path, id);
                id
            };
            edges.push(DerivedEdge {
                src_type: Cow::Owned(item_type),
                src_id: item_id.to_string(),
                tgt_type: Cow::Borrowed("code"),
                tgt_id: fid.to_string(),
                rel: Cow::Borrowed("anchored_to"),
                weight: 1.0,
            });
        }
        Ok(edges)
    }
}

// ---------------------------------------------------------------------------
// CoAnchorSource: shared anchors / tag overlap → relates_to between items
// ---------------------------------------------------------------------------

struct KnowledgeItem {
    kind: &'static str,
    id: i64,
    anchors: FxHashSet<String>,
    tags: FxHashSet<String>,
}

fn load_knowledge_items(conn: &Connection) -> Result<Vec<KnowledgeItem>> {
    let mut items: Vec<KnowledgeItem> = Vec::new();
    for (kind, table) in [
        ("decision", "decisions"),
        ("system_pattern", "system_patterns"),
    ] {
        let mut stmt = conn.prepare(&format!("SELECT id, tags FROM {}", table))?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for r in rows {
            let (id, tags) = r?;
            items.push(KnowledgeItem {
                kind,
                id,
                anchors: FxHashSet::default(),
                tags: crate::models::parse_tags(tags.as_deref())
                    .into_iter()
                    .collect(),
            });
        }
    }
    let mut idx: FxHashMap<(&str, i64), usize> =
        FxHashMap::with_capacity_and_hasher(items.len(), Default::default());
    for (i, item) in items.iter().enumerate() {
        idx.insert((item.kind, item.id), i);
    }
    let mut stmt =
        conn.prepare("SELECT item_type, item_id, path FROM item_anchors ORDER BY id ASC")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let item_type = row.get_ref(0)?.as_str()?;
        let item_id: i64 = row.get(1)?;
        if let Some(&i) = idx.get(&(item_type, item_id)) {
            let path: String = row.get(2)?;
            items[i].anchors.insert(path);
        }
    }
    Ok(items)
}

/// One symmetric `relates_to` edge per qualifying pair, in canonical order
/// (smaller `(type, id)` is the source) so the derived unique index never
/// sees the same pair twice.
fn coanchor_edges(a: &KnowledgeItem, b: &KnowledgeItem) -> Option<DerivedEdge> {
    let shared_anchors = a.anchors.intersection(&b.anchors).count();
    let shared_tags = a.tags.intersection(&b.tags).count();
    if shared_anchors < 1 && shared_tags < 2 {
        return None;
    }
    let weight = (shared_anchors + shared_tags) as f64;
    let (first, second) = if (a.kind, a.id) <= (b.kind, b.id) {
        (a, b)
    } else {
        (b, a)
    };
    Some(DerivedEdge {
        src_type: Cow::Borrowed(first.kind),
        src_id: first.id.to_string(),
        tgt_type: Cow::Borrowed(second.kind),
        tgt_id: second.id.to_string(),
        rel: Cow::Borrowed("relates_to"),
        weight,
    })
}

pub struct CoAnchorSource;

impl EdgeSource for CoAnchorSource {
    fn name(&self) -> &'static str {
        "co_anchor"
    }

    fn emit(&self, conn: &Connection) -> Result<Vec<DerivedEdge>> {
        let items = load_knowledge_items(conn)?;
        let mut by_anchor: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
        let mut by_tag: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
        for (idx, item) in items.iter().enumerate() {
            for anchor in &item.anchors {
                by_anchor.entry(anchor.as_str()).or_default().push(idx);
            }
            for tag in &item.tags {
                by_tag.entry(tag.as_str()).or_default().push(idx);
            }
        }

        let mut candidates: FxHashSet<(usize, usize)> = FxHashSet::default();
        for postings in by_anchor.values().chain(by_tag.values()) {
            for a in 0..postings.len() {
                let ia = postings[a];
                for &ib in &postings[(a + 1)..] {
                    let (lo, hi) = if ia < ib { (ia, ib) } else { (ib, ia) };
                    if lo != hi {
                        candidates.insert((lo, hi));
                    }
                }
            }
        }

        let mut ordered: Vec<(usize, usize)> = candidates.into_iter().collect();
        ordered.sort_unstable();

        let mut edges = Vec::new();
        for (i, j) in ordered {
            if let Some(e) = coanchor_edges(&items[i], &items[j]) {
                edges.push(e);
            }
        }
        Ok(edges)
    }
}

// ---------------------------------------------------------------------------
// CoChangeSource: git co-change → co_changes edges between code file nodes
// ---------------------------------------------------------------------------

pub struct CoChangeSource<'a> {
    pub root: &'a Path,
    pub since: Option<String>,
    pub max_commits: usize,
    pub min_cochange: i64,
}

impl EdgeSource for CoChangeSource<'_> {
    fn name(&self) -> &'static str {
        "cochange"
    }

    fn emit(&self, conn: &Connection) -> Result<Vec<DerivedEdge>> {
        let groups = git::commit_file_groups(self.root, self.since.as_deref(), self.max_commits)?;
        let toplevel = git::toplevel(self.root).unwrap_or_default();
        let ts = now();
        let mut file_ids: FxHashMap<String, Option<i64>> = FxHashMap::default();
        let mut pair_counts: FxHashMap<(i64, i64), i64> = FxHashMap::default();
        let mut ids: Vec<i64> = Vec::new();
        let mut seen: FxHashSet<&str> = FxHashSet::default();

        for group in &groups {
            ids.clear();
            seen.clear();
            for path in group {
                if !seen.insert(path.as_str()) {
                    continue;
                }
                let fid_opt = if let Some(&cached) = file_ids.get(path.as_str()) {
                    cached
                } else {
                    // Vendored / generated / tool-internal files and deleted paths
                    // never materialize as code nodes; cache `None` so hot history
                    // paths skip repeat filesystem checks and upserts.
                    let computed = if code::is_generated(path)
                        || (!toplevel.is_empty()
                            && !std::path::Path::new(&toplevel).join(path).exists())
                    {
                        None
                    } else {
                        Some(code::upsert_file(conn, path, &ts, Some(self.root))?)
                    };
                    file_ids.insert(path.clone(), computed);
                    computed
                };
                if let Some(fid) = fid_opt {
                    ids.push(fid);
                }
            }
            ids.sort_unstable();
            ids.dedup();
            for i in 0..ids.len() {
                for j in (i + 1)..ids.len() {
                    *pair_counts.entry((ids[i], ids[j])).or_insert(0) += 1;
                }
            }
        }

        let mut pairs: Vec<((i64, i64), i64)> = pair_counts.into_iter().collect();
        pairs.sort_unstable();
        let edges = pairs
            .into_iter()
            .filter(|(_, count)| *count >= self.min_cochange)
            .map(|((a, b), count)| DerivedEdge {
                src_type: Cow::Borrowed("code"),
                src_id: a.to_string(),
                tgt_type: Cow::Borrowed("code"),
                tgt_id: b.to_string(),
                rel: Cow::Borrowed("co_changes"),
                weight: count as f64,
            })
            .collect();
        if let Some(sha) = git::head_sha(self.root) {
            conn.execute(
                "INSERT INTO graph_meta (id, last_ingest_sha) VALUES (1, ?1) \
                 ON CONFLICT(id) DO UPDATE SET last_ingest_sha = excluded.last_ingest_sha",
                params![sha],
            )?;
        }
        Ok(edges)
    }
}

// ---------------------------------------------------------------------------
// InverseEdgeSource: manual canonical edges → derived inverse-direction edges
// ---------------------------------------------------------------------------

/// Build the derived inverse edge for a manual edge, if its relationship is
/// canonical and declares an inverse. Unknown (free-form) rels and
/// inverse-less canonical rels (e.g. symmetric `relates_to`) emit nothing.
fn inverse_edge(
    src_type: &str,
    src_id: &str,
    tgt_type: &str,
    tgt_id: &str,
    rel_name: &str,
    weight: f64,
) -> Option<DerivedEdge> {
    let spec = rel::lookup(rel_name)?;
    let inverse = spec.inverse?;
    Some(DerivedEdge {
        src_type: Cow::Owned(tgt_type.to_string()),
        src_id: tgt_id.to_string(),
        tgt_type: Cow::Owned(src_type.to_string()),
        tgt_id: src_id.to_string(),
        rel: Cow::Borrowed(inverse),
        weight,
    })
}

pub struct InverseEdgeSource;

impl EdgeSource for InverseEdgeSource {
    fn name(&self) -> &'static str {
        "inverse"
    }

    fn emit(&self, conn: &Connection) -> Result<Vec<DerivedEdge>> {
        let mut stmt = conn.prepare(
            "SELECT source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, weight \
             FROM context_links WHERE origin = 'manual' ORDER BY id ASC",
        )?;
        let mut edges = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let src_type = row.get_ref(0)?.as_str()?;
            let src_id = row.get_ref(1)?.as_str()?;
            let tgt_type = row.get_ref(2)?.as_str()?;
            let tgt_id = row.get_ref(3)?.as_str()?;
            let rel_name = row.get_ref(4)?.as_str()?;
            let weight: f64 = row.get(5)?;
            if let Some(e) = inverse_edge(src_type, src_id, tgt_type, tgt_id, rel_name, weight) {
                edges.push(e);
            }
        }
        Ok(edges)
    }
}

// ---------------------------------------------------------------------------
// rebuild / ingest / touch_item
// ---------------------------------------------------------------------------

pub struct RebuildOpts {
    pub no_git: bool,
    pub min_cochange: i64,
    pub max_commits: i64,
}

fn run_source<S: EdgeSource>(
    conn: &Connection,
    source: S,
    ts: &str,
    edges_by_source: &mut serde_json::Map<String, Value>,
) -> Result<()> {
    let edges = source.emit(conn)?;
    let name = source.name();
    insert_edges(conn, name, &edges, ts)?;
    edges_by_source.insert(name.to_string(), json!(edges.len()));
    Ok(())
}

pub fn rebuild(conn: &mut Connection, opts: &RebuildOpts, root: Option<&Path>) -> Result<Value> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM context_links WHERE origin = 'derived'", [])?;

    let ts = now();
    let mut edges_by_source = serde_json::Map::new();
    run_source(&tx, AnchorSource { root }, &ts, &mut edges_by_source)?;
    run_source(&tx, CoAnchorSource, &ts, &mut edges_by_source)?;
    run_source(&tx, InverseEdgeSource, &ts, &mut edges_by_source)?;
    if !opts.no_git {
        if let Some(r) = root {
            run_source(
                &tx,
                CoChangeSource {
                    root: r,
                    since: None,
                    max_commits: opts.max_commits.max(0) as usize,
                    min_cochange: opts.min_cochange,
                },
                &ts,
                &mut edges_by_source,
            )?;
        }
    }

    // Prune code nodes that no derived/manual edge references anymore
    // (e.g. vendored files ingested before filtering existed). Rebuild is
    // the source of truth; ingest stays cumulative and never prunes.
    let pruned = tx.execute(
        "DELETE FROM code_nodes WHERE id NOT IN ( \
            SELECT CAST(source_item_id AS INTEGER) FROM context_links WHERE source_item_type = 'code' \
            UNION \
            SELECT CAST(target_item_id AS INTEGER) FROM context_links WHERE target_item_type = 'code' \
        )",
        [],
    )?;

    let summary = crate::ops::graph::model::summary(&tx)?;
    // Stamp `last_rebuild_at` after all sources finish (including `CoChangeSource`
    // git log + `code::upsert_file`) so crossing a 1-second wall-clock boundary
    // during rebuild never leaves `code_nodes.last_seen > last_rebuild_at`.
    let rebuild_finished_at = now().max(ts);
    tx.execute(
        "INSERT INTO graph_meta (id, last_rebuild_at, summary_json) VALUES (1, ?1, ?2) \
         ON CONFLICT(id) DO UPDATE SET last_rebuild_at = excluded.last_rebuild_at, \
         summary_json = excluded.summary_json",
        params![rebuild_finished_at, summary.to_string()],
    )?;
    tx.commit()?;

    let mut out = json!({
        "rebuilt": true,
        "edges_by_source": Value::Object(edges_by_source),
        "code_nodes_pruned": pruned,
    });
    if root.is_none() {
        out["cochange_skipped"] = json!("no workspace");
    }
    Ok(out)
}

pub fn ingest(
    conn: &mut Connection,
    since: Option<String>,
    max_commits: i64,
    min_cochange: i64,
    root: Option<&Path>,
) -> Result<Value> {
    let Some(root) = root else {
        return Ok(json!({
            "ingested": false,
            "reason": "no workspace named",
            "edges_by_source": { "cochange": 0 },
        }));
    };
    let since = match since {
        Some(s) => Some(s),
        None => conn
            .query_row(
                "SELECT last_ingest_sha FROM graph_meta WHERE id = 1",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten(),
    };

    // Guard: no-op when there is nothing new to ingest. Without this,
    // delete-then-window would wipe full-history co_changes edges whenever
    // the window is empty (e.g. right after `rebuild`, or off-repo).
    let head = git::head_sha(root);
    match (&since, &head) {
        (Some(s), Some(h)) if s == h => {
            return Ok(json!({
                "ingested": false,
                "reason": "no new commits since last ingest",
                "edges_by_source": { "cochange": 0 },
            }));
        }
        (_, None) => {
            return Ok(json!({
                "ingested": false,
                "reason": "not a git repository",
                "edges_by_source": { "cochange": 0 },
            }));
        }
        _ => {}
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM context_links WHERE origin = 'derived' AND source = 'cochange'",
        [],
    )?;
    let source = CoChangeSource {
        root,
        since,
        max_commits: max_commits.max(0) as usize,
        min_cochange,
    };
    let edges = source.emit(&tx)?;
    let count = edges.len();
    let ts = now();
    insert_edges(&tx, source.name(), &edges, &ts)?;
    tx.commit()?;

    Ok(json!({
        "ingested": true,
        "edges_by_source": { "cochange": count },
    }))
}

/// Incremental refresh for a single item after a write: ensures code nodes
/// plus `anchored_to` edges for its anchors, materializes inverse edges for
/// manual links touching it, and recomputes its `relates_to` edges against
/// all other knowledge items. Idempotent (`INSERT OR IGNORE`), never deletes
/// — `rebuild` remains the source of truth for exact weights.
pub fn touch_item(conn: &Connection, item_type: &str, id: i64, root: Option<&Path>) -> Result<()> {
    let ts = now();
    let id_str = id.to_string();
    let anchors = crate::ops::anchor::anchors_for(conn, item_type, id)?;
    for path in &anchors {
        let fid = code::upsert_file(conn, path, &ts, root)?;
        let mut insert_derived = conn.prepare_cached(INSERT_DERIVED)?;
        insert_derived.execute(params![
            item_type,
            id_str,
            "code",
            fid.to_string(),
            "anchored_to",
            ts,
            "anchor",
            1.0
        ])?;
    }

    // Manual edges touching this item get their canonical inverses
    // materialized, mirroring InverseEdgeSource at rebuild time. Applies to
    // every item type, like the anchor pass above.
    let mut stmt = conn.prepare(
        "SELECT source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, weight \
         FROM context_links \
         WHERE origin = 'manual' \
           AND ((source_item_type = ?1 AND source_item_id = ?2) \
                OR (target_item_type = ?1 AND target_item_id = ?2)) \
         ORDER BY id ASC",
    )?;
    let manual: Vec<(String, String, String, String, String, f64)> = stmt
        .query_map(params![item_type, id_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, f64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);
    if !manual.is_empty() {
        let mut insert_derived = conn.prepare_cached(INSERT_DERIVED)?;
        for (src_type, src_id, tgt_type, tgt_id, rel_name, weight) in &manual {
            if let Some(e) = inverse_edge(src_type, src_id, tgt_type, tgt_id, rel_name, *weight) {
                insert_derived.execute(params![
                    e.src_type.as_ref(),
                    e.src_id,
                    e.tgt_type.as_ref(),
                    e.tgt_id,
                    e.rel.as_ref(),
                    ts,
                    "inverse",
                    e.weight
                ])?;
            }
        }
    }

    if item_type != "decision" && item_type != "system_pattern" {
        return Ok(());
    }
    let my_anchors: FxHashSet<String> = anchors.into_iter().collect();
    let my_tags: FxHashSet<String> = {
        let table = if item_type == "decision" {
            "decisions"
        } else {
            "system_patterns"
        };
        let raw: Option<String> = conn
            .query_row(
                &format!("SELECT tags FROM {} WHERE id = ?", table),
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        crate::models::parse_tags(raw.as_deref())
            .into_iter()
            .collect()
    };
    let kind: &'static str = if item_type == "decision" {
        "decision"
    } else {
        "system_pattern"
    };
    let me = KnowledgeItem {
        kind,
        id,
        anchors: my_anchors,
        tags: my_tags,
    };
    let others = load_knowledge_items(conn)?;
    let mut insert_derived = conn.prepare_cached(INSERT_DERIVED)?;
    for other in others {
        if other.kind == item_type && other.id == id {
            continue;
        }
        if let Some(e) = coanchor_edges(&me, &other) {
            insert_derived.execute(params![
                e.src_type.as_ref(),
                e.src_id,
                e.tgt_type.as_ref(),
                e.tgt_id,
                e.rel.as_ref(),
                ts,
                "co_anchor",
                e.weight
            ])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::TempDir::new().unwrap();
        let conn = crate::db::open(&dir.path().join("context.db")).unwrap();
        (dir, conn)
    }

    fn add_decision(conn: &Connection, summary: &str) -> i64 {
        conn.execute(
            "INSERT INTO decisions (uuid, timestamp, summary) VALUES (?1, ?2, ?3)",
            params![format!("uuid-{}", summary), now(), summary],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn add_manual_link(
        conn: &Connection,
        src_type: &str,
        src_id: i64,
        tgt_type: &str,
        tgt_id: i64,
        rel_name: &str,
        weight: f64,
    ) {
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, weight) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                src_type,
                src_id.to_string(),
                tgt_type,
                tgt_id.to_string(),
                rel_name,
                now(),
                weight
            ],
        )
        .unwrap();
    }

    fn derived_inverse_edges(
        conn: &Connection,
    ) -> Vec<(String, String, String, String, String, f64)> {
        let mut stmt = conn
            .prepare(
                "SELECT source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, weight \
                 FROM context_links WHERE origin = 'derived' AND source = 'inverse' ORDER BY id ASC",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, f64>(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    fn rebuild_no_git(conn: &mut Connection) -> Value {
        rebuild(
            conn,
            &RebuildOpts {
                no_git: true,
                min_cochange: 2,
                max_commits: 500,
            },
            None,
        )
        .unwrap()
    }

    #[test]
    fn inverse_edges_emitted_with_reverse_direction_rel_and_weight() {
        let (_dir, mut conn) = scratch_db();
        let older = add_decision(&conn, "older");
        let newer = add_decision(&conn, "newer");
        add_manual_link(
            &conn,
            "decision",
            newer,
            "decision",
            older,
            "supersedes",
            2.5,
        );
        add_manual_link(
            &conn,
            "decision",
            newer,
            "decision",
            older,
            "depends_on",
            1.0,
        );

        let result = rebuild_no_git(&mut conn);
        assert_eq!(result["edges_by_source"]["inverse"], json!(2));

        let edges = derived_inverse_edges(&conn);
        assert_eq!(edges.len(), 2);
        assert!(edges.contains(&(
            "decision".to_string(),
            older.to_string(),
            "decision".to_string(),
            newer.to_string(),
            "superseded_by".to_string(),
            2.5,
        )));
        assert!(edges.contains(&(
            "decision".to_string(),
            older.to_string(),
            "decision".to_string(),
            newer.to_string(),
            "depended_on_by".to_string(),
            1.0,
        )));
    }

    #[test]
    fn inverse_edges_skip_symmetric_canonical_and_free_form_rels() {
        let (_dir, mut conn) = scratch_db();
        let a = add_decision(&conn, "a");
        let b = add_decision(&conn, "b");
        // relates_to / conflicts_with: canonical but symmetric, no inverse
        add_manual_link(&conn, "decision", a, "decision", b, "relates_to", 1.0);
        add_manual_link(&conn, "decision", a, "decision", b, "conflicts_with", 1.0);
        // free-form passthrough rels are unknown to the canonical table
        add_manual_link(&conn, "decision", a, "decision", b, "blocks", 1.0);

        let result = rebuild_no_git(&mut conn);
        assert_eq!(result["edges_by_source"]["inverse"], json!(0));
        assert!(derived_inverse_edges(&conn).is_empty());
    }

    #[test]
    fn inverse_edge_source_ignores_derived_edges() {
        let (_dir, mut conn) = scratch_db();
        let a = add_decision(&conn, "a");
        let b = add_decision(&conn, "b");
        add_manual_link(&conn, "decision", a, "decision", b, "supersedes", 1.0);
        // A derived supersedes edge must not spawn a derived inverse.
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, timestamp, origin, source, weight) \
             VALUES ('decision', ?1, 'decision', ?2, 'supersedes', ?3, 'derived', 'co_anchor', 1.0)",
            params![b.to_string(), a.to_string(), now()],
        )
        .unwrap();

        rebuild_no_git(&mut conn);
        let edges = derived_inverse_edges(&conn);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].4, "superseded_by");
    }

    #[test]
    fn rebuild_is_idempotent_for_inverse_edges() {
        let (_dir, mut conn) = scratch_db();
        let a = add_decision(&conn, "a");
        let b = add_decision(&conn, "b");
        add_manual_link(&conn, "decision", a, "decision", b, "supersedes", 1.0);

        rebuild_no_git(&mut conn);
        rebuild_no_git(&mut conn);
        assert_eq!(derived_inverse_edges(&conn).len(), 1);
    }

    #[test]
    fn touch_item_materializes_inverse_edges_idempotently() {
        let (_dir, conn) = scratch_db();
        let a = add_decision(&conn, "a");
        let b = add_decision(&conn, "b");
        add_manual_link(&conn, "decision", a, "decision", b, "supersedes", 1.0);

        touch_item(&conn, "decision", b, None).unwrap();
        let edges = derived_inverse_edges(&conn);
        assert_eq!(edges.len(), 1);
        assert_eq!(
            edges[0],
            (
                "decision".to_string(),
                b.to_string(),
                "decision".to_string(),
                a.to_string(),
                "superseded_by".to_string(),
                1.0,
            )
        );

        // Touching either endpoint again must not duplicate the edge.
        touch_item(&conn, "decision", a, None).unwrap();
        touch_item(&conn, "decision", b, None).unwrap();
        assert_eq!(derived_inverse_edges(&conn).len(), 1);
    }
}
