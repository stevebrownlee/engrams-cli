use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use uuid::Uuid;

use crate::cli::PatternCmd;
use crate::models::Pattern;
use crate::ops::link::delete_links_for;

pub(crate) const PATTERN_COLS: &str = "id, uuid, name, description, tags, timestamp, check_kind, check_expr, severity, importance, access_count, last_accessed_at, archived, confidence, last_confirmed_at";

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Validate the check triple at write time (S2 / R6) and resolve defaults.
/// Returns `(check_kind, check_expr, severity)` as stored.
fn validate_check(
    check_kind: Option<&str>,
    check_expr: Option<&str>,
    severity: Option<&str>,
) -> Result<(Option<String>, Option<String>, String)> {
    let severity = match severity {
        Some(s @ ("info" | "warn" | "error")) => s.to_string(),
        Some(other) => {
            anyhow::bail!("invalid severity '{}': must be info, warn, or error", other)
        }
        None => "warn".to_string(),
    };

    match (check_kind, check_expr) {
        (None, None) => Ok((None, None, severity)),
        (Some(k), Some(e)) => match k {
            "regex" => {
                Regex::new(e).map_err(|err| anyhow::anyhow!("invalid regex check: {}", err))?;
                Ok((Some(k.to_string()), Some(e.to_string()), severity))
            }
            "ast" => {
                if e.trim().is_empty() {
                    anyhow::bail!("invalid ast check: expression is empty");
                }
                Ok((Some(k.to_string()), Some(e.to_string()), severity))
            }
            other => anyhow::bail!("invalid check_kind '{}': must be regex or ast", other),
        },
        (Some(_), None) | (None, Some(_)) => {
            anyhow::bail!("--check-kind and --check must be provided together")
        }
    }
}

pub(crate) struct BatchPatternInput {
    pub name: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub check_kind: Option<String>,
    pub check_expr: Option<String>,
    pub severity: Option<String>,
}

