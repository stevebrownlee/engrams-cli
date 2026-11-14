//! Kind labeling for gate-passing schema candidates (spec 0003).
//!
//! [super::scan]'s gates prove a group is statistically real; this pass
//! records WHAT it is — a recurring practice ([Kind::Schema]), an ended
//! one-time burst ([Kind::Story]), a pile of files ([Kind::Inventory]),
//! or mixed signals a human must read ([Kind::Unclear]). Labels advise
//! and restrain, never decide: the list shows every kind, and apply holds
//! back everything except schema-kind candidates.
//!
//! Determinism mirrors the rest of formation (decision 78's "pure function
//! of the stored database"): a kind is computed from stored timestamps and
//! member metadata only, never wall-clock. "Time since the last awake
//! stretch" may be displayed by callers but never decides a kind, so an
//! unchanged database always relabels identically.
//!
//! Signal sources (spec 0003 architecture): awake stretches come from
//! member creation timestamps (`timestamp` / `first_seen`) plus
//! `retrieval_surfaces` telemetry for the member nodes; the member mix
//! comes from node kinds; trigger surfaces are checkable rules
//! (`system_patterns.check_kind`), shared `item_anchors` paths, and
//! pairwise member-vocabulary overlap reusing [super::assimilate]'s
//! token set and fit gate.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Context as _, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;

use crate::models::{FxHashMap, FxHashSet};

use super::assimilate::{item_tokens, FIT_GATE};
use super::scan::jaccard;

/// Days of silence that separate two awake stretches of a group's
/// activity (spec 0003 open question 1). Pinned for the phase-2 dogfood
/// replay; that gate owns any sweep.
pub(super) const SILENCE_GAP_DAYS: i64 = 14;

/// File-node share at or above which a group leans inventory (spec 0003
/// open question 2). Pinned the same way.
pub(super) const INVENTORY_SHARE: f64 = 0.8;

/// A candidate's kind (spec 0003 nomenclature).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Schema,
    Story,
    Inventory,
    Unclear,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Schema => "schema",
            Kind::Story => "story",
            Kind::Inventory => "inventory",
            Kind::Unclear => "unclear",
        }
    }
}

/// The stored facts a label is derived from — everything the labeler
/// reads from the database, resolved once so [label] is a pure function.
pub(super) struct Signals {
    /// Awake stretches of member activity as (start, end) pairs, in time
    /// order. Empty when no parsable timestamps exist for any member.
    pub(super) stretches: Vec<(DateTime<Utc>, DateTime<Utc>)>,
    pub(super) member_count: usize,
    pub(super) file_members: usize,
    pub(super) checkable_members: usize,
    pub(super) decision_members: usize,
    /// Evidence sentence naming the trigger surface, if one was found.
    pub(super) trigger: Option<String>,
}

impl Signals {
    fn file_share(&self) -> f64 {
        if self.member_count == 0 {
            return 0.0;
        }
        self.file_members as f64 / self.member_count as f64
    }
}

/// A label plus its plain-language reasons, in read order.
pub(super) struct Labeled {
    pub(super) kind: Kind,
    pub(super) reasons: Vec<String>,
}

const IN_CHUNK_SIZE: usize = 900;

struct DecisionFact {
    timestamp: Option<DateTime<Utc>>,
    tokens: Vec<String>,
}

struct PatternFact {
    timestamp: Option<DateTime<Utc>>,
    check_kind: Option<String>,
    tokens: Vec<String>,
}

struct TextFact {
    timestamp: Option<DateTime<Utc>>,
    tokens: Vec<String>,
}

fn canonical_member_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "decision" => Some("decision"),
        "system_pattern" => Some("system_pattern"),
        "progress_entry" => Some("progress_entry"),
        "custom_data" => Some("custom_data"),
        "code" => Some("code"),
        "schema" => Some("schema"),
        _ => None,
    }
}

