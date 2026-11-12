use crate::cli::{PrCmd, RefItemType};
use crate::ops::git;
use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub fn resolve_pr_url(value: &str, root: Option<&Path>) -> Result<String> {
    if value.starts_with("http://") || value.starts_with("https://") {
        return Ok(value.to_string());
    }
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) {
        let root = root.ok_or_else(|| {
            anyhow::anyhow!(
                "PR number resolution needs a workspace: pass --workspace <dir> or keep the database at <dir>/engrams/context.db"
            )
        })?;
        let base = git::origin_base(root)?;
        let host_lower = base.to_lowercase();
        if host_lower.contains("github") {
            Ok(format!("{}/pull/{}", base, value))
        } else if host_lower.contains("gitlab") {
            Ok(format!("{}/-/merge_requests/{}", base, value))
        } else if host_lower.contains("bitbucket") {
            Ok(format!("{}/pull-requests/{}", base, value))
        } else {
            let host = base
                .strip_prefix("https://")
                .and_then(|s| s.split('/').next())
                .unwrap_or(&base);
            anyhow::bail!(
                "cannot derive PR URL for host '{}': pass the full URL",
                host
            );
        }
    } else {
        anyhow::bail!(
            "invalid --pr value '{}': pass a PR number or full URL",
            value
        );
    }
}

pub fn attach(
    conn: &Connection,
    item_type: &str,
    item_id: i64,
    urls: &[String],
) -> Result<Vec<String>> {
    let source_item_id = item_id.to_string();
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    for url in urls {
        let exists: bool = conn.query_row(
            "SELECT count(*) FROM context_links WHERE source_item_type = ?1 AND source_item_id = ?2 AND target_item_type = 'pr' AND target_item_id = ?3",
            params![item_type, source_item_id, url],
            |row| row.get(0),
        )?;
        if !exists {
            conn.execute(
                "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, description, timestamp) \
                 VALUES (?1, ?2, 'pr', ?3, 'implemented_in', NULL, ?4)",
                params![item_type, source_item_id, url, timestamp],
            )?;
        }
    }
    pr_urls_for(conn, item_type, item_id)
}

pub fn pr_urls_for(conn: &Connection, item_type: &str, item_id: i64) -> Result<Vec<String>> {
    let source_item_id = item_id.to_string();
    let mut stmt = conn.prepare(
        "SELECT DISTINCT target_item_id FROM context_links WHERE source_item_type=?1 AND source_item_id=?2 AND target_item_type='pr' ORDER BY id ASC"
    )?;
    let rows = stmt.query_map(params![item_type, source_item_id], |row| row.get(0))?;
    let mut urls = Vec::new();
    for r in rows {
        urls.push(r?);
    }
    Ok(urls)
}

pub fn pr_urls_map(conn: &Connection, item_type: &str) -> Result<HashMap<i64, Vec<String>>> {
    let mut stmt = conn.prepare(
        "SELECT source_item_id, target_item_id FROM context_links WHERE source_item_type=?1 AND target_item_type='pr' ORDER BY id ASC"
    )?;
    let rows = stmt.query_map(params![item_type], |row| {
        let sid_str: String = row.get(0)?;
        let tid: String = row.get(1)?;
        let sid = sid_str.parse::<i64>().unwrap_or(0);
        Ok((sid, tid))
    })?;
    let mut map = HashMap::new();
    for r in rows {
        let (sid, tid) = r?;
        if sid > 0 {
            map.entry(sid).or_insert_with(Vec::new).push(tid);
        }
    }
    Ok(map)
}

pub fn pr_urls_for_ids(
    conn: &Connection,
    item_type: &str,
    ids: &[i64],
) -> Result<HashMap<i64, Vec<String>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let id_strs: Vec<String> = ids.iter().map(i64::to_string).collect();
    let placeholders = crate::ops::sql_placeholders(id_strs.len());
    let sql = format!(
        "SELECT source_item_id, target_item_id FROM context_links \
         WHERE source_item_type = ? AND source_item_id IN ({placeholders}) AND target_item_type = 'pr' \
         ORDER BY id ASC"
    );
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(id_strs.len() + 1);
    params.push(&item_type);
    for s in &id_strs {
        params.push(s);
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        let sid_str = row.get_ref(0)?.as_str()?;
        let sid = sid_str.parse::<i64>().unwrap_or(0);
        let tid: String = row.get(1)?;
        Ok((sid, tid))
    })?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::with_capacity(ids.len());
    for r in rows {
        let (sid, tid) = r?;
        if sid > 0 {
            let entry = map.entry(sid).or_default();
            if !entry.contains(&tid) {
                entry.push(tid);
            }
        }
    }
    Ok(map)
}