/// Upsert one pattern inside an active `batch` transaction with check
/// validation, FTS trigger firing, and schema assimilation, while deferring
/// `rules::write_through` and `touch_item` co-anchor scans to the batch tail.
/// Returns `(id, is_checkable)`.
pub(crate) fn insert_in_batch(
    tx: &Connection,
    input: BatchPatternInput,
    has_active_schemas: bool,
) -> Result<(i64, bool)> {
    let BatchPatternInput {
        name,
        description,
        tags,
        check_kind,
        check_expr,
        severity,
    } = input;
    let (check_kind, check_expr, severity) = validate_check(
        check_kind.as_deref(),
        check_expr.as_deref(),
        severity.as_deref(),
    )?;

    let uuid = Uuid::new_v4().to_string();
    let timestamp = now();
    let tags_json = if tags.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&tags)?)
    };

    tx.execute(
        "INSERT INTO system_patterns (uuid, timestamp, name, description, tags, check_kind, check_expr, severity, importance) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 5) \
         ON CONFLICT(name) DO UPDATE SET \
           description = COALESCE(excluded.description, system_patterns.description), \
           tags = COALESCE(excluded.tags, system_patterns.tags), \
           timestamp = excluded.timestamp, \
           check_kind = COALESCE(excluded.check_kind, system_patterns.check_kind), \
           check_expr = COALESCE(excluded.check_expr, system_patterns.check_expr), \
           severity = excluded.severity, \
           importance = excluded.importance",
        params![uuid, timestamp, name, description, tags_json, check_kind, check_expr, severity],
    )?;
    let (id, stored_check_kind): (i64, Option<String>) = tx.query_row(
        "SELECT id, check_kind FROM system_patterns WHERE name = ?",
        params![name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    if has_active_schemas {
        let hits =
            crate::ops::schemas::assimilate::match_schemas_with_anchors(tx, &name, &tags, &[])?;
        crate::ops::schemas::assimilate::record_suggestions(tx, "pattern", id, &hits)?;
    }

    Ok((id, stored_check_kind.is_some()))
}

pub fn handle(conn: &Connection, cmd: PatternCmd, ws: &crate::db::Workspace) -> Result<Value> {
    match cmd {
        PatternCmd::Log {
            name,
            description,
            tags,
            prs,
            anchors,
            check_kind,
            check_expr,
            severity,
            importance,
            schema,
        } => {
            let mut resolved_prs = Vec::new();
            for pr in prs {
                resolved_prs.push(crate::ops::pr::resolve_pr_url(&pr, ws.root.as_deref())?);
            }

            let has_check = check_kind.is_some();
            let (check_kind, check_expr, severity) = validate_check(
                check_kind.as_deref(),
                check_expr.as_deref(),
                severity.as_deref(),
            )?;

            let uuid = Uuid::new_v4().to_string();
            let timestamp = now();
            let tags_json = if tags.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&tags)?)
            };

            conn.execute(
                "INSERT INTO system_patterns (uuid, timestamp, name, description, tags, check_kind, check_expr, severity, importance) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT(name) DO UPDATE SET \
                   description = COALESCE(excluded.description, system_patterns.description), \
                   tags = COALESCE(excluded.tags, system_patterns.tags), \
                   timestamp = excluded.timestamp, \
                   check_kind = COALESCE(excluded.check_kind, system_patterns.check_kind), \
                   check_expr = COALESCE(excluded.check_expr, system_patterns.check_expr), \
                   severity = excluded.severity, \
                   importance = excluded.importance",
                params![uuid, timestamp, name, description, tags_json, check_kind, check_expr, severity, importance.unwrap_or(5)],
            )?;
            let id: i64 = conn.query_row(
                "SELECT id FROM system_patterns WHERE name = ?",
                params![name],
                |r| r.get(0),
            )?;

            if !resolved_prs.is_empty() {
                crate::ops::pr::attach(conn, "system_pattern", id, &resolved_prs)?;
            }
            if !anchors.is_empty() {
                crate::ops::anchor::attach(
                    conn,
                    "system_pattern",
                    id,
                    &anchors,
                    ws.root.as_deref(),
                )?;
            } else {
                crate::ops::graph::rebuild::touch_item(
                    conn,
                    "system_pattern",
                    id,
                    ws.root.as_deref(),
                )?;
            }

            // Write-through (S7): keep any installed omp rulebook in sync.
            crate::ops::rules::write_through(conn, ws.root.as_deref());
            // Schema assimilation (AC-8): explicit attach / decline wins;
            // otherwise match the centroid and fire suggestions.
            let schema_block = crate::ops::schemas::assimilate::at_log_time_with_anchors(
                conn,
                "pattern",
                id,
                &name,
                &tags,
                &anchors,
                schema.as_deref(),
            )?;

            let mut pattern = get_pattern(conn, id)?;
            if let (Value::Object(map), Value::Object(block)) = (&mut pattern, schema_block) {
                for (k, v) in block {
                    map.insert(k, v);
                }
            }
            if !has_check {
                if let Value::Object(map) = &mut pattern {
                    if map.get("check_kind").is_none_or(Value::is_null) {
                        map.insert(
                            "hint".into(),
                            serde_json::json!(format!(
                                "no --check-kind given: if this pattern can be enforced mechanically, run `engrams pattern update {id} --check-kind regex --check '<expr>'` so `engrams check` and omp rules can enforce it"
                            )),
                        );
                    }
                }
            }
            Ok(pattern)
        }
        PatternCmd::List {
            tags,
            limit,
            include_archived,
        } => {
            let now = Utc::now();
            let mut results = Vec::new();
            if tags.is_empty() {
                let where_sql = if include_archived {
                    ""
                } else {
                    " WHERE archived = 0"
                };
                let sql =
                    format!("SELECT {PATTERN_COLS} FROM system_patterns{where_sql} ORDER BY id DESC LIMIT ?");
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![limit], |row| parse_pattern_row_at(row, now))?;
                for r in rows {
                    results.push(r?);
                }
            } else {
                let placeholders = crate::ops::sql_placeholders(tags.len());
                let archived_clause = if include_archived {
                    ""
                } else {
                    " AND archived = 0"
                };
                let query = format!(
                    "SELECT {PATTERN_COLS} FROM system_patterns WHERE EXISTS (SELECT 1 FROM json_each(system_patterns.tags) WHERE json_each.value IN ({placeholders})){archived_clause} ORDER BY id DESC LIMIT ?"
                );
                let mut stmt = conn.prepare(&query)?;
                let mut p = Vec::<&dyn rusqlite::ToSql>::with_capacity(tags.len() + 1);
                for tag in &tags {
                    p.push(tag);
                }
                p.push(&limit);
                let rows = stmt.query_map(rusqlite::params_from_iter(p), |row| {
                    parse_pattern_row_at(row, now)
                })?;
                for r in rows {
                    results.push(r?);
                }
            }
            if !results.is_empty() {
                let ids: Vec<i64> = results.iter().map(|pat| pat.id).collect();
                let mut prs_map = crate::ops::pr::pr_urls_for_ids(conn, "system_pattern", &ids)?;
                let mut anchors_map =
                    crate::ops::anchor::anchors_for_ids(conn, "system_pattern", &ids)?;
                for pat in &mut results {
                    pat.pr_urls = prs_map.remove(&pat.id).unwrap_or_default();
                    pat.anchors = anchors_map.remove(&pat.id).unwrap_or_default();
                }
            }
            Ok(serde_json::to_value(results)?)
        }
        PatternCmd::Get { id } => get_pattern(conn, id),
        PatternCmd::Delete { id } => {
            let tx = conn.unchecked_transaction()?;

            let _: i64 = tx
                .query_row(
                    "SELECT id FROM system_patterns WHERE id = ?",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .context(format!("pattern {} not found", id))?;

            let links_removed = delete_links_for(&tx, "system_pattern", id)?;
            tx.execute(
                "DELETE FROM item_anchors WHERE item_type='system_pattern' AND item_id=?",
                params![id],
            )?;
            let deleted = tx.execute("DELETE FROM system_patterns WHERE id = ?", params![id])?;

            if deleted == 0 {
                anyhow::bail!("pattern {} not found", id);
            }

            tx.commit()?;

            // Write-through (S7): prune removed pattern from any installed rulebook.
            crate::ops::rules::write_through(conn, ws.root.as_deref());

            Ok(serde_json::json!({
                "deleted": true,
                "id": id,
                "links_removed": links_removed
            }))
        }
        PatternCmd::Update {
            id,
            confidence,
            confirm,
            description,
            importance,
            check_kind,
            check_expr,
            severity,
        } => {
            let _: i64 = conn
                .query_row(
                    "SELECT id FROM system_patterns WHERE id = ?",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .context(format!("pattern {} not found", id))?;

            let has_check_update =
                check_kind.is_some() || check_expr.is_some() || severity.is_some();
            let (validated_check, standalone_severity) =
                if check_kind.is_some() || check_expr.is_some() {
                    (
                        Some(validate_check(
                            check_kind.as_deref(),
                            check_expr.as_deref(),
                            severity.as_deref(),
                        )?),
                        None,
                    )
                } else if let Some(sev) = severity.as_deref() {
                    let (_, _, sev) = validate_check(None, None, Some(sev))?;
                    (None, Some(sev))
                } else {
                    (None, None)
                };

            let mut sets = Vec::new();
            let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
            let now = now();
            let c_val: f64;
            if let Some(c) = confidence {
                if c <= 0.0 || c > 1.0 {
                    anyhow::bail!("confidence must be in (0, 1]");
                }
                c_val = c;
                sets.push("confidence = ?");
                params_vec.push(&c_val);
                sets.push("last_confirmed_at = ?");
                params_vec.push(&now);
            }
            if confirm {
                sets.push("last_confirmed_at = ?");
                params_vec.push(&now);
            }
            if let Some(d) = &description {
                sets.push("description = ?");
                params_vec.push(d);
            }
            let imp_val: i64;
            if let Some(imp) = importance {
                if !(0..=10).contains(&imp) {
                    anyhow::bail!("importance must be between 0 and 10");
                }
                imp_val = imp;
                sets.push("importance = ?");
                params_vec.push(&imp_val);
            }
            let ck_str: String;
            let ce_str: String;
            let sev_str: String;
            if let Some((Some(ck), Some(ce), sev)) = validated_check {
                ck_str = ck;
                ce_str = ce;
                sev_str = sev;
                sets.push("check_kind = ?");
                params_vec.push(&ck_str);
                sets.push("check_expr = ?");
                params_vec.push(&ce_str);
                sets.push("severity = ?");
                params_vec.push(&sev_str);
            } else if let Some(sev) = standalone_severity {
                sev_str = sev;
                sets.push("severity = ?");
                params_vec.push(&sev_str);
            }
            if sets.is_empty() {
                anyhow::bail!(
                    "nothing to update: pass --confidence, --confirm, --description, --importance, --check-kind/--check, or --severity"
                );
            }
            let sql = format!(
                "UPDATE system_patterns SET {} WHERE id = ?",
                sets.join(", ")
            );
            params_vec.push(&id);
            conn.execute(&sql, rusqlite::params_from_iter(params_vec))?;

            if has_check_update {
                crate::ops::rules::write_through(conn, ws.root.as_deref());
            }

            get_pattern(conn, id)
        }
    }
}