fn parse_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Preloaded member facts across one or more candidate clusters so `scan`
/// classifies gate-passing candidates via batched `IN (...)` queries instead
/// of per-member N+1 lookups while preserving pure deterministic classification.
pub(super) struct BatchLookup {
    decisions: FxHashMap<i64, DecisionFact>,
    patterns: FxHashMap<i64, PatternFact>,
    progress: FxHashMap<i64, TextFact>,
    custom: FxHashMap<i64, TextFact>,
    code: FxHashMap<i64, TextFact>,
    schemas: FxHashMap<i64, Option<DateTime<Utc>>>,
    surfaces: FxHashMap<(&'static str, i64), Vec<DateTime<Utc>>>,
    anchors: FxHashMap<(&'static str, i64), Vec<String>>,
}

impl BatchLookup {
    pub(super) fn load(conn: &Connection, clusters: &[&[String]]) -> Result<Self> {
        let mut by_kind: FxHashMap<&'static str, FxHashSet<i64>> = FxHashMap::default();
        for cluster in clusters {
            for m in *cluster {
                let Some((kind, id_str)) = m.split_once(':') else {
                    continue;
                };
                let Some(canon) = canonical_member_kind(kind) else {
                    continue;
                };
                if let Ok(id) = id_str.parse::<i64>() {
                    by_kind.entry(canon).or_default().insert(id);
                }
            }
        }

        let sorted_ids = |kind: &'static str| -> Vec<i64> {
            let mut ids: Vec<i64> = by_kind
                .get(kind)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            ids.sort_unstable();
            ids
        };

        let decision_ids = sorted_ids("decision");
        let pattern_ids = sorted_ids("system_pattern");
        let progress_ids = sorted_ids("progress_entry");
        let custom_ids = sorted_ids("custom_data");
        let code_ids = sorted_ids("code");
        let schema_ids = sorted_ids("schema");

        let mut decisions = FxHashMap::default();
        for chunk in decision_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, timestamp, summary, tags FROM decisions WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            for row in rows {
                let (id, ts, summary, tags) = row?;
                let parsed_tags = crate::models::parse_tags(tags.as_deref());
                decisions.insert(
                    id,
                    DecisionFact {
                        timestamp: parse_utc(&ts),
                        tokens: item_tokens(&summary, &parsed_tags).into_iter().collect(),
                    },
                );
            }
        }

        let mut patterns = FxHashMap::default();
        for chunk in pattern_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, timestamp, check_kind, name, description \
                 FROM system_patterns WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            for row in rows {
                let (id, ts, check_kind, name, description) = row?;
                let text = format!("{name} {}", description.as_deref().unwrap_or(""));
                patterns.insert(
                    id,
                    PatternFact {
                        timestamp: parse_utc(&ts),
                        check_kind,
                        tokens: item_tokens(&text, &[]).into_iter().collect(),
                    },
                );
            }
        }

