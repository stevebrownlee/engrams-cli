use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;

use crate::models::{kind_table, FxHashMap, FxHashSet};

fn endpoint_is_dangling(
    conn: &Connection,
    cache: &mut FxHashMap<&'static str, FxHashSet<i64>>,
    item_type: &str,
    id_str: &str,
) -> Result<bool> {
    let Some(table) = kind_table(item_type) else {
        return Ok(false);
    };
    let Ok(item_id) = id_str.parse::<i64>() else {
        return Ok(true);
    };
    let ids = match cache.entry(table) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let mut stmt = conn.prepare(&format!("SELECT id FROM {table}"))?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            let mut set = FxHashSet::default();
            for r in rows {
                set.insert(r?);
            }
            entry.insert(set)
        }
    };
    Ok(!ids.contains(&item_id))
}

#[inline]
fn anchor_matches_changed_path(anchor: &str, changed_file: &str) -> bool {
    let a = anchor.trim_end_matches('/');
    if a.is_empty() || a == "." {
        return true;
    }
    changed_file == a
        || (changed_file.starts_with(a) && changed_file.as_bytes().get(a.len()) == Some(&b'/'))
}

pub fn handle(conn: &mut Connection, fix: bool, root: Option<&Path>) -> Result<Value> {
    let fixed = if fix {
        Some(crate::ops::anchor::normalize_stored_paths(conn, root)?)
    } else {
        None
    };
    // 1. Audit missing anchor paths (excluding soft-archived decisions/patterns)
    let mut missing_anchor_paths = Vec::new();
    if let Some(root) = root {
        let mut stmt = conn.prepare(
            "SELECT a.item_type, a.item_id, a.path \
             FROM item_anchors a \
             LEFT JOIN decisions d ON a.item_type = 'decision' AND d.id = a.item_id \
             LEFT JOIN system_patterns p ON a.item_type = 'system_pattern' AND p.id = a.item_id \
             WHERE COALESCE(d.archived, 0) = 0 AND COALESCE(p.archived, 0) = 0",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (item_type, item_id, path) = r?;
            if !root.join(&path).exists() {
                missing_anchor_paths.push(serde_json::json!({
                    "item_type": item_type,
                    "item_id": item_id,
                    "path": path,
                }));
            }
        }
    }

    // 2. Audit dangling links across all table-backed node kinds (including schema & code)
    let mut dangling_links = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, source_item_type, source_item_id, target_item_type, target_item_id \
             FROM context_links \
             WHERE source_item_type != 'pr' AND target_item_type != 'pr' \
             ORDER BY id ASC",
        )?;
        let link_rows: Vec<(i64, String, String, String, String)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut table_ids_cache: FxHashMap<&'static str, FxHashSet<i64>> = FxHashMap::default();
        for (id, src_type, src_id_str, tgt_type, tgt_id_str) in link_rows {
            let is_dangling =
                endpoint_is_dangling(conn, &mut table_ids_cache, &src_type, &src_id_str)?
                    || endpoint_is_dangling(conn, &mut table_ids_cache, &tgt_type, &tgt_id_str)?;
            if is_dangling {
                dangling_links.push(serde_json::json!({
                    "id": id,
                    "source": format!("{src_type}:{src_id_str}"),
                    "target": format!("{tgt_type}:{tgt_id_str}"),
                }));
            }
        }
    }

    // 3. Audit stale decisions (batch-loaded anchors + per-(repo_root, sha) git diff cache)
    let mut stale_decisions = Vec::new();
    let mut git_status = "ok".to_string();
    let mut skipped_checks: Vec<&'static str> = Vec::new();

    if let Some(root) = root {
        let active_decisions: Vec<(i64, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, summary, commit_sha FROM decisions \
                 WHERE status = 'active' AND archived = 0 AND commit_sha IS NOT NULL \
                 ORDER BY id ASC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };

        if !active_decisions.is_empty() {
            let decision_ids: Vec<i64> = active_decisions.iter().map(|(id, _, _)| *id).collect();
            let mut anchor_map =
                crate::ops::anchor::anchors_for_ids(conn, "decision", &decision_ids)?;

            struct PreparedDecision {
                id: i64,
                summary: String,
                commit_sha: String,
                repo_root: PathBuf,
                sub_prefix: Option<String>,
                rel_anchors: Vec<String>,
            }

            let mut prepared: Vec<PreparedDecision> = Vec::with_capacity(active_decisions.len());
            let mut union_anchors_by_key: HashMap<(PathBuf, String), Vec<String>> = HashMap::new();
            let mut seen_by_key: HashMap<(PathBuf, String), FxHashSet<String>> = HashMap::new();

            for (id, summary, commit_sha) in active_decisions {
                let anchors = anchor_map.remove(&id).unwrap_or_default();
                if anchors.is_empty() {
                    continue;
                }
                let first_prefix = crate::ops::graph::louvain::anchor_repo_prefix(&anchors[0]);
                let sub_root = (!first_prefix.is_empty())
                    .then(|| crate::db::resolve_active_subrepo_root(root, first_prefix));
                let is_sub_repo = anchors
                    .iter()
                    .all(|a| crate::ops::graph::louvain::anchor_repo_prefix(a) == first_prefix)
                    && sub_root.as_ref().is_some_and(|sr| sr.join(".git").exists());

                let (repo_root, sub_prefix, rel_anchors): (PathBuf, Option<String>, Vec<String>) =
                    match (is_sub_repo, sub_root) {
                        (true, Some(sr)) => {
                            let stripped = anchors
                                .iter()
                                .map(|a| {
                                    a.strip_prefix(first_prefix)
                                        .and_then(|r| r.strip_prefix('/'))
                                        .unwrap_or(a)
                                        .to_owned()
                                })
                                .collect();
                            (sr, Some(first_prefix.to_owned()), stripped)
                        }
                        _ => (root.to_path_buf(), None, anchors),
                    };

                let key = (repo_root.clone(), commit_sha.clone());
                let seen = seen_by_key.entry(key.clone()).or_default();
                let union_vec = union_anchors_by_key.entry(key).or_default();
                for a in &rel_anchors {
                    if seen.insert(a.clone()) {
                        union_vec.push(a.clone());
                    }
                }

                prepared.push(PreparedDecision {
                    id,
                    summary,
                    commit_sha,
                    repo_root,
                    sub_prefix,
                    rel_anchors,
                });
            }

            let dot_pathspec = [String::from(".")];
            let mut diff_cache: HashMap<(PathBuf, String), Vec<String>> =
                HashMap::with_capacity(union_anchors_by_key.len());

            for dec in prepared {
                let cache_key = (dec.repo_root, dec.commit_sha);
                let commit_sha_for_json = cache_key.1.clone();
                let all_changed = match diff_cache.entry(cache_key) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let union_paths = union_anchors_by_key
                            .get(entry.key())
                            .map(Vec::as_slice)
                            .unwrap_or(&dot_pathspec);
                        let pathspecs = if union_paths.len() > 512 {
                            &dot_pathspec[..]
                        } else {
                            union_paths
                        };
                        match crate::ops::git::changed_since(
                            &entry.key().0,
                            &entry.key().1,
                            pathspecs,
                        ) {
                            Ok(files) => entry.insert(files),
                            Err(_) => {
                                git_status = "unavailable".to_string();
                                stale_decisions.clear();
                                break;
                            }
                        }
                    }
                };

                let mut changed = Vec::new();
                if let Some(prefix) = dec.sub_prefix.as_deref() {
                    for f in all_changed.iter() {
                        if dec
                            .rel_anchors
                            .iter()
                            .any(|a| anchor_matches_changed_path(a, f))
                        {
                            changed.push(format!("{prefix}/{f}"));
                        }
                    }
                } else {
                    for f in all_changed.iter() {
                        if dec
                            .rel_anchors
                            .iter()
                            .any(|a| anchor_matches_changed_path(a, f))
                        {
                            changed.push(f.clone());
                        }
                    }
                }

                if !changed.is_empty() {
                    stale_decisions.push(serde_json::json!({
                        "id": dec.id,
                        "summary": dec.summary,
                        "commit_sha": commit_sha_for_json,
                        "changed_paths": changed,
                    }));
                }
            }
        }
    } else {
        skipped_checks.push("stale_decisions: no workspace");
    }

    // 4. Audit unlinked decisions (excluding soft-archived)
    let mut unlinked_decisions = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT id, summary FROM decisions \
         WHERE status = 'active' AND archived = 0 AND commit_sha IS NOT NULL \
         AND NOT EXISTS (\
             SELECT 1 FROM context_links \
             WHERE source_item_type = 'decision' AND source_item_id = CAST(decisions.id AS TEXT) \
             AND target_item_type = 'pr'\
         )",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (id, summary) = r?;
        unlinked_decisions.push(serde_json::json!({
            "id": id,
            "summary": summary,
        }));
    }

    // 4b. Audit never-read records (written but never surfaced by a read path)
    let mut never_read = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT id, summary FROM decisions \
         WHERE last_accessed_at IS NULL AND status = 'active' AND archived = 0 \
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "type": "decision",
            "id": row.get::<_, i64>(0)?,
            "title": row.get::<_, String>(1)?,
        }))
    })?;
    for r in rows {
        never_read.push(r?);
    }
    let mut stmt = conn.prepare(
        "SELECT id, name FROM system_patterns \
         WHERE last_accessed_at IS NULL AND archived = 0 \
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "type": "pattern",
            "id": row.get::<_, i64>(0)?,
            "title": row.get::<_, String>(1)?,
        }))
    })?;
    for r in rows {
        never_read.push(r?);
    }

    // 4b. Unconfirmed consolidation products (v0.11.0 tier-2): patterns with
    // derived_from evidence that were never confirmed or whose last
    // confirmation is more than 180 days old (confidence has decayed).
    let mut unconfirmed_patterns: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, p.last_confirmed_at, \
             CAST(julianday('now') - julianday(p.last_confirmed_at) AS INTEGER) \
             FROM system_patterns p \
             WHERE p.archived = 0 \
               AND EXISTS (SELECT 1 FROM context_links l \
                           WHERE l.relationship_type = 'derived_from' \
                             AND l.source_item_type = 'system_pattern' \
                             AND l.source_item_id = CAST(p.id AS TEXT)) \
               AND (p.last_confirmed_at IS NULL \
                    OR julianday('now') - julianday(p.last_confirmed_at) > 180) \
             ORDER BY p.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(serde_json::json!({
                "id": row.get::<_, i64>(0)?,
                "name": row.get::<_, String>(1)?,
                "last_confirmed_at": row.get::<_, Option<String>>(2)?,
                "days_since_confirmation": row.get::<_, Option<i64>>(3)?,
            }))
        })?;
        for r in rows {
            unconfirmed_patterns.push(r?);
        }
    }

    // 4c. Audit archived records (pruned by prune-decay)
    let archived_decisions: i64 = conn.query_row(
        "SELECT count(*) FROM decisions WHERE archived = 1",
        [],
        |row| row.get(0),
    )?;
    let archived_patterns: i64 = conn.query_row(
        "SELECT count(*) FROM system_patterns WHERE archived = 1",
        [],
        |row| row.get(0),
    )?;

    // 5. Graph advisory: orphan nodes (weighted degree <= 1, capped 50)
    let graph = crate::ops::graph::model::load(conn)?;
    let orphan_nodes: Vec<String> = graph
        .orphans()
        .iter()
        .take(50)
        .map(crate::ops::graph::model::fmt_node)
        .collect();

    // 6. Graph advisory: rebuild recommended when never rebuilt or writes
    //    postdate the last rebuild.
    let last_rebuild: Option<String> = conn
        .query_row(
            "SELECT last_rebuild_at FROM graph_meta WHERE id = 1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten();
    let max_write: Option<String> = conn.query_row(
        "SELECT MAX(ts) FROM (\
            SELECT MAX(timestamp) AS ts FROM decisions \
            UNION ALL SELECT MAX(timestamp) FROM system_patterns \
            UNION ALL SELECT MAX(timestamp) FROM item_anchors\
        )",
        [],
        |row| row.get(0),
    )?;
    let graph_rebuild_recommended = match (last_rebuild, max_write) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(rebuilt), Some(written)) => written > rebuilt,
    };

    // 7. Graph advisory: cycles in canonical transitive relations
    //    (supersedes, depends_on, part_of, refines, causes).
    let mut cycles: Vec<Vec<String>> = graph
        .cycles(&["supersedes", "depends_on", "part_of", "refines", "causes"])
        .iter()
        .map(|cyc| cyc.iter().map(crate::ops::graph::model::fmt_node).collect())
        .collect();
    cycles.sort();

    // 8. Rel vocabulary audit: relationship_type usage counts; non-canonical
    //    (free-form) rels are flagged but valid (passthrough).
    let mut stmt = conn.prepare(
        "SELECT relationship_type, COUNT(*) FROM context_links GROUP BY relationship_type ORDER BY relationship_type",
    )?;
    let rel_rows: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut rel_counts = serde_json::Map::new();
    let mut non_canonical = Vec::new();
    for (rel, n) in rel_rows {
        if crate::ops::graph::rel::lookup(&rel).is_some() {
            rel_counts.insert(rel, serde_json::json!(n));
        } else {
            non_canonical.push(serde_json::json!({"rel": rel, "count": n}));
        }
    }

    let ok = missing_anchor_paths.is_empty()
        && dangling_links.is_empty()
        && stale_decisions.is_empty()
        && unlinked_decisions.is_empty()
        && never_read.is_empty()
        && unconfirmed_patterns.is_empty();

    let mut out = serde_json::json!({
        "missing_anchor_paths": missing_anchor_paths,
        "dangling_links": dangling_links,
        "stale_decisions": stale_decisions,
        "unlinked_decisions": unlinked_decisions,
        "never_read": never_read,
        "unconfirmed_patterns": unconfirmed_patterns,
        "archived": {
            "decisions": archived_decisions,
            "patterns": archived_patterns,
        },
        "orphan_nodes": orphan_nodes,
        "graph_rebuild_recommended": graph_rebuild_recommended,
        "cycles": cycles,
        "rel_vocabulary": {
            "canonical_counts": rel_counts,
            "non_canonical": non_canonical,
        },
        "git": git_status,
        "rules": crate::ops::rules::staleness(conn, root),
        "ok": ok,
    });
    if !skipped_checks.is_empty() {
        out["skipped_checks"] = serde_json::json!(skipped_checks);
    }
    if let Some(fixed_report) = fixed {
        out["fixed"] = fixed_report;
    }
    Ok(out)
}
