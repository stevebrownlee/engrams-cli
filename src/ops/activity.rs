use anyhow::Result;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::str::FromStr;

use crate::cli::ActivityArgs;
use crate::models::{CustomData, Decision, Progress};

pub fn handle(conn: &Connection, args: ActivityArgs) -> Result<Value> {
    let now = Utc::now();
    let cutoff = if let Some(since) = args.since {
        DateTime::<Utc>::from_str(&since)?.to_rfc3339_opts(SecondsFormat::Secs, true)
    } else {
        (now - Duration::hours(args.hours)).to_rfc3339_opts(SecondsFormat::Secs, true)
    };

    let limit = args.limit_per_type;
    let cap = if limit > 0 { limit as usize } else { 32 };

    let mut decisions = Vec::with_capacity(cap);
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM decisions WHERE timestamp >= ? AND archived = 0 ORDER BY timestamp DESC LIMIT ?",
            crate::models::DECISION_COLS
        ))?;
        let rows = stmt.query_map(params![cutoff, limit], Decision::from_row)?;
        for r in rows {
            decisions.push(r?);
        }
    }

    let mut progress = Vec::with_capacity(cap);
    {
        let mut stmt = conn.prepare("SELECT id, timestamp, status, description, parent_id, commit_sha FROM progress_entries WHERE timestamp >= ? ORDER BY timestamp DESC LIMIT ?")?;
        let rows = stmt.query_map(params![cutoff, limit], |row| {
            Ok(Progress {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                status: row.get(2)?,
                description: row.get(3)?,
                parent_id: row.get(4)?,
                commit_sha: row.get(5)?,
            })
        })?;
        for r in rows {
            progress.push(r?);
        }
    }

    let mut patterns = Vec::with_capacity(cap);
    {
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM system_patterns WHERE timestamp >= ? AND archived = 0 ORDER BY timestamp DESC LIMIT ?",
            crate::ops::pattern::PATTERN_COLS
        ))?;
        let rows = stmt.query_map(params![cutoff, limit], |row| {
            crate::ops::pattern::parse_pattern_row_at(row, now)
        })?;
        for r in rows {
            patterns.push(r?);
        }
    }

    let mut custom_data: Vec<CustomData> = Vec::with_capacity(cap);
    {
        let mut stmt = conn.prepare("SELECT id, timestamp, category, key, value FROM custom_data WHERE timestamp >= ? ORDER BY timestamp DESC LIMIT ?")?;
        let rows = stmt.query_map(params![cutoff, limit], crate::ops::custom::parse_custom_row)?;
        for r in rows {
            custom_data.push(r?);
        }
    }

    Ok(serde_json::json!({
        "since": cutoff,
        "decisions": decisions,
        "progress": progress,
        "patterns": patterns,
        "custom_data": custom_data
    }))
}