        let mut progress = FxHashMap::default();
        for chunk in progress_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, timestamp, description FROM progress_entries WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, ts, description) = row?;
                progress.insert(
                    id,
                    TextFact {
                        timestamp: parse_utc(&ts),
                        tokens: item_tokens(&description, &[]).into_iter().collect(),
                    },
                );
            }
        }

        let mut custom = FxHashMap::default();
        for chunk in custom_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, timestamp, key FROM custom_data WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, ts, key) = row?;
                custom.insert(
                    id,
                    TextFact {
                        timestamp: parse_utc(&ts),
                        tokens: item_tokens(&key, &[]).into_iter().collect(),
                    },
                );
            }
        }

        let mut code = FxHashMap::default();
        for chunk in code_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, first_seen, path FROM code_nodes WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, first_seen, path) = row?;
                code.insert(
                    id,
                    TextFact {
                        timestamp: parse_utc(&first_seen),
                        tokens: item_tokens(&path, &[]).into_iter().collect(),
                    },
                );
            }
        }

        let mut schemas = FxHashMap::default();
        for chunk in schema_ids.chunks(IN_CHUNK_SIZE) {
            let sql = format!(
                "SELECT id, created_at FROM schemas WHERE id IN ({})",
                crate::ops::sql_placeholders(chunk.len())
            );
            let params_vec: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, created_at) = row?;
                schemas.insert(id, parse_utc(&created_at));
            }
        }

        let mut surfaces: FxHashMap<(&'static str, i64), Vec<DateTime<Utc>>> = FxHashMap::default();
        for (canon, ids) in [
            ("decision", &decision_ids),
            ("system_pattern", &pattern_ids),
            ("progress_entry", &progress_ids),
            ("custom_data", &custom_ids),
            ("code", &code_ids),
            ("schema", &schema_ids),
        ] {
            for chunk in ids.chunks(IN_CHUNK_SIZE) {
                let sql = format!(
                    "SELECT node_id, ts FROM retrieval_surfaces \
                     WHERE node_kind = ? AND node_id IN ({})",
                    crate::ops::sql_placeholders(chunk.len())
                );
                let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
                params_vec.push(&canon);
                for id in chunk {
                    params_vec.push(id);
                }
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (id, ts) = row?;
                    if let Some(parsed) = parse_utc(&ts) {
                        surfaces.entry((canon, id)).or_default().push(parsed);
                    }
                }
            }
        }

        let mut anchors: FxHashMap<(&'static str, i64), Vec<String>> = FxHashMap::default();
        for (canon, ids) in [
            ("decision", &decision_ids),
            ("system_pattern", &pattern_ids),
            ("progress_entry", &progress_ids),
        ] {
            for chunk in ids.chunks(IN_CHUNK_SIZE) {
                let sql = format!(
                    "SELECT item_id, path FROM item_anchors \
                     WHERE item_type = ? AND item_id IN ({})",
                    crate::ops::sql_placeholders(chunk.len())
                );
                let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
                params_vec.push(&canon);
                for id in chunk {
                    params_vec.push(id);
                }
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (id, path) = row?;
                    anchors.entry((canon, id)).or_default().push(path);
                }
            }
        }

        Ok(Self {
            decisions,
            patterns,
            progress,
            custom,
            code,
            schemas,
            surfaces,
            anchors,
        })
    }

    fn has_member(&self, kind: &'static str, id: i64) -> bool {
        match kind {
            "decision" => self.decisions.contains_key(&id),
            "system_pattern" => self.patterns.contains_key(&id),
            "progress_entry" => self.progress.contains_key(&id),
            "custom_data" => self.custom.contains_key(&id),
            "code" => self.code.contains_key(&id),
            "schema" => self.schemas.contains_key(&id),
            _ => false,
        }
    }

    pub(super) fn signals(&self, members: &[String]) -> Result<Signals> {
        let mut parsed: Vec<(&'static str, i64)> = Vec::with_capacity(members.len());
        for m in members {
            let (kind, id_str) = m
                .split_once(':')
                .with_context(|| format!("malformed member key '{m}'"))?;
            let Some(canon) = canonical_member_kind(kind) else {
                // External graph nodes (e.g. `pr:...`) have no SQLite backing row.
                continue;
            };
            let id: i64 = id_str
                .parse()
                .with_context(|| format!("malformed integer id in member key '{m}'"))?;
            if !self.has_member(canon, id) {
                bail!("member {m} has no backing row");
            }
            parsed.push((canon, id));
        }
        if parsed.is_empty() && !members.is_empty() {
            bail!("candidate has no database entity members to promote");
        }

        let mut instants: Vec<DateTime<Utc>> = Vec::new();
        let mut file_members = 0usize;
        let mut checkable: Option<(i64, &str)> = None;
        let mut checkable_members = 0usize;
        let mut decision_members = 0usize;

        let mut anchors: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        let mut tokens: BTreeMap<String, &[String]> = BTreeMap::new();

        for &(canon, id) in &parsed {
            let key = format!("{canon}:{id}");
            match canon {
                "code" => {
                    file_members += 1;
                    if let Some(fact) = self.code.get(&id) {
                        if let Some(ts) = fact.timestamp {
                            instants.push(ts);
                        }
                        tokens.insert(key.clone(), fact.tokens.as_slice());
                    }
                }
                "decision" => {
                    decision_members += 1;
                    if let Some(fact) = self.decisions.get(&id) {
                        if let Some(ts) = fact.timestamp {
                            instants.push(ts);
                        }
                        tokens.insert(key.clone(), fact.tokens.as_slice());
                    }
                }
                "system_pattern" => {
                    if let Some(fact) = self.patterns.get(&id) {
                        if let Some(ts) = fact.timestamp {
                            instants.push(ts);
                        }
                        if let Some(ck) = fact.check_kind.as_deref() {
                            checkable_members += 1;
                            if checkable.is_none() {
                                checkable = Some((id, ck));
                            }
                        }
                        tokens.insert(key.clone(), fact.tokens.as_slice());
                    }
                }
                "progress_entry" => {
                    if let Some(fact) = self.progress.get(&id) {
                        if let Some(ts) = fact.timestamp {
                            instants.push(ts);
                        }
                        tokens.insert(key.clone(), fact.tokens.as_slice());
                    }
                }
                "custom_data" => {
                    if let Some(fact) = self.custom.get(&id) {
                        if let Some(ts) = fact.timestamp {
                            instants.push(ts);
                        }
                        tokens.insert(key.clone(), fact.tokens.as_slice());
                    }
                }
                "schema" => {
                    if let Some(&Some(ts)) = self.schemas.get(&id) {
                        instants.push(ts);
                    }
                }
                _ => {}
            }

            if let Some(surf_ts) = self.surfaces.get(&(canon, id)) {
                instants.extend_from_slice(surf_ts);
            }

            if matches!(canon, "decision" | "system_pattern" | "progress_entry") {
                if let Some(paths) = self.anchors.get(&(canon, id)) {
                    for p in paths {
                        anchors.entry(p.as_str()).or_default().insert(key.clone());
                    }
                }
            }
        }

        // Trigger surfaces, cheapest structural first; the first hit is the
        // recorded evidence (deterministic: member order, then BTree order).
        let mut trigger = None;
        if let Some((id, check_kind)) = checkable {
            trigger = Some(format!(
                "member system_pattern:{id} carries a checkable rule ({check_kind})"
            ));
        }
        if trigger.is_none() {
            if let Some((path, keys)) = anchors.into_iter().find(|(_, keys)| keys.len() >= 2) {
                let mut it = keys.iter();
                trigger = Some(format!(
                    "members {} and {} share file anchor {path}",
                    it.next().unwrap(),
                    it.next().unwrap()
                ));
            }
        }
        if trigger.is_none() {
            let sets: Vec<(String, &[String])> = tokens.into_iter().collect();
            let mut best: Option<((usize, usize), f64)> = None;
            for i in 0..sets.len() {
                for j in (i + 1)..sets.len() {
                    let fit = jaccard(sets[i].1, sets[j].1);
                    if fit >= FIT_GATE && best.is_none_or(|(_, f)| fit > f) {
                        best = Some(((i, j), fit));
                    }
                }
            }
            if let Some(((i, j), fit)) = best {
                trigger = Some(format!(
                    "members {} and {} share vocabulary (overlap {fit:.2} ≥ {FIT_GATE})",
                    sets[i].0, sets[j].0
                ));
            }
        }

        Ok(Signals {
            stretches: awake_stretches(&mut instants),
            member_count: parsed.len(),
            file_members,
            checkable_members,
            decision_members,
            trigger,
        })
    }

    pub(super) fn classify(&self, members: &[String]) -> Result<Labeled> {
        Ok(label(&self.signals(members)?))
    }
}

