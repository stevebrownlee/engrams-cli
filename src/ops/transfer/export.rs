use crate::models::{FxHashMap, FxHashSet};
use anyhow::Result;
use chrono::Utc;
use rusqlite::Connection;
use serde_json::Value;
use std::borrow::Cow;
use std::fs;
use std::path::Path;

/// One YAML frontmatter field: a borrowed scalar or slice of borrowed scalars.
enum FmValue<'a> {
    Scalar(&'a str),
    List(&'a [&'a str]),
}

/// Render a `---` delimited YAML frontmatter block from ordered fields.
/// Empty lists are omitted entirely.
fn yaml_frontmatter(fields: &[(&str, FmValue<'_>)]) -> String {
    let mut out = String::from("---\n");
    for (key, value) in fields {
        match value {
            FmValue::Scalar(s) => {
                out.push_str(key);
                out.push_str(": ");
                out.push_str(&yaml_scalar(s));
                out.push('\n');
            }
            FmValue::List(items) => {
                if items.is_empty() {
                    continue;
                }
                out.push_str(key);
                out.push_str(":\n");
                for item in *items {
                    out.push_str("  - ");
                    out.push_str(&yaml_scalar(item));
                    out.push('\n');
                }
            }
        }
    }
    out.push_str("---\n");
    out
}

/// Render a YAML scalar, quoting only when a bare value would be misparsed.
fn yaml_scalar(s: &str) -> Cow<'_, str> {
    if !yaml_needs_quoting(s) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    Cow::Owned(out)
}

fn yaml_needs_quoting(s: &str) -> bool {
    if s.is_empty() || s != s.trim() {
        return true;
    }
    if s.contains(": ")
        || s.ends_with(':')
        || s.contains('#')
        || s.contains('\n')
        || s.contains('\r')
        || s.contains('\t')
    {
        return true;
    }
    // YAML indicator characters are unsafe in leading position.
    const SPECIAL_LEADERS: &[char] = &[
        '-', '?', ':', ',', '[', ']', '{', '}', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
    ];
    if SPECIAL_LEADERS.contains(&s.chars().next().unwrap()) {
        return true;
    }
    // Bare words that a YAML parser would read as a non-string scalar.
    const YAML_KEYWORDS: &[&str] = &[
        "true", "false", "yes", "no", "on", "off", "null", "~", ".nan", ".inf",
    ];
    if YAML_KEYWORDS.iter().any(|kw| s.eq_ignore_ascii_case(kw)) || s.parse::<f64>().is_ok() {
        return true;
    }
    false
}

/// Pull the borrowed string list out of a JSON item's `tags` field.
fn tags_list(v: &Value) -> Vec<&str> {
    v.get("tags")
        .and_then(|t| t.as_array())
        .map(|a| a.iter().filter_map(|t| t.as_str()).collect())
        .unwrap_or_default()
}

/// Non-empty borrowed string field from a JSON item, when present.
fn opt_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
}

/// Remove stale `.md` files in `dir` whose filename was not written in this run.
/// Non-`.md` files (e.g. `retrieval_surfaces.json`, `suggestions.json`) and
/// subdirectories are left untouched.
fn prune_stale_md(dir: &Path, written: &FxHashSet<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let entry_path = entry.path();
        if entry_path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !written.contains(name) {
            fs::remove_file(&entry_path)?;
        }
    }
    Ok(())
}

/// Map a canonical progress status to its schema.org ActionStatus.
/// Non-canonical (legacy/unmigrated) statuses export without actionStatus.
fn action_status(status: &str) -> Option<&'static str> {
    match status {
        "Done" => Some("CompletedActionStatus"),
        "InProgress" | "InReview" => Some("ActiveActionStatus"),
        "Todo" | "Blocked" => Some("PotentialActionStatus"),
        "Dropped" => Some("FailedActionStatus"),
        _ => None,
    }
}