pub(crate) fn parse_pattern_row(row: &rusqlite::Row) -> rusqlite::Result<Pattern> {
    parse_pattern_row_at(row, Utc::now())
}

pub(crate) fn parse_pattern_row_at(
    row: &rusqlite::Row<'_>,
    now: DateTime<Utc>,
) -> rusqlite::Result<Pattern> {
    let tags = match row.get_ref(4)?.as_str_or_null()? {
        Some(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) if !v.is_null() => Some(v),
            _ => None,
        },
        None => None,
    };
    let timestamp: String = row.get(5)?;
    let confidence: f64 = row.get(13)?;
    let last_confirmed_at: Option<String> = row.get(14)?;
    let effective_confidence = crate::ops::scoring::effective_confidence_at(
        confidence,
        last_confirmed_at.as_deref(),
        &timestamp,
        now,
    );

    Ok(Pattern {
        id: row.get(0)?,
        uuid: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        tags,
        timestamp,
        check_kind: row.get(6)?,
        check_expr: row.get(7)?,
        severity: row.get(8)?,
        pr_urls: Vec::new(),
        anchors: Vec::new(),
        importance: row.get(9)?,
        access_count: row.get(10)?,
        last_accessed_at: row.get(11)?,
        archived: row.get(12)?,
        confidence,
        effective_confidence,
        last_confirmed_at,
        score: None,
    })
}

fn get_pattern(conn: &Connection, id: i64) -> Result<Value> {
    let sql = format!("SELECT {PATTERN_COLS} FROM system_patterns WHERE id = ?");
    let mut stmt = conn.prepare(&sql)?;
    let now = Utc::now();
    let mut pattern = stmt
        .query_row(params![id], |row| parse_pattern_row_at(row, now))
        .optional()?
        .context(format!("pattern {} not found", id))?;
    pattern.pr_urls = crate::ops::pr::pr_urls_for(conn, "system_pattern", id)?;
    pattern.anchors = crate::ops::anchor::anchors_for(conn, "system_pattern", id)?;
    Ok(serde_json::to_value(pattern)?)
}
