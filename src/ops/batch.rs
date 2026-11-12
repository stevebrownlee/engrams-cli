use anyhow::{Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::io::Read;

use crate::cli::BatchType;
use crate::models::{FxHashMap, FxHashSet};

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

struct BatchKnowledgeNode {
    kind: &'static str,
    id: i64,
    id_str: String,
    tags: Vec<String>,
    anchors: Vec<String>,
}

/// Incremental co-anchor (`relates_to`) pass for all items touched in a batch:
/// scans `decisions`, `system_patterns`, and `item_anchors` once (`O(B + N)`)
/// instead of running `rebuild::touch_item` per row (`O(B * N)`).
fn refresh_batch_coanchors(
    tx: &Connection,
    batch_kind: &'static str,
    batch_ids: &[i64],
) -> Result<()> {
    if batch_ids.is_empty() {
        return Ok(());
    }
    let batch_id_set: FxHashSet<i64> = batch_ids.iter().copied().collect();

    let mut nodes: Vec<BatchKnowledgeNode> = Vec::new();
    let mut node_idx: FxHashMap<(&'static str, i64), usize> = FxHashMap::default();

    for (kind, table) in [
        ("decision", "decisions"),
        ("system_pattern", "system_patterns"),
    ] {
        let mut stmt = tx.prepare(&format!("SELECT id, tags FROM {table}"))?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for r in rows {
            let (id, raw_tags) = r?;
            let mut seen_tags = FxHashSet::default();
            let mut tags = Vec::new();
            for t in crate::models::parse_tags(raw_tags.as_deref()) {
                if seen_tags.insert(t.clone()) {
                    tags.push(t);
                }
            }
            let idx = nodes.len();
            node_idx.insert((kind, id), idx);
            nodes.push(BatchKnowledgeNode {
                kind,
                id,
                id_str: id.to_string(),
                tags,
                anchors: Vec::new(),
            });
        }
    }

    {
        let mut stmt =
            tx.prepare("SELECT item_type, item_id, path FROM item_anchors ORDER BY id ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (item_type, item_id, path) = r?;
            let Some(static_kind) = (match item_type.as_str() {
                "decision" => Some("decision"),
                "system_pattern" => Some("system_pattern"),
                _ => None,
            }) else {
                continue;
            };
            if let Some(&idx) = node_idx.get(&(static_kind, item_id)) {
                if !nodes[idx].anchors.contains(&path) {
                    nodes[idx].anchors.push(path);
                }
            }
        }
    }

    let mut batch_indices: Vec<usize> = Vec::with_capacity(batch_id_set.len());
    let mut batch_index_set: FxHashSet<usize> = FxHashSet::default();
    for &id in &batch_id_set {
        if let Some(&idx) = node_idx.get(&(batch_kind, id)) {
            if batch_index_set.insert(idx) {
                batch_indices.push(idx);
            }
        }
    }
    batch_indices.sort_unstable();
    if batch_indices.is_empty() {
        return Ok(());
    }

    let mut by_tag: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    let mut by_anchor: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (idx, node) in nodes.iter().enumerate() {
        for tag in &node.tags {
            by_tag.entry(tag.as_str()).or_default().push(idx);
        }
        for anchor in &node.anchors {
            by_anchor.entry(anchor.as_str()).or_default().push(idx);
        }
    }

    let ts = now();
    let mut insert_stmt = tx.prepare(
        "INSERT OR IGNORE INTO context_links \
         (source_item_type, source_item_id, target_item_type, target_item_id, \
         relationship_type, description, timestamp, origin, source, weight) \
         VALUES (?1, ?2, ?3, ?4, 'relates_to', NULL, ?5, 'derived', 'co_anchor', ?6)",
    )?;

    let mut anchor_hits: FxHashMap<usize, usize> = FxHashMap::default();
    let mut tag_hits: FxHashMap<usize, usize> = FxHashMap::default();
    let mut candidates: Vec<usize> = Vec::new();

    for &i in &batch_indices {
        anchor_hits.clear();
        tag_hits.clear();
        candidates.clear();

        for anchor in &nodes[i].anchors {
            if let Some(posting) = by_anchor.get(anchor.as_str()) {
                for &j in posting {
                    if j == i || (batch_index_set.contains(&j) && j < i) {
                        continue;
                    }
                    let count = anchor_hits.entry(j).or_insert(0);
                    if *count == 0 && !tag_hits.contains_key(&j) {
                        candidates.push(j);
                    }
                    *count += 1;
                }
            }
        }

        for tag in &nodes[i].tags {
            if let Some(posting) = by_tag.get(tag.as_str()) {
                for &j in posting {
                    if j == i || (batch_index_set.contains(&j) && j < i) {
                        continue;
                    }
                    let count = tag_hits.entry(j).or_insert(0);
                    if *count == 0 && !anchor_hits.contains_key(&j) {
                        candidates.push(j);
                    }
                    *count += 1;
                }
            }
        }

        for j in candidates.drain(..) {
            let shared_anchors = anchor_hits.get(&j).copied().unwrap_or(0);
            let shared_tags = tag_hits.get(&j).copied().unwrap_or(0);
            if shared_anchors < 1 && shared_tags < 2 {
                continue;
            }
            let weight = (shared_anchors + shared_tags) as f64;
            let (first, second) = if (nodes[i].kind, nodes[i].id) <= (nodes[j].kind, nodes[j].id) {
                (&nodes[i], &nodes[j])
            } else {
                (&nodes[j], &nodes[i])
            };
            insert_stmt.execute(params![
                first.kind,
                &first.id_str,
                second.kind,
                &second.id_str,
                &ts,
                weight,
            ])?;
        }
    }

    Ok(())
}

pub fn handle(
    conn: &Connection,
    batch_type: BatchType,
    items_arg: String,
    ws: &crate::db::Workspace,
) -> Result<Value> {
    let items_json = if items_arg == "-" {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        buffer
    } else {
        items_arg
    };

    let items: Vec<Value> =
        serde_json::from_str(&items_json).context("items must be a JSON array")?;

    let tx = conn.unchecked_transaction()?;
    let has_active_schemas: bool = match batch_type {
        BatchType::Decision | BatchType::Pattern | BatchType::Progress => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM schemas WHERE status = 'active' LIMIT 1)",
            [],
            |r| r.get(0),
        )?,
        BatchType::CustomData => false,
    };

    let mut ids = Vec::with_capacity(items.len());
    let mut batch_ids: Vec<i64> = Vec::with_capacity(items.len());
    let mut created = 0usize;
    let mut any_tags = false;
    let mut any_checkable_pattern = false;

    for item in items {
        if let Value::Object(mut map) = item {
            match batch_type {
                BatchType::Decision => {
                    let summary = map
                        .remove("summary")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing summary")?;
                    let rationale = map.remove("rationale").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });
                    let details = map.remove("details").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });
                    let tags = map.remove("tags").and_then(|v| match v {
                        Value::Array(arr) => Some(arr),
                        _ => None,
                    });

                    let mut cmd_tags = Vec::new();
                    if let Some(t_arr) = tags {
                        for t in t_arr {
                            if let Value::String(s) = t {
                                cmd_tags.push(s);
                            }
                        }
                    }
                    if !cmd_tags.is_empty() {
                        any_tags = true;
                    }

                    let id = crate::ops::decision::insert_in_batch(
                        &tx,
                        crate::ops::decision::BatchDecisionInput {
                            summary,
                            rationale,
                            details,
                            tags: cmd_tags,
                        },
                        has_active_schemas,
                        ws,
                    )?;
                    ids.push(Value::from(id));
                    batch_ids.push(id);
                    created += 1;
                }
                BatchType::Progress => {
                    let status = map
                        .remove("status")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing status")?;
                    let description = map
                        .remove("description")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing description")?;
                    let parent_id = map.remove("parent_id").and_then(|v| v.as_i64());

                    if has_active_schemas {
                        let res = crate::ops::progress::handle(
                            &tx,
                            crate::cli::ProgressCmd::Log {
                                status,
                                description,
                                parent_id,
                                check_similar: false,
                                force: false,
                                schema: None,
                            },
                            ws,
                        )?;
                        if let Value::Object(mut res_map) = res {
                            if let Some(id_val) = res_map.remove("id") {
                                ids.push(id_val);
                            }
                        }
                    } else {
                        let _ = crate::ops::status::check(
                            &status,
                            crate::ops::status::PROGRESS_STATUSES,
                            false,
                            "progress_entry",
                        )?;
                        if let Some(pid) = parent_id {
                            let _: i64 = tx
                                .query_row(
                                    "SELECT id FROM progress_entries WHERE id = ?",
                                    params![pid],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .context(format!("parent_id {} does not exist", pid))?;
                        }
                        let timestamp = now();
                        let commit_sha = ws.head_sha();
                        tx.execute(
                            "INSERT INTO progress_entries (timestamp, status, description, parent_id, commit_sha) VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![timestamp, status, description, parent_id, commit_sha],
                        )?;
                        ids.push(Value::from(tx.last_insert_rowid()));
                    }
                    created += 1;
                }
                BatchType::Pattern => {
                    let name = map
                        .remove("name")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing name")?;
                    let description = map.remove("description").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });
                    let tags = map.remove("tags").and_then(|v| match v {
                        Value::Array(arr) => Some(arr),
                        _ => None,
                    });
                    let check_kind = map.remove("check_kind").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });
                    let check_expr = map.remove("check_expr").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });
                    let severity = map.remove("severity").and_then(|v| match v {
                        Value::String(s) => Some(s),
                        _ => None,
                    });

                    let mut cmd_tags = Vec::new();
                    if let Some(t_arr) = tags {
                        for t in t_arr {
                            if let Value::String(s) = t {
                                cmd_tags.push(s);
                            }
                        }
                    }

                    let (id, is_checkable) = crate::ops::pattern::insert_in_batch(
                        &tx,
                        crate::ops::pattern::BatchPatternInput {
                            name,
                            description,
                            tags: cmd_tags,
                            check_kind,
                            check_expr,
                            severity,
                        },
                        has_active_schemas,
                    )?;
                    if is_checkable {
                        any_checkable_pattern = true;
                    }
                    ids.push(Value::from(id));
                    batch_ids.push(id);
                    created += 1;
                }
                BatchType::CustomData => {
                    let category = map
                        .remove("category")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing category")?;
                    let key = map
                        .remove("key")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s),
                            _ => None,
                        })
                        .context("missing key")?;
                    let json = map
                        .remove("json")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let value = if json {
                        let val = map.remove("value").context("missing value")?;
                        serde_json::to_string(&val)?
                    } else {
                        map.remove("value")
                            .and_then(|v| match v {
                                Value::String(s) => Some(s),
                                _ => None,
                            })
                            .context("missing value (string)")?
                    };

                    let res = crate::ops::custom::handle(
                        &tx,
                        crate::cli::CustomCmd::Set {
                            category,
                            key,
                            value,
                            json,
                        },
                    )?;
                    if let Value::Object(mut res_map) = res {
                        if let Some(id_val) = res_map.remove("id") {
                            ids.push(id_val);
                        }
                    }
                    created += 1;
                }
            }
        }
    }

    match batch_type {
        BatchType::Decision if any_tags && !batch_ids.is_empty() => {
            refresh_batch_coanchors(&tx, "decision", &batch_ids)?;
        }
        BatchType::Pattern if !batch_ids.is_empty() => {
            refresh_batch_coanchors(&tx, "system_pattern", &batch_ids)?;
        }
        _ => {}
    }

    tx.commit()?;

    if matches!(batch_type, BatchType::Pattern) && any_checkable_pattern {
        crate::ops::rules::write_through(conn, ws.root.as_deref());
    }

    Ok(serde_json::json!({
        "created": created,
        "ids": ids,
    }))
}