fn ref_item_exists(conn: &Connection, item_type: &RefItemType, id: i64) -> Result<bool> {
    let table = match item_type {
        RefItemType::Decision => "decisions",
        RefItemType::ProgressEntry => "progress_entries",
        RefItemType::SystemPattern => "system_patterns",
    };
    let count: i64 = conn.query_row(
        &format!("SELECT count(*) FROM {} WHERE id = ?", table),
        params![id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub fn handle(conn: &Connection, cmd: PrCmd, root: Option<&Path>) -> Result<Value> {
    match cmd {
        PrCmd::Add { item_type, id, prs } => {
            if !ref_item_exists(conn, &item_type, id)? {
                anyhow::bail!("{} {} does not exist", item_type.as_str(), id);
            }
            let mut resolved = Vec::new();
            for pr in prs {
                resolved.push(resolve_pr_url(&pr, root)?);
            }
            let urls = attach(conn, item_type.as_str(), id, &resolved)?;
            Ok(serde_json::to_value(urls)?)
        }
        PrCmd::List { item_type, id } => {
            if !ref_item_exists(conn, &item_type, id)? {
                anyhow::bail!("{} {} does not exist", item_type.as_str(), id);
            }
            let mut stmt = conn.prepare(
                "SELECT target_item_id, timestamp FROM context_links \
                 WHERE source_item_type = ?1 AND source_item_id = ?2 AND target_item_type = 'pr' \
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![item_type.as_str(), id.to_string()], |row| {
                let url: String = row.get(0)?;
                let timestamp: String = row.get(1)?;
                Ok(serde_json::json!({
                    "url": url,
                    "timestamp": timestamp,
                }))
            })?;
            let mut list = Vec::new();
            for r in rows {
                list.push(r?);
            }
            Ok(Value::Array(list))
        }
        PrCmd::Remove { item_type, id, url } => {
            if !ref_item_exists(conn, &item_type, id)? {
                anyhow::bail!("{} {} does not exist", item_type.as_str(), id);
            }
            let target_url = if !url.is_empty() && url.chars().all(|c| c.is_ascii_digit()) {
                resolve_pr_url(&url, root)?
            } else {
                resolve_pr_url(&url, root).unwrap_or_else(|_| url.clone())
            };
            let count = conn.execute(
                "DELETE FROM context_links \
                 WHERE source_item_type = ?1 AND source_item_id = ?2 AND target_item_type = 'pr' AND target_item_id = ?3",
                params![item_type.as_str(), id.to_string(), target_url],
            )?;
            if count == 0 {
                anyhow::bail!(
                    "pr url '{}' is not attached to {} {}",
                    url,
                    item_type.as_str(),
                    id
                );
            }
            Ok(serde_json::json!({
                "deleted": true,
                "url": target_url,
            }))
        }
        PrCmd::Find { pr } => {
            let url = resolve_pr_url(&pr, root)?;
            let suffix = format!("%/{}", url.rsplit('/').next().unwrap_or(&url));
            let mut stmt = conn.prepare(
                "SELECT source_item_type, source_item_id, timestamp FROM context_links \
                 WHERE target_item_type = 'pr' AND (target_item_id = ?1 OR target_item_id LIKE ?2) \
                 ORDER BY id ASC",
            )?;
            let rows = stmt
                .query_map(params![url, suffix], |row| {
                    Ok(serde_json::json!({
                        "type": row.get::<_, String>(0)?,
                        "id": row.get::<_, String>(1)?,
                        "attached_at": row.get::<_, String>(2)?,
                    }))
                })?
                .filter_map(|r| r.ok())
                .collect::<Vec<_>>();
            Ok(serde_json::json!({ "pr": url, "referenced_by": rows }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_urls_for_ids_handles_empty_and_multi_id_batches() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::schema::SCHEMA).unwrap();

        assert!(pr_urls_for_ids(&conn, "decision", &[]).unwrap().is_empty());

        attach(
            &conn,
            "decision",
            1,
            &[
                "https://github.com/org/repo/pull/10".to_string(),
                "https://github.com/org/repo/pull/11".to_string(),
            ],
        )
        .unwrap();
        attach(
            &conn,
            "decision",
            2,
            &["https://github.com/org/repo/pull/20".to_string()],
        )
        .unwrap();
        attach(
            &conn,
            "system_pattern",
            1,
            &["https://github.com/org/repo/pull/99".to_string()],
        )
        .unwrap();

        let map = pr_urls_for_ids(&conn, "decision", &[1, 2, 3]).unwrap();
        assert_eq!(
            map.get(&1),
            Some(&vec![
                "https://github.com/org/repo/pull/10".to_string(),
                "https://github.com/org/repo/pull/11".to_string()
            ])
        );
        assert_eq!(
            map.get(&2),
            Some(&vec!["https://github.com/org/repo/pull/20".to_string()])
        );
        assert!(!map.contains_key(&3));
    }
}
