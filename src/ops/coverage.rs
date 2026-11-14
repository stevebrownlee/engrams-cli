//! `engrams coverage <paths>` — anchored-knowledge coverage for a file set.
//!
//! Answers "what fraction of these files have live anchored knowledge, and how
//! far is the nearest decision/pattern from each?" in one call — the per-area
//! complement to `doctor`'s global dead-anchor audit.
//!
//! - live anchor: `item_anchors` row whose item is still active/non-archived
//! - dead anchor: anchor row whose path no longer exists on disk (moves/renames
//!   leave these behind; they silently stop producing graph edges)
//! - hop distance: BFS over `context_links` from the file's code node to the
//!   nearest decision/pattern

use std::collections::hash_map::Entry;
use std::collections::VecDeque;
use std::path::Path;

use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::models::{FxHashMap, FxHashSet};
use crate::ops::graph::model::{NodeKey, NodeKind};

pub fn handle(
    conn: &Connection,
    paths: Vec<String>,
    diff: Option<String>,
    root: Option<&Path>,
) -> Result<Value> {
    let (files, changed_only) = if let Some(base) = &diff {
        let r = root.ok_or_else(|| {
            anyhow::anyhow!(
                "coverage --diff needs a workspace: pass --workspace <dir> or keep the database at <dir>/engrams/context.db"
            )
        })?;
        (diff_files(r, base)?, true)
    } else if let Some(r) = root {
        (walk_files(r, &paths)?, false)
    } else {
        (FxHashSet::default(), false)
    };

    // Live-anchor map for the area: path → (type, id).
    let mut stmt =
        conn.prepare("SELECT item_type, item_id, path FROM item_anchors ORDER BY id ASC")?;
    let anchor_rows: Vec<(String, i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .filter_map(|r| r.ok())
        .collect();

    let mut anchored_files: FxHashSet<String> = FxHashSet::default();
    let mut dead_anchors: Vec<Value> = Vec::new();
    let live_by_type = live_ids(conn, &anchor_rows)?;

    for (ty, id, path) in &anchor_rows {
        if live_by_type.contains(&(ty.as_str(), *id)) {
            anchored_files.insert(path.clone());
        }
        if let Some(r) = root {
            let in_area = if changed_only {
                files.contains(path)
            } else {
                path_in_scope(path, &paths)
            };
            if in_area && !r.join(path).exists() {
                dead_anchors.push(json!({
                    "path": path,
                    "item_type": ty,
                    "item_id": id,
                }));
            }
        }
    }

    // Hop distance: single multi-source O(V + E) BFS from all decision/pattern
    // nodes across the undirected link graph, then O(1) lookup per file.
    let mut hops: Vec<f64> = Vec::new();
    if !files.is_empty() {
        let adjacency = load_adjacency(conn)?;
        let dist = compute_hop_distances(&adjacency);
        let code_id_by_path = code_node_ids(conn)?;
        for f in &files {
            if let Some(&code_id) = code_id_by_path.get(f) {
                if let Some(&d) = dist.get(&NodeKey::new_int(NodeKind::Code, code_id)) {
                    hops.push(d as f64);
                }
            }
        }
    }
    hops.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_hops = if hops.is_empty() {
        None
    } else {
        Some(hops[hops.len() / 2])
    };

    let anchored = files.iter().filter(|f| anchored_files.contains(*f)).count();
    let total = files.len();
    let mut out = serde_json::Map::new();
    out.insert("files".into(), json!(total));
    out.insert("anchored".into(), json!(anchored));
    out.insert(
        "anchored_pct".into(),
        json!(if total == 0 {
            None
        } else {
            Some(((anchored as f64 / total as f64) * 1000.0).round() / 1000.0)
        }),
    );
    out.insert("dead_anchors".into(), json!(dead_anchors));
    out.insert("median_hops".into(), json!(median_hops));
    if changed_only {
        let mut changed_list: Vec<String> = files.iter().cloned().collect();
        changed_list.sort();
        if total <= 50 {
            let unanchored_list: Vec<String> = changed_list
                .iter()
                .filter(|f| !anchored_files.contains(*f))
                .cloned()
                .collect();
            out.insert("unanchored_files".into(), json!(unanchored_list));
        }
        out.insert("changed_files".into(), json!(changed_list));
    }
    Ok(Value::Object(out))
}

#[inline]
fn path_in_scope(path: &str, scopes: &[String]) -> bool {
    if scopes.is_empty() {
        return true;
    }
    let norm = path.trim_start_matches("./").trim_end_matches('/');
    scopes.iter().any(|s| {
        let scope = s.trim_start_matches("./").trim_end_matches('/');
        scope.is_empty()
            || scope == "."
            || norm == scope
            || norm
                .strip_prefix(scope)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Live (active + non-archived) item ids per type, restricted to the anchored
/// set. One query per type, not one per anchor.
fn live_ids(
    conn: &Connection,
    anchor_rows: &[(String, i64, String)],
) -> Result<FxHashSet<(&'static str, i64)>> {
    let mut live = FxHashSet::default();
    let mut check = |conn: &Connection, table: &str, ty: &'static str| -> Result<()> {
        let ids: Vec<i64> = anchor_rows
            .iter()
            .filter(|(t, _, _)| t == ty)
            .map(|(_, i, _)| *i)
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let status_col = if table == "decisions" {
            " AND status = 'active'"
        } else {
            ""
        };
        let placeholders = crate::ops::sql_placeholders(ids.len());
        let sql = format!(
            "SELECT id FROM {} WHERE id IN ({}) AND archived = 0{}",
            table, placeholders, status_col
        );
        let mut stmt = conn.prepare(&sql)?;
        let p: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(rusqlite::params_from_iter(p), |r| r.get::<_, i64>(0))?;
        for r in rows {
            live.insert((ty, r?));
        }
        Ok(())
    };
    check(conn, "decisions", "decision")?;
    check(conn, "system_patterns", "system_pattern")?;
    Ok(live)
}

type Adjacency = FxHashMap<NodeKey, Vec<NodeKey>>;

/// Undirected adjacency over all `context_links` using compact `NodeKey`s.
fn load_adjacency(conn: &Connection) -> Result<Adjacency> {
    let mut stmt = conn.prepare(
        "SELECT source_item_type, source_item_id, target_item_type, target_item_id \
         FROM context_links",
    )?;
    let mut adj: Adjacency = FxHashMap::default();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let st = r.get_ref(0)?.as_str()?;
        let si = r.get_ref(1)?.as_str()?;
        let tt = r.get_ref(2)?.as_str()?;
        let ti = r.get_ref(3)?.as_str()?;
        let a = NodeKey::from_strs(st, si);
        let b = NodeKey::from_strs(tt, ti);
        adj.entry(a.clone()).or_default().push(b.clone());
        adj.entry(b).or_default().push(a);
    }
    Ok(adj)
}

fn code_node_ids(conn: &Connection) -> Result<FxHashMap<String, i64>> {
    let mut stmt =
        conn.prepare("SELECT path, id FROM code_nodes WHERE kind = 'file' AND symbol = ''")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    rows.collect::<std::result::Result<FxHashMap<_, _>, _>>()
        .map_err(Into::into)
}

/// Multi-source O(V + E) BFS distance from the set of `decision` and
/// `system_pattern` nodes across the undirected link graph.
fn compute_hop_distances(adj: &Adjacency) -> FxHashMap<NodeKey, u32> {
    let mut dist: FxHashMap<NodeKey, u32> =
        FxHashMap::with_capacity_and_hasher(adj.len(), Default::default());
    let mut frontier: VecDeque<(NodeKey, u32)> = VecDeque::new();
    for node in adj.keys() {
        if matches!(node.kind, NodeKind::Decision | NodeKind::SystemPattern) {
            dist.insert(node.clone(), 0);
            frontier.push_back((node.clone(), 0));
        }
    }
    while let Some((node, d)) = frontier.pop_front() {
        if let Some(neighbors) = adj.get(&node) {
            let next_d = d + 1;
            for nbr in neighbors {
                if let Entry::Vacant(slot) = dist.entry(nbr.clone()) {
                    slot.insert(next_d);
                    frontier.push_back((nbr.clone(), next_d));
                }
            }
        }
    }
    dist
}

/// Workspace-relative files under the given paths (existing `check` convention:
/// `ignore::WalkBuilder`, hidden dirs skipped, workspace-relative output).
fn walk_files(root: &Path, paths: &[String]) -> Result<FxHashSet<String>> {
    let mut files = FxHashSet::default();
    if paths.is_empty() {
        for result in ignore::WalkBuilder::new(root).build() {
            let Ok(entry) = result else { continue };
            if entry.file_type().is_some_and(|t| t.is_file()) {
                if let Ok(rel) = entry.path().strip_prefix(root) {
                    files.insert(rel.to_string_lossy().into_owned());
                }
            }
        }
        return Ok(files);
    }
    for p in paths {
        let abs = root.join(p);
        if abs.is_file() {
            files.insert(p.trim_start_matches("./").to_string());
        } else {
            for result in ignore::WalkBuilder::new(&abs).build() {
                let Ok(entry) = result else { continue };
                if entry.file_type().is_some_and(|t| t.is_file()) {
                    if let Ok(rel) = entry.path().strip_prefix(root) {
                        files.insert(rel.to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    Ok(files)
}

/// Paths changed between `<base>...HEAD` (or plain `<base>` when the
/// merge-base range is empty, e.g. a fresh branch).
fn diff_files(root: &Path, base: &str) -> Result<FxHashSet<String>> {
    let spec = format!("{}...HEAD", base);
    let mut out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--name-only", &spec])
        .output()?;
    if !out.status.success() {
        out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["diff", "--name-only", base])
            .output()?;
    }
    anyhow::ensure!(
        out.status.success(),
        "git diff failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}