pub fn handle(conn: &Connection, path: &Path) -> Result<Value> {
    let decisions_dir = path.join("decisions");
    let progress_dir = path.join("progress");
    let patterns_dir = path.join("patterns");
    let custom_data_dir = path.join("custom_data");
    let links_dir = path.join("links");
    let anchors_dir = path.join("anchors");
    let schemas_dir = path.join("schemas");
    let schema_proposals_dir = path.join("schema_proposals");

    fs::create_dir_all(path)?;
    fs::create_dir_all(&decisions_dir)?;
    fs::create_dir_all(&progress_dir)?;
    fs::create_dir_all(&patterns_dir)?;
    fs::create_dir_all(&custom_data_dir)?;
    fs::create_dir_all(&links_dir)?;
    fs::create_dir_all(&anchors_dir)?;
    fs::create_dir_all(&schemas_dir)?;
    fs::create_dir_all(&schema_proposals_dir)?;

    let mut counts = serde_json::Map::new();

    let code_paths: FxHashMap<i64, String> = {
        let mut stmt = conn.prepare("SELECT id, path FROM code_nodes")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };

    // Export Product Context
    let product_context_path = path.join("product_context.md");
    let product_context = crate::ops::context::get(conn, "product_context")?;
    if product_context
        .get("version")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        > 0
    {
        let mut fields = vec![
            ("identifier", FmValue::Scalar("product_context")),
            ("title", FmValue::Scalar("Product Context")),
        ];
        if let Some(updated) = opt_str(&product_context, "updated_at") {
            fields.push(("created", FmValue::Scalar(updated)));
        }
        let content = format!(
            "{}# Product Context\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            serde_json::to_string_pretty(&product_context)?
        );
        fs::write(&product_context_path, content)?;
        counts.insert("product_context".to_string(), serde_json::json!(1));
    } else if product_context_path.is_file() {
        fs::remove_file(&product_context_path)?;
    }

    // Export Active Context (the 'default' track in the multi-track schema)
    let active_context_path = path.join("active_context.md");
    let active_context = crate::ops::context::get_track(conn, "default")?;
    if active_context
        .get("version")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        > 0
    {
        let mut fields = vec![
            ("identifier", FmValue::Scalar("active_context")),
            ("title", FmValue::Scalar("Active Context")),
        ];
        if let Some(updated) = opt_str(&active_context, "updated_at") {
            fields.push(("created", FmValue::Scalar(updated)));
        }
        let content = format!(
            "{}# Active Context\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            serde_json::to_string_pretty(&active_context)?
        );
        fs::write(&active_context_path, content)?;
        counts.insert("active_context".to_string(), serde_json::json!(1));
    } else if active_context_path.is_file() {
        fs::remove_file(&active_context_path)?;
    }

    // Export Decisions
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM decisions",
        crate::models::DECISION_COLS
    ))?;
    let rows = stmt.query_map([], |row| {
        let tags_str: Option<String> = row.get("tags")?;
        let tags = match tags_str {
            Some(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            None => Value::Null,
        };
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "uuid": row.get::<_, String>(1)?,
            "summary": row.get::<_, String>(2)?,
            "rationale": row.get::<_, Option<String>>(3)?,
            "implementation_details": row.get::<_, Option<String>>(4)?,
            "tags": if tags.is_null() { None } else { Some(tags) },
            "timestamp": row.get::<_, String>(6)?,
            "status": row.get::<_, String>(7)?,
            "commit_sha": row.get::<_, Option<String>>(8)?,
            "importance": row.get::<_, i64>(9)?,
            "access_count": row.get::<_, i64>(10)?,
            "last_accessed_at": row.get::<_, Option<String>>(11)?,
            "archived": row.get::<_, i64>(12)?,
            "contract": row.get::<_, Option<String>>(13)?,
        }))
    })?;
    let mut decisions_count = 0;
    let mut written_decisions = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let summary = r.get("summary").unwrap().as_str().unwrap();
        let tags = tags_list(&r);
        let mut fields = vec![
            ("'@type'", FmValue::Scalar("CreativeWork")),
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(summary)),
        ];
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        if !tags.is_empty() {
            fields.push(("subject", FmValue::List(&tags)));
        }
        if let Some(rationale) = opt_str(&r, "rationale") {
            fields.push(("description", FmValue::Scalar(rationale)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            summary,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(decisions_dir.join(&filename), content)?;
        written_decisions.insert(filename);
        decisions_count += 1;
    }
    prune_stale_md(&decisions_dir, &written_decisions)?;
    counts.insert("decisions".to_string(), serde_json::json!(decisions_count));

    // Export Progress
    let mut stmt = conn.prepare(
        "SELECT id, timestamp, status, description, parent_id, commit_sha FROM progress_entries",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "timestamp": row.get::<_, String>(1)?,
            "status": row.get::<_, String>(2)?,
            "description": row.get::<_, String>(3)?,
            "parent_id": row.get::<_, Option<i64>>(4)?,
            "commit_sha": row.get::<_, Option<String>>(5)?,
        }))
    })?;
    let mut progress_count = 0;
    let mut written_progress = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let description = r.get("description").unwrap().as_str().unwrap();
        let status = r.get("status").and_then(|s| s.as_str()).unwrap_or("");
        let mut fields = vec![("'@type'", FmValue::Scalar("Action"))];
        if let Some(action_status) = action_status(status) {
            fields.push(("actionStatus", FmValue::Scalar(action_status)));
        }
        fields.push(("identifier", FmValue::Scalar(&id_str)));
        fields.push(("title", FmValue::Scalar(description)));
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        fields.push(("description", FmValue::Scalar(description)));
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            description,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(progress_dir.join(&filename), content)?;
        written_progress.insert(filename);
        progress_count += 1;
    }
    prune_stale_md(&progress_dir, &written_progress)?;
    counts.insert("progress".to_string(), serde_json::json!(progress_count));

    // Export Patterns
    let mut stmt =
        conn.prepare("SELECT id, uuid, name, description, tags, timestamp, check_kind, check_expr, severity, importance, access_count, last_accessed_at, archived, confidence, last_confirmed_at FROM system_patterns")?;
    let rows = stmt.query_map([], |row| {
        let tags_str: Option<String> = row.get(4)?;
        let tags = match tags_str {
            Some(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
            None => Value::Null,
        };
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "uuid": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?,
            "description": row.get::<_, Option<String>>(3)?,
            "tags": if tags.is_null() { None } else { Some(tags) },
            "timestamp": row.get::<_, String>(5)?,
            "check_kind": row.get::<_, Option<String>>(6)?,
            "check_expr": row.get::<_, Option<String>>(7)?,
            "severity": row.get::<_, String>(8)?,
            "importance": row.get::<_, i64>(9)?,
            "access_count": row.get::<_, i64>(10)?,
            "last_accessed_at": row.get::<_, Option<String>>(11)?,
            "archived": row.get::<_, i64>(12)?,
            "confidence": row.get::<_, f64>(13)?,
            "last_confirmed_at": row.get::<_, Option<String>>(14)?,
        }))
    })?;
    let mut patterns_count = 0;
    let mut written_patterns = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let name = r.get("name").unwrap().as_str().unwrap();
        let tags = tags_list(&r);
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(name)),
        ];
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        if !tags.is_empty() {
            fields.push(("subject", FmValue::List(&tags)));
        }
        if let Some(desc) = opt_str(&r, "description") {
            fields.push(("description", FmValue::Scalar(desc)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            name,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(patterns_dir.join(&filename), content)?;
        written_patterns.insert(filename);
        patterns_count += 1;
    }
    prune_stale_md(&patterns_dir, &written_patterns)?;
    counts.insert("patterns".to_string(), serde_json::json!(patterns_count));

    // Export Custom Data
    let mut stmt = conn.prepare("SELECT id, timestamp, category, key, value FROM custom_data")?;
    let rows = stmt.query_map([], |row| {
        let value_str: String = row.get(4)?;
        let value = serde_json::from_str(&value_str).unwrap_or(Value::String(value_str));
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "timestamp": row.get::<_, String>(1)?,
            "category": row.get::<_, String>(2)?,
            "key": row.get::<_, String>(3)?,
            "value": value,
        }))
    })?;
    let mut custom_count = 0;
    let mut written_custom = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let category = r.get("category").unwrap().as_str().unwrap();
        let key = r.get("key").unwrap().as_str().unwrap();
        let title = format!("{category}:{key}");
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(&title)),
        ];
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        let content = format!(
            "{}# {}:{}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            category,
            key,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(custom_data_dir.join(&filename), content)?;
        written_custom.insert(filename);
        custom_count += 1;
    }
    prune_stale_md(&custom_data_dir, &written_custom)?;
    counts.insert("custom_data".to_string(), serde_json::json!(custom_count));

    // Export Links (manual edges only; derived edges are regenerable).
    // Confirm-origin member_of edges land here too: confirm writes
    // origin='manual' (with provenance source='schema_confirm').
    let mut stmt = conn.prepare("SELECT id, source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, description, timestamp, origin, source FROM context_links WHERE origin = 'manual'")?;
    let rows = stmt.query_map([], |row| {
        let id: i64 = row.get(0)?;
        let source_item_type: String = row.get(1)?;
        let source_item_id: String = row.get(2)?;
        let target_item_type: String = row.get(3)?;
        let target_item_id: String = row.get(4)?;
        let relationship_type: String = row.get(5)?;
        let description: Option<String> = row.get(6)?;
        let timestamp: String = row.get(7)?;
        let origin: String = row.get(8)?;
        let source: Option<String> = row.get(9)?;

        let source_path = if source_item_type == "code" {
            source_item_id
                .parse::<i64>()
                .ok()
                .and_then(|cid| code_paths.get(&cid))
                .map(String::as_str)
        } else {
            None
        };
        let target_path = if target_item_type == "code" {
            target_item_id
                .parse::<i64>()
                .ok()
                .and_then(|cid| code_paths.get(&cid))
                .map(String::as_str)
        } else {
            None
        };

        let mut obj = serde_json::Map::new();
        obj.insert("id".to_string(), serde_json::json!(id));
        obj.insert(
            "source_item_type".to_string(),
            serde_json::json!(source_item_type),
        );
        obj.insert(
            "source_item_id".to_string(),
            serde_json::json!(source_item_id),
        );
        if let Some(p) = source_path {
            obj.insert("source_path".to_string(), serde_json::json!(p));
        }
        obj.insert(
            "target_item_type".to_string(),
            serde_json::json!(target_item_type),
        );
        obj.insert(
            "target_item_id".to_string(),
            serde_json::json!(target_item_id),
        );
        if let Some(p) = target_path {
            obj.insert("target_path".to_string(), serde_json::json!(p));
        }
        obj.insert(
            "relationship_type".to_string(),
            serde_json::json!(relationship_type),
        );
        obj.insert("description".to_string(), serde_json::json!(description));
        obj.insert("timestamp".to_string(), serde_json::json!(timestamp));
        obj.insert("origin".to_string(), serde_json::json!(origin));
        obj.insert("source".to_string(), serde_json::json!(source));
        Ok(Value::Object(obj))
    })?;
    let mut links_count = 0;
    let mut written_links = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let rel = r.get("relationship_type").unwrap().as_str().unwrap();
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(rel)),
        ];
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        if let Some(desc) = opt_str(&r, "description") {
            fields.push(("description", FmValue::Scalar(desc)));
        }
        if let Some(sp) = opt_str(&r, "source_path") {
            fields.push(("source_path", FmValue::Scalar(sp)));
        }
        if let Some(tp) = opt_str(&r, "target_path") {
            fields.push(("target_path", FmValue::Scalar(tp)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            rel,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(links_dir.join(&filename), content)?;
        written_links.insert(filename);
        links_count += 1;
    }
    prune_stale_md(&links_dir, &written_links)?;
    counts.insert("links".to_string(), serde_json::json!(links_count));
    // Export Anchors
    let mut stmt =
        conn.prepare("SELECT id, item_type, item_id, path, timestamp FROM item_anchors")?;
    let rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "item_type": row.get::<_, String>(1)?,
            "item_id": row.get::<_, i64>(2)?,
            "path": row.get::<_, String>(3)?,
            "timestamp": row.get::<_, String>(4)?,
        }))
    })?;
    let mut anchors_count = 0;
    let mut written_anchors = FxHashSet::default();
    for r in rows {
        let r = r?;
        let id = r.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let item_type = r.get("item_type").unwrap().as_str().unwrap();
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(item_type)),
        ];
        if let Some(ts) = opt_str(&r, "timestamp") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            item_type,
            serde_json::to_string_pretty(&r)?
        );
        let filename = format!("{id}.md");
        fs::write(anchors_dir.join(&filename), content)?;
        written_anchors.insert(filename);
        anchors_count += 1;
    }
    prune_stale_md(&anchors_dir, &written_anchors)?;
    counts.insert("anchors".to_string(), serde_json::json!(anchors_count));

    // Export Schemas (spec 0002, AC-11): identity data, not regenerable —
    // re-running detection on the target would mint a new uuid. Each file
    // carries the full row plus its member_of membership, fired
    // suggestion resolutions, and reward telemetry.
    // `schema_candidates` (re-staged by scan) is excluded.
    let mut stmt = conn.prepare(
        "SELECT id, uuid, name, summary, summary_source, status, centroid_json, \
         confidence, importance, access_count, last_accessed_at, last_confirmed_at, \
         created_at, updated_at, kind, kind_reasons_json, statement, scope_json \
         FROM schemas ORDER BY id",
    )?;
    let schema_rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "uuid": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?,
            "statement": row.get::<_, Option<String>>(16)?,
            "summary": row.get::<_, String>(3)?,
            "summary_source": row.get::<_, String>(4)?,
            "scope_json": row.get::<_, String>(17)?,
            "status": row.get::<_, String>(5)?,
            "centroid_json": row.get::<_, String>(6)?,
            "confidence": row.get::<_, f64>(7)?,
            "importance": row.get::<_, f64>(8)?,
            "access_count": row.get::<_, i64>(9)?,
            "last_accessed_at": row.get::<_, Option<String>>(10)?,
            "last_confirmed_at": row.get::<_, Option<String>>(11)?,
            "created_at": row.get::<_, String>(12)?,
            "updated_at": row.get::<_, String>(13)?,
            "kind": row.get::<_, String>(14)?,
            "kind_reasons_json": row.get::<_, String>(15)?,
        }))
    })?;
    let mut link_stmt = conn.prepare(
        "SELECT source_item_type, source_item_id, origin, source FROM context_links \
         WHERE relationship_type = 'member_of' AND target_item_type = 'schema' \
         AND target_item_id = ?1 ORDER BY source_item_type, \
         CAST(source_item_id AS INTEGER)",
    )?;
    let mut sug_stmt = conn.prepare(
        "SELECT ts, item_kind, item_id, fit, status FROM schema_suggestions \
         WHERE schema_id = ?1 ORDER BY item_kind, item_id",
    )?;
    let mut schemas_count = 0;
    let mut written_schemas = FxHashSet::default();
    for row in schema_rows {
        let row = row?;
        let id = row.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        // Membership travels with the schema: member_of edges pointing at it,
        // with the origin that wrote them and the provenance `source`
        // (confirm writes source='schema_confirm'). The generic links export
        // already carries these confirm edges — origin='manual' — so this
        // members array is a fallback; the importer's NOT EXISTS guard
        // against existing links is the actual dedup and is load-bearing.
        let mut members = Vec::new();
        let member_rows = link_stmt.query_map([id], |l| {
            let kind: String = l.get(0)?;
            let mid: String = l.get(1)?;
            let origin: String = l.get(2)?;
            let source: Option<String> = l.get(3)?;
            let code_path = if kind == "code" {
                mid.parse::<i64>()
                    .ok()
                    .and_then(|cid| code_paths.get(&cid))
                    .map(String::as_str)
            } else {
                None
            };
            let mut obj = serde_json::Map::new();
            obj.insert("kind".to_string(), serde_json::json!(kind));
            obj.insert("id".to_string(), serde_json::json!(mid));
            if let Some(p) = code_path {
                obj.insert("path".to_string(), serde_json::json!(p));
            }
            obj.insert("origin".to_string(), serde_json::json!(origin));
            obj.insert("source".to_string(), serde_json::json!(source));
            Ok(Value::Object(obj))
        })?;
        for m in member_rows {
            members.push(m?);
        }

        let mut suggestions = Vec::new();
        let sug_rows = sug_stmt.query_map([id], |s| {
            Ok(serde_json::json!({
                "ts": s.get::<_, String>(0)?,
                "item_kind": s.get::<_, String>(1)?,
                "item_id": s.get::<_, i64>(2)?,
                "fit": s.get::<_, f64>(3)?,
                "status": s.get::<_, String>(4)?,
            }))
        })?;
        for s in sug_rows {
            suggestions.push(s?);
        }

        let mut row = row;
        row["members"] = Value::Array(members);
        row["suggestions"] = Value::Array(suggestions);

        let name = row.get("name").unwrap().as_str().unwrap();
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(name)),
        ];
        if let Some(ts) = opt_str(&row, "created_at") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            name,
            serde_json::to_string_pretty(&row)?
        );
        let filename = format!("{id}.md");
        fs::write(schemas_dir.join(&filename), content)?;
        written_schemas.insert(filename);
        schemas_count += 1;
    }
    prune_stale_md(&schemas_dir, &written_schemas)?;
    counts.insert("schemas".to_string(), serde_json::json!(schemas_count));

    // Export Schema Proposals (spec 0007, AC-10): pending, confirmed, and
    // rejected proposals travel with their evidence snapshots and schema_id
    // linkage so `origin` and territory checks survive export/import.
    let mut stmt = conn.prepare(
        "SELECT id, uuid, name, statement, summary, scope_json, members_json, \
         contrary_json, evidence_json, source_kind, source_ref, lens, session, status, \
         decision_note, schema_id, created_at, decided_at \
         FROM schema_proposals ORDER BY id ASC",
    )?;
    let proposal_rows = stmt.query_map([], |row| {
        Ok(serde_json::json!({
            "id": row.get::<_, i64>(0)?,
            "uuid": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?,
            "statement": row.get::<_, String>(3)?,
            "summary": row.get::<_, String>(4)?,
            "scope_json": row.get::<_, String>(5)?,
            "members_json": row.get::<_, String>(6)?,
            "contrary_json": row.get::<_, String>(7)?,
            "evidence_json": row.get::<_, String>(8)?,
            "source_kind": row.get::<_, String>(9)?,
            "source_ref": row.get::<_, Option<String>>(10)?,
            "lens": row.get::<_, Option<String>>(11)?,
            "session": row.get::<_, Option<String>>(12)?,
            "status": row.get::<_, String>(13)?,
            "decision_note": row.get::<_, Option<String>>(14)?,
            "schema_id": row.get::<_, Option<i64>>(15)?,
            "created_at": row.get::<_, String>(16)?,
            "decided_at": row.get::<_, Option<String>>(17)?,
        }))
    })?;
    let mut proposals_count = 0;
    let mut written_proposals = FxHashSet::default();
    for row in proposal_rows {
        let row = row?;
        let id = row.get("id").unwrap().as_i64().unwrap();
        let id_str = id.to_string();
        let name = row.get("name").unwrap().as_str().unwrap();
        let mut fields = vec![
            ("identifier", FmValue::Scalar(&id_str)),
            ("title", FmValue::Scalar(name)),
        ];
        if let Some(ts) = opt_str(&row, "created_at") {
            fields.push(("created", FmValue::Scalar(ts)));
        }
        if let Some(stmt_text) = opt_str(&row, "statement") {
            fields.push(("description", FmValue::Scalar(stmt_text)));
        }
        let content = format!(
            "{}# {}\n\n```json\n{}\n```\n",
            yaml_frontmatter(&fields),
            name,
            serde_json::to_string_pretty(&row)?
        );
        let filename = format!("{id}.md");
        fs::write(schema_proposals_dir.join(&filename), content)?;
        written_proposals.insert(filename);
        proposals_count += 1;
    }
    prune_stale_md(&schema_proposals_dir, &written_proposals)?;
    counts.insert(
        "schema_proposals".to_string(),
        serde_json::json!(proposals_count),
    );

    // Reward telemetry (AC-11 "telemetry intact"): the rolling-window
    // table is bounded, so the whole thing exports as one file.
    let mut stmt = conn.prepare(
        "SELECT ts, cmd, arg, node_kind, node_id FROM retrieval_surfaces ORDER BY rowid",
    )?;
    let surface_rows = stmt.query_map([], |r| {
        let ts: String = r.get(0)?;
        let cmd: String = r.get(1)?;
        let arg: Option<String> = r.get(2)?;
        let node_kind: String = r.get(3)?;
        let node_id: i64 = r.get(4)?;
        let mut obj = serde_json::Map::new();
        obj.insert("ts".to_string(), serde_json::json!(ts));
        obj.insert("cmd".to_string(), serde_json::json!(cmd));
        obj.insert("arg".to_string(), serde_json::json!(arg));
        obj.insert("node_kind".to_string(), serde_json::json!(node_kind));
        obj.insert("node_id".to_string(), serde_json::json!(node_id));
        if node_kind == "code" {
            if let Some(p) = code_paths.get(&node_id).map(String::as_str) {
                obj.insert("path".to_string(), serde_json::json!(p));
            }
        }
        Ok(Value::Object(obj))
    })?;
    let mut surfaces: Vec<Value> = Vec::new();
    for r in surface_rows {
        surfaces.push(r?);
    }
    fs::write(
        schemas_dir.join("retrieval_surfaces.json"),
        serde_json::to_string_pretty(&surfaces)?,
    )?;

    let manifest = serde_json::json!({
        "exported_at": Utc::now().to_rfc3339(),
        "counts": counts,
    });
    fs::write(
        path.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    Ok(serde_json::json!({
        "path": path.display().to_string(),
        "counts": counts,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn yaml_scalar_borrows_clean_strings_and_quotes_keywords_case_insensitively() {
        assert!(matches!(yaml_scalar("CreativeWork"), Cow::Borrowed(_)));
        assert!(matches!(
            yaml_scalar("2026-10-01T00:00:00Z"),
            Cow::Borrowed(_)
        ));

        for kw in [
            "true", "TRUE", "False", "yes", "YES", "No", "On", "OFF", "null", "NULL", "~", ".NaN",
            ".Inf",
        ] {
            let rendered = yaml_scalar(kw);
            assert!(
                matches!(rendered, Cow::Owned(_)),
                "keyword {kw} must be quoted"
            );
            assert_eq!(rendered.as_ref(), format!("\"{kw}\""));
        }

        assert_eq!(yaml_scalar("42").as_ref(), "\"42\"");
        assert_eq!(yaml_scalar("When x: y").as_ref(), "\"When x: y\"");
    }

    #[test]
    fn prune_stale_md_removes_unlisted_markdown_but_keeps_json_files() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("1.md"), "live").unwrap();
        fs::write(dir.join("2.md"), "stale").unwrap();
        fs::write(dir.join("retrieval_surfaces.json"), "[]").unwrap();
        fs::write(dir.join("manifest.json"), "{}").unwrap();

        let mut written = FxHashSet::default();
        written.insert("1.md".to_string());
        prune_stale_md(dir, &written).unwrap();

        assert!(dir.join("1.md").exists());
        assert!(!dir.join("2.md").exists(), "stale 2.md must be pruned");
        assert!(dir.join("retrieval_surfaces.json").exists());
        assert!(dir.join("manifest.json").exists());
    }
}