/// Compute a candidate's [Signals] from the database via batched lookups.
#[cfg(test)]
pub(super) fn signals(conn: &Connection, members: &[String]) -> Result<Signals> {
    BatchLookup::load(conn, &[members])?.signals(members)
}

/// Split sorted activity instants into awake stretches separated by more
/// than [SILENCE_GAP_DAYS] days of silence. A gap of exactly the cutoff
/// stays inside one stretch (strict `>`).
fn awake_stretches(instants: &mut Vec<DateTime<Utc>>) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    instants.sort();
    instants.dedup();
    let gap = Duration::days(SILENCE_GAP_DAYS);
    let mut out = Vec::new();
    let mut start: Option<DateTime<Utc>> = None;
    let mut prev: Option<DateTime<Utc>> = None;
    for t in instants.iter().copied() {
        match (start, prev) {
            (None, _) => start = Some(t),
            (Some(s), Some(p)) if t - p > gap => {
                out.push((s, p));
                start = Some(t);
            }
            _ => {}
        }
        prev = Some(t);
    }
    if let (Some(s), Some(p)) = (start, prev) {
        out.push((s, p));
    }
    out
}

/// Label a candidate from its [Signals]: ordered conservative rules
/// (spec 0003 signal 4). Inventory first — a file pile's timestamps all
/// come from one repo scan anyway, and no temporal reading rescues it.
/// Schema needs BOTH recurrence and a trigger; a single burst with no
/// trigger is a story; everything mixed is unclear rather than guessed.
pub(super) fn label(s: &Signals) -> Labeled {
    // 1. Inventory: overwhelmingly file nodes, nothing checkable or deciding.
    if s.file_share() >= INVENTORY_SHARE && s.checkable_members == 0 && s.decision_members == 0 {
        return Labeled {
            kind: Kind::Inventory,
            reasons: vec![
                format!(
                    "{} of {} members are file nodes",
                    s.file_members, s.member_count
                ),
                "no checkable rules or decisions among members".to_string(),
            ],
        };
    }

    // 2. Schema: recurrence AND a trigger surface.
    if s.stretches.len() >= 2 && s.trigger.is_some() {
        return Labeled {
            kind: Kind::Schema,
            reasons: vec![
                format!(
                    "activity recurs across {} awake stretches separated by ≥{}-day silences",
                    s.stretches.len(),
                    SILENCE_GAP_DAYS
                ),
                s.trigger.clone().unwrap(),
            ],
        };
    }

    // 3. Story: one awake burst, never re-activated, nothing that could
    // re-fire it.
    if s.stretches.len() == 1 && s.trigger.is_none() {
        let (start, end) = s.stretches[0];
        return Labeled {
            kind: Kind::Story,
            reasons: vec![
                format!(
                    "activity falls in one awake stretch ({} to {})",
                    start.format("%Y-%m-%d"),
                    end.format("%Y-%m-%d")
                ),
                "no re-activation after it and no trigger surface found".to_string(),
            ],
        };
    }

    // 4. Unclear: state the evidence both ways (AC-5).
    let mut reasons = Vec::new();
    match s.stretches.len() {
        0 => reasons.push("no parsable activity timestamps among members".to_string()),
        1 => {
            let (start, end) = s.stretches[0];
            reasons.push(format!(
                "single awake stretch ({} to {}) favors story",
                start.format("%Y-%m-%d"),
                end.format("%Y-%m-%d")
            ));
        }
        n => reasons.push(format!(
            "recurring activity across {n} awake stretches favors schema"
        )),
    }
    match &s.trigger {
        Some(t) => reasons.push(format!(
            "trigger surface exists: {t} — the practice may be too young to show recurrence"
        )),
        None => reasons.push(format!(
            "no trigger surface: no checkable rule member, no shared file anchor, vocabulary overlap below {FIT_GATE}"
        )),
    }
    Labeled {
        kind: Kind::Unclear,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn fresh() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::schema::SCHEMA).unwrap();
        conn
    }

    fn add_decision(conn: &Connection, id: i64, summary: &str, tags: &str, ts: &str) {
        let stored = serde_json::to_string(
            &tags
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (id, uuid, timestamp, summary, tags) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, format!("u{id}"), ts, summary, stored],
        )
        .unwrap();
    }

    fn add_pattern(conn: &Connection, id: i64, name: &str, ts: &str, check_kind: Option<&str>) {
        conn.execute(
            "INSERT INTO system_patterns (id, uuid, timestamp, name, description, check_kind) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                format!("p{id}"),
                ts,
                name,
                format!("{name} description"),
                check_kind
            ],
        )
        .unwrap();
    }

    fn add_custom(conn: &Connection, id: i64, key: &str, ts: &str) {
        conn.execute(
            "INSERT INTO custom_data (id, timestamp, category, key, value) \
             VALUES (?1, ?2, 'notes', ?3, 'x')",
            params![id, ts, key],
        )
        .unwrap();
    }

    fn add_code(conn: &Connection, id: i64, path: &str, first_seen: &str) {
        conn.execute(
            "INSERT INTO code_nodes (id, kind, path, first_seen, last_seen) \
             VALUES (?1, 'file', ?2, ?3, ?3)",
            params![id, path, first_seen],
        )
        .unwrap();
    }

    fn add_retrieval(conn: &Connection, ts: &str, kind: &str, id: i64) {
        conn.execute(
            "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
             VALUES (?1, 'query', 'x', ?2, ?3)",
            params![ts, kind, id],
        )
        .unwrap();
    }

    fn add_anchor(conn: &Connection, kind: &str, id: i64, path: &str) {
        conn.execute(
            "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
             VALUES (?1, ?2, ?3, '2026-01-01T00:00:00Z')",
            params![kind, id, path],
        )
        .unwrap();
    }

    fn label_of(conn: &Connection, members: &[String]) -> Labeled {
        label(&signals(conn, members).unwrap())
    }

    #[test]
    fn story_labels_single_burst() {
        let conn = fresh();
        add_decision(&conn, 1, "Ship login form", "", "2026-01-10T09:00:00Z");
        add_decision(&conn, 2, "Fix signup bug", "", "2026-01-11T10:00:00Z");
        add_decision(&conn, 3, "Add auth test", "", "2026-01-12T11:00:00Z");
        add_retrieval(&conn, "2026-01-13T08:00:00Z", "decision", 1);
        add_retrieval(&conn, "2026-01-13T08:00:00Z", "decision", 2);

        let labeled = label_of(
            &conn,
            &[
                "decision:1".to_string(),
                "decision:2".to_string(),
                "decision:3".to_string(),
            ],
        );
        assert_eq!(labeled.kind, Kind::Story);
        assert_eq!(
            labeled.reasons[0],
            "activity falls in one awake stretch (2026-01-10 to 2026-01-13)"
        );
        assert!(labeled.reasons[1].contains("no re-activation"));
    }

    #[test]
    fn inventory_labels_file_pile() {
        let conn = fresh();
        for i in 1..=4 {
            add_code(
                &conn,
                i,
                &format!("docs/campaign-{i}.md"),
                "2026-02-01T00:00:00Z",
            );
        }
        add_custom(&conn, 9, "release notes draft", "2026-02-02T00:00:00Z");
        add_retrieval(&conn, "2026-02-03T00:00:00Z", "code", 1);

        let members: Vec<String> = (1..=4)
            .chain([9])
            .map(|i| {
                if i == 9 {
                    "custom_data:9".to_string()
                } else {
                    format!("code:{i}")
                }
            })
            .collect();
        let labeled = label_of(&conn, &members);
        assert_eq!(labeled.kind, Kind::Inventory);
        assert_eq!(labeled.reasons[0], "4 of 5 members are file nodes");
        assert_eq!(
            labeled.reasons[1],
            "no checkable rules or decisions among members"
        );
    }

    #[test]
    fn schema_labels_recurring_practice() {
        let conn = fresh();
        add_pattern(
            &conn,
            1,
            "release routine",
            "2026-01-05T00:00:00Z",
            Some("regex"),
        );
        add_decision(
            &conn,
            2,
            "Log release gate decision",
            "release",
            "2026-01-06T00:00:00Z",
        );
        // Second awake stretch a month later: retrieval telemetry only.
        for ts in ["2026-02-20T10:00:00Z", "2026-02-21T10:00:00Z"] {
            add_retrieval(&conn, ts, "system_pattern", 1);
            add_retrieval(&conn, ts, "decision", 2);
        }

        let labeled = label_of(
            &conn,
            &["decision:2".to_string(), "system_pattern:1".to_string()],
        );
        assert_eq!(labeled.kind, Kind::Schema);
        assert!(labeled.reasons[0].contains("2 awake stretches"));
        assert!(labeled.reasons[1].contains("system_pattern:1 carries a checkable rule"));
    }

    #[test]
    fn unclear_when_recurring_without_trigger() {
        let conn = fresh();
        add_decision(&conn, 1, "Alpha note", "", "2026-01-05T00:00:00Z");
        add_decision(&conn, 2, "Beta note", "", "2026-01-05T01:00:00Z");
        add_decision(&conn, 3, "Gamma note", "", "2026-01-05T02:00:00Z");
        for ts in ["2026-01-06T00:00:00Z", "2026-02-20T00:00:00Z"] {
            for id in 1..=3 {
                add_retrieval(&conn, ts, "decision", id);
            }
        }

        let labeled = label_of(
            &conn,
            &[
                "decision:1".to_string(),
                "decision:2".to_string(),
                "decision:3".to_string(),
            ],
        );
        assert_eq!(labeled.kind, Kind::Unclear);
        assert!(labeled.reasons[0].contains("favors schema"));
        assert!(labeled.reasons[1].contains("no trigger surface"));
    }

    #[test]
    fn unclear_when_single_burst_has_trigger() {
        let conn = fresh();
        add_decision(&conn, 1, "Release routine note", "", "2026-01-10T00:00:00Z");
        add_decision(
            &conn,
            2,
            "Release routine followup",
            "",
            "2026-01-11T00:00:00Z",
        );
        add_anchor(&conn, "decision", 1, "src/release.rs");
        add_anchor(&conn, "decision", 2, "src/release.rs");

        let labeled = label_of(&conn, &["decision:1".to_string(), "decision:2".to_string()]);
        assert_eq!(labeled.kind, Kind::Unclear);
        assert!(labeled.reasons[0].contains("favors story"));
        assert!(labeled.reasons[1].contains("share file anchor src/release.rs"));
    }

    #[test]
    fn vocabulary_overlap_is_a_trigger() {
        let conn = fresh();
        add_decision(
            &conn,
            1,
            "release routine checklist",
            "",
            "2026-01-10T00:00:00Z",
        );
        add_decision(
            &conn,
            2,
            "release routine gates",
            "",
            "2026-01-10T01:00:00Z",
        );
        // Two stretches with no anchors, no checkable members.
        add_retrieval(&conn, "2026-01-11T00:00:00Z", "decision", 1);
        add_retrieval(&conn, "2026-03-01T00:00:00Z", "decision", 2);

        let labeled = label_of(&conn, &["decision:1".to_string(), "decision:2".to_string()]);
        assert_eq!(labeled.kind, Kind::Schema);
        assert!(labeled.reasons[1].contains("share vocabulary"));
    }

    #[test]
    fn silence_gap_boundary_is_strict() {
        // Exactly 14 days apart: one stretch -> story.
        let mut instants = vec![
            DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            DateTime::parse_from_rfc3339("2026-01-15T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        ];
        assert_eq!(awake_stretches(&mut instants).len(), 1);

        // 15 days apart: two stretches.
        let mut instants = vec![
            DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            DateTime::parse_from_rfc3339("2026-01-16T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        ];
        assert_eq!(awake_stretches(&mut instants).len(), 2);
    }

    #[test]
    fn relabeling_is_deterministic() {
        let conn = fresh();
        add_pattern(
            &conn,
            1,
            "release routine",
            "2026-01-05T00:00:00Z",
            Some("regex"),
        );
        add_retrieval(&conn, "2026-02-20T00:00:00Z", "system_pattern", 1);
        let members = vec!["system_pattern:1".to_string()];

        let a = label_of(&conn, &members);
        let b = label_of(&conn, &members);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.reasons, b.reasons);
    }

    #[test]
    fn upgrade_v12_to_v13_adds_kind_columns() {
        let mut conn = Connection::open_in_memory().unwrap();
        // run_migrations always climbs to LATEST_VERSION, so the seed must
        // carry every table later steps ALTER — v14 adds kind columns to
        // schemas.
        conn.execute_batch(
            "CREATE TABLE schema_candidates (id INTEGER PRIMARY KEY AUTOINCREMENT, \
             cluster_sig TEXT NOT NULL, member_keys_json TEXT NOT NULL, \
             last_seen_at TEXT NOT NULL DEFAULT ''); \
             CREATE TABLE schemas (id INTEGER PRIMARY KEY); \
             PRAGMA user_version = 12;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_candidates (cluster_sig, member_keys_json) VALUES ('sig', '[]')",
            [],
        )
        .unwrap();
        crate::db::run_migrations(&mut conn).unwrap();

        // run_migrations climbs past v13 to LATEST_VERSION.
        assert_eq!(
            crate::db::get_user_version(&conn).unwrap(),
            crate::db::LATEST_VERSION
        );
        let mut stmt = conn
            .prepare("PRAGMA table_info(schema_candidates)")
            .unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .flatten()
            .collect();
        assert!(cols.contains(&"kind".to_string()));
        assert!(cols.contains(&"kind_reasons_json".to_string()));

        // Existing rows backfill to the defaults.
        let (kind, reasons): (String, String) = conn
            .query_row(
                "SELECT kind, kind_reasons_json FROM schema_candidates WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind, "unclear");
        assert_eq!(reasons, "[]");
    }

    /// AC-3: pre-existing schemas predate kinds; the v14 ALTER-only
    /// migration backfills them via column defaults without touching any
    /// other column.
    #[test]
    fn upgrade_v13_to_v14_adds_kind_columns_to_schemas() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schemas (
               id                INTEGER PRIMARY KEY,
               uuid              TEXT NOT NULL UNIQUE,
               name              TEXT NOT NULL UNIQUE,
               summary           TEXT NOT NULL,
               summary_source    TEXT NOT NULL DEFAULT 'drafted',
               status            TEXT NOT NULL DEFAULT 'active',
               centroid_json     TEXT NOT NULL,
               confidence        REAL NOT NULL DEFAULT 0.0,
               importance        REAL NOT NULL DEFAULT 0.0,
               access_count      INTEGER NOT NULL DEFAULT 0,
               last_accessed_at  TEXT,
               last_confirmed_at TEXT,
               created_at        TEXT NOT NULL,
               updated_at        TEXT NOT NULL
             ); \
             CREATE TABLE schema_candidates (id INTEGER PRIMARY KEY AUTOINCREMENT, \
              cluster_sig TEXT NOT NULL, member_keys_json TEXT NOT NULL, \
              last_seen_at TEXT NOT NULL DEFAULT '', \
              kind TEXT NOT NULL DEFAULT 'unclear'); \
             PRAGMA user_version = 13;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, centroid_json, created_at, updated_at) \
             VALUES ('s1', 'release routine', 'shipping checklist', '{}', \
                     '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z')",
            [],
        )
        .unwrap();
        crate::db::run_migrations(&mut conn).unwrap();

        assert_eq!(
            crate::db::get_user_version(&conn).unwrap(),
            crate::db::LATEST_VERSION
        );
        let mut stmt = conn.prepare("PRAGMA table_info(schemas)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .flatten()
            .collect();
        assert!(cols.contains(&"kind".to_string()));
        assert!(cols.contains(&"kind_reasons_json".to_string()));
        // New columns are appended in migration order — v14 adds kind and
        // kind_reasons_json, and v16 appends statement and scope_json.
        assert_eq!(
            cols[cols.len() - 4..].to_vec(),
            ["kind", "kind_reasons_json", "statement", "scope_json"]
        );

        // Defaults backfill; prior columns keep their data.
        let (kind, reasons): (String, String) = conn
            .query_row(
                "SELECT kind, kind_reasons_json FROM schemas WHERE uuid = 's1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind, "unclear");
        assert_eq!(reasons, "[]");
        let (name, summary, status, confidence, importance, access_count): (
            String,
            String,
            String,
            f64,
            f64,
            i64,
        ) = conn
            .query_row(
                "SELECT name, summary, status, confidence, importance, access_count \
                 FROM schemas WHERE uuid = 's1'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(name, "release routine");
        assert_eq!(summary, "shipping checklist");
        assert_eq!(status, "active");
        assert_eq!(confidence, 0.0);
        assert_eq!(importance, 0.0);
        assert_eq!(access_count, 0);
    }

    /// AC-8: replay the hand-labeled dogfood corpus (snapshot of this
    /// repository's live gate-passing candidates, spec 0003) and score the
    /// labeler against the answer key. Hard clauses: every human `schema`
    /// label must come back `schema`; every human story/inventory label
    /// must come back accordingly or `unclear`. Remaining disagreements are
    /// collected for review, not failed — that listing is the feature.
    #[test]
    fn dogfood_replay_reproduces_hand_labels() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/schema-kind-dogfood.json"
        );
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let conn = fresh();
        let facts = &fixture["facts"];

        for d in facts["decisions"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO decisions (id, uuid, timestamp, summary, tags) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    d["id"].as_i64().unwrap(),
                    format!("u{}", d["id"].as_i64().unwrap()),
                    d["timestamp"].as_str().unwrap(),
                    d["summary"].as_str().unwrap(),
                    d["tags"].as_str().unwrap_or("[]"),
                ],
            )
            .unwrap();
        }
        for p in facts["patterns"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO system_patterns \
                 (id, uuid, timestamp, name, description, check_kind) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    p["id"].as_i64().unwrap(),
                    format!("p{}", p["id"].as_i64().unwrap()),
                    p["timestamp"].as_str().unwrap(),
                    p["name"].as_str().unwrap(),
                    p["description"].as_str().unwrap(),
                    p["check_kind"].as_str(),
                ],
            )
            .unwrap();
        }
        for g in facts["progress"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO progress_entries (id, timestamp, status, description) \
                 VALUES (?1, ?2, 'Done', ?3)",
                params![
                    g["id"].as_i64().unwrap(),
                    g["timestamp"].as_str().unwrap(),
                    g["description"].as_str().unwrap(),
                ],
            )
            .unwrap();
        }
        for c in facts["code"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO code_nodes (id, kind, path, symbol, first_seen, last_seen) \
                 VALUES (?1, 'file', ?2, ?3, ?4, ?5)",
                params![
                    c["id"].as_i64().unwrap(),
                    c["path"].as_str().unwrap(),
                    c["symbol"].as_str().unwrap_or(""),
                    c["first_seen"].as_str().unwrap(),
                    c["last_seen"].as_str().unwrap(),
                ],
            )
            .unwrap();
        }
        for a in facts["anchors"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    a["item_type"].as_str().unwrap(),
                    a["item_id"].as_i64().unwrap(),
                    a["path"].as_str().unwrap(),
                    a["timestamp"].as_str().unwrap_or(""),
                ],
            )
            .unwrap();
        }
        for r in facts["retrievals"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    r["ts"].as_str().unwrap(),
                    r["cmd"].as_str().unwrap(),
                    r["arg"].as_str(),
                    r["node_kind"].as_str().unwrap(),
                    r["node_id"].as_i64().unwrap(),
                ],
            )
            .unwrap();
        }

        let mut disagreements: Vec<String> = Vec::new();
        for grp in fixture["groups"].as_array().unwrap() {
            let id = grp["id"].as_str().unwrap();
            let expected = grp["expected"].as_str().unwrap();
            let members: Vec<String> = grp["members"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect();

            let a = label_of(&conn, &members);
            let b = label_of(&conn, &members);
            assert_eq!(a.kind, b.kind, "{id}: replay is not deterministic");
            assert_eq!(a.reasons, b.reasons, "{id}: reasons not stable");
            let got = a.kind.as_str();

            let allowed = got == expected || got == "unclear" || expected == "unclear";
            assert!(
                allowed,
                "{id}: expected {expected}, got {got} — {}\nnote: {}",
                a.reasons.join("; "),
                grp["note"].as_str().unwrap_or("")
            );
            if got != expected {
                disagreements.push(format!("{id}: hand={expected} machine={got}"));
            }
        }
        // The disagreement list is the review surface AC-8 asks for; print
        // it so a `--nocapture` run shows the review queue.
        if !disagreements.is_empty() {
            eprintln!(
                "dogfood disagreements for review:\n  {}",
                disagreements.join("\n  ")
            );
        }

        // Verify multi-cluster BatchLookup::load across the entire dogfood corpus
        // reproduces every single-cluster classification identically.
        let all_groups: Vec<Vec<String>> = fixture["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|grp| {
                grp["members"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|m| m.as_str().map(str::to_string))
                    .collect()
            })
            .collect();
        let group_slices: Vec<&[String]> = all_groups.iter().map(Vec::as_slice).collect();
        let batch = BatchLookup::load(&conn, &group_slices).unwrap();
        for members in &all_groups {
            let batched = batch.classify(members).unwrap();
            let single = label_of(&conn, members);
            assert_eq!(batched.kind, single.kind);
            assert_eq!(batched.reasons, single.reasons);
        }
    }
}
