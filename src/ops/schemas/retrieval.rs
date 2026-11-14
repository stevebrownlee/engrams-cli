//! Retrieval tiering and surfacing telemetry (spec 0002, AC-7 / AC-10).
//!
//! One surfacing event is a `(ts, cmd, arg)` key: every node surfaced in that
//! call gets a `retrieval_surfaces` row — the schemas surfaced plus their
//! co-surfaced records — so the detection overlay's `(ts, cmd, arg)` grouping
//! sees each co-observation directly. The table is rolling-window pruned:
//! [`SURFACE_WINDOW_DAYS`] bounds storage with no schema change.
//!
//! Ranking here is reward-hits-then-centrality (spec Architecture line 123):
//! reward hits come straight off this telemetry table; centrality is the
//! schema's in-degree in `context_links` (its `member_of` membership), a
//! deterministic one-query proxy for graph degree at KB scale.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Map, Value};

/// Rolling window for `retrieval_surfaces`. The spec names no length; 90 days
/// keeps the co-observation ramp (cap 5) and the reward gate fed while bound-
/// ing storage. Frozen constant; recorded with the phase commit.
pub const SURFACE_WINDOW_DAYS: i64 = 90;
/// Spec line 123: prime leads with a schema block of at most K=3, one line each.
pub const PRIME_SCHEMA_K: usize = 3;
/// Co-surfaced rows recorded per event. Schemas are always recorded in full;
/// this caps the surrounding result set so a fat prime payload cannot flood
/// the table (the overlay curve saturates at 5 co-observations anyway).
pub const CO_SURFACE_CAP: usize = 20;

/// Record one surfacing event: a row per surfaced schema plus up to
/// [`CO_SURFACE_CAP`] co-surfaced `(kind, id)` records, all sharing the
/// event key. Prunes the rolling window in the same statement batch.
pub fn record_surface(
    conn: &Connection,
    cmd: &str,
    arg: Option<&str>,
    schema_ids: &[i64],
    co_surfaced: &[(&str, i64)],
) -> Result<()> {
    let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let tx = conn.unchecked_transaction()?;
    let mut stmt = tx.prepare(
        "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
         VALUES (?1, ?2, ?3, 'schema', ?4)",
    )?;
    for id in schema_ids {
        stmt.execute(rusqlite::params![ts, cmd, arg, id])?;
    }
    drop(stmt);
    let mut stmt = tx.prepare(
        "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (kind, id) in co_surfaced.iter().take(CO_SURFACE_CAP) {
        stmt.execute(rusqlite::params![ts, cmd, arg, kind, id])?;
    }
    drop(stmt);
    prune(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Delete surface rows older than [`SURFACE_WINDOW_DAYS`]; returns the count.
/// Both paths (record-embedded and standalone) keep storage bounded.
pub fn prune(conn: &Connection) -> Result<usize> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(SURFACE_WINDOW_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let n = conn.execute(
        "DELETE FROM retrieval_surfaces WHERE ts < ?1",
        rusqlite::params![cutoff],
    )?;
    Ok(n)
}

/// Count of times each schema was surfaced across retrieval surfaces within
/// the rolling retention window. The one surfacing-count query: prime
/// ranking consumes it through [`reward_hits`], and `schema list`/`show`
/// rows surface it directly as `guided`.
pub(crate) fn surface_counts(conn: &Connection) -> Result<HashMap<i64, usize>> {
    let mut stmt = conn.prepare(
        "SELECT node_id, COUNT(*) FROM retrieval_surfaces \
         WHERE node_kind = 'schema' GROUP BY node_id",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, usize>(1)?)))?;
    rows.collect::<std::result::Result<HashMap<_, _>, _>>()
        .map_err(Into::into)
}

/// Reward hits per schema id: surface rows recorded for that schema node.
/// The full map — schema sets are tiny at KB scale; callers pick their ids.
/// Wraps [`surface_counts`] rather than duplicating its query.
pub fn reward_hits(conn: &Connection) -> Result<HashMap<i64, i64>> {
    Ok(surface_counts(conn)?
        .into_iter()
        .map(|(id, n)| (id, n as i64))
        .collect())
}

pub(crate) fn parse_scope(scope_json: &str) -> super::propose::Scope {
    serde_json::from_str(scope_json).unwrap_or_default()
}

pub(crate) fn path_matches(a: &str, b: &str) -> bool {
    let a = a.trim_matches('/');
    let b = b.trim_matches('/');
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

fn matched_by_json(via: super::propose::MatchVia, value: &str) -> Value {
    json!({
        "via": via.as_str(),
        "value": value,
    })
}

/// Provenance joined from `schema_proposals` for a confirmed schema, or `null`
/// for schemas confirmed before v16.
pub(crate) fn origin_for_schema(conn: &Connection, schema_id: i64) -> Result<Value> {
    let row = conn
        .query_row(
            "SELECT id, source_kind, source_ref, created_at, decided_at, session \
             FROM schema_proposals \
             WHERE schema_id = ?1 AND status = 'confirmed' \
             ORDER BY id DESC LIMIT 1",
            rusqlite::params![schema_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()?;
    Ok(match row {
        Some((proposal_id, kind, source_ref, proposed_at, confirmed_at, session)) => json!({
            "proposal_id": proposal_id,
            "source": {
                "kind": kind,
                "ref": source_ref,
            },
            "proposed_at": proposed_at,
            "confirmed_at": confirmed_at,
            "session": session,
        }),
        None => Value::Null,
    })
}

/// Prime's leading schema block: top-K (K = [`PRIME_SCHEMA_K`]) active
/// schemas. With target paths or tags (spec 0005 AC-6), schemas whose member
/// anchors resolve to a path or whose centroid tags overlap the tag parts rank
/// above unanchored schemas — [`path_match_counts`] and [`tag_match_counts`]
/// supply the context scores, and each context tier falls back to reward
/// hits, then member centrality, then agent-authored above drafts, then id.
/// Without targets the context score is 0 everywhere, so the order is exactly
/// the pre-0005 reward/centrality/agent order. Paths must be pre-cleaned
/// ([`crate::ops::anchor::clean_path`]); resolution mirrors
/// [`crate::ops::anchor::query_relevant_ids`]: exact match, anchor under the
/// path, or path under the anchor. One flat line each — agent drafts are
/// flagged via `summary_source`, never hidden. Each entry reports its `kind`
/// (spec 0004) and its operational rule `summary`.
pub fn prime_block(
    conn: &Connection,
    k: usize,
    paths: &[String],
    tags: &[String],
) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.statement, s.summary, s.summary_source, s.scope_json, s.status, s.kind \
         FROM schemas s WHERE s.status = 'active'",
    )?;
    let reward = reward_hits(conn)?;
    let members = super::list::member_counts(conn)?;
    let mut path_hits = path_match_counts(conn, paths)?;
    let mut tag_hits = tag_match_counts(conn, tags)?;
    let rows = stmt.query_map([], |r| {
        Ok(RankedSchema {
            id: r.get(0)?,
            name: r.get(1)?,
            statement: r.get(2)?,
            summary: r.get(3)?,
            summary_source: r.get(4)?,
            scope_json: r.get(5)?,
            status: r.get(6)?,
            kind: r.get(7)?,
        })
    })?;
    let mut ranked: Vec<(usize, i64, i64, RankedSchema, Option<Value>)> = Vec::new();
    for r in rows {
        let s: RankedSchema = r?;
        // Context match (AC-6) leads: both maps die with this loop, so take
        // each entry out by remove() instead of cloning out of the map (rule 004).
        let pm = path_hits.remove(&s.id).unwrap_or_default();
        let tm = tag_hits.remove(&s.id).unwrap_or_default();
        let context = pm.count + tm.count;
        let matched_by = if let Some(v) = pm.member_anchor {
            Some(matched_by_json(super::propose::MatchVia::MemberAnchor, &v))
        } else if let Some(v) = pm.scope_path {
            Some(matched_by_json(super::propose::MatchVia::ScopePath, &v))
        } else if let Some(v) = tm.scope_tag {
            Some(matched_by_json(super::propose::MatchVia::ScopeTag, &v))
        } else {
            tm.member_tag
                .map(|v| matched_by_json(super::propose::MatchVia::MemberTag, &v))
        };
        let hits = reward.get(&s.id).copied().unwrap_or(0);
        let centrality = members.get(&s.id).copied().unwrap_or(0);
        ranked.push((context, hits, centrality, s, matched_by));
    }
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| agent_rank(&a.3).cmp(&agent_rank(&b.3)))
            .then_with(|| a.3.id.cmp(&b.3.id))
    });
    Ok(ranked
        .into_iter()
        .take(k)
        .map(|(context, hits, centrality, s, matched_by)| {
            let mut entry = json!({
                "id": s.id,
                "name": s.name,
                "statement": s.statement,
                "summary": s.summary,
                "summary_source": s.summary_source,
                "scope": parse_scope(&s.scope_json),
                "status": s.status,
                "kind": s.kind,
                "reward_hits": hits,
                "member_count": centrality,
                "context_matches": context,
            });
            if let Some(mb) = matched_by {
                entry["matched_by"] = mb;
            }
            entry
        })
        .collect())
}

struct RankedSchema {
    id: i64,
    name: String,
    statement: Option<String>,
    summary: String,
    summary_source: String,
    scope_json: String,
    status: String,
    kind: String,
}

fn agent_rank(s: &RankedSchema) -> i32 {
    if s.summary_source == "agent" {
        0
    } else {
        1
    }
}

#[derive(Default)]
struct PathMatch {
    count: usize,
    member_anchor: Option<String>,
    scope_path: Option<String>,
}

#[derive(Default)]
struct TagMatch {
    count: usize,
    scope_tag: Option<String>,
    member_tag: Option<String>,
}

/// Schema ids whose member anchors or `scope.paths` resolve to one of `paths`,
/// with the count of distinct matching paths and first match reasons (AC-5/AC-6).
/// Resolution mirrors [`crate::ops::anchor::query_relevant_ids`]; paths must be
/// pre-cleaned.
fn path_match_counts(conn: &Connection, paths: &[String]) -> Result<HashMap<i64, PathMatch>> {
    let mut counts: HashMap<i64, PathMatch> = HashMap::new();
    if paths.is_empty() {
        return Ok(counts);
    }
    let mut sql = String::from(
        "SELECT CAST(l.target_item_id AS INTEGER) AS schema_id, a.path FROM item_anchors a \
         JOIN context_links l ON l.relationship_type = 'member_of' \
          AND l.target_item_type = 'schema' \
          AND l.source_item_type = a.item_type \
          AND l.source_item_id = CAST(a.item_id AS TEXT) \
         WHERE ",
    );
    let mut conditions = Vec::with_capacity(paths.len());
    conditions.extend(std::iter::repeat_n(
        "(a.path = ? OR a.path LIKE ? || '/%' OR ? LIKE a.path || '/%')",
        paths.len(),
    ));
    sql.push_str(&conditions.join(" OR "));
    sql.push_str(" ORDER BY a.path ASC");
    let mut stmt = conn.prepare(&sql)?;
    // Same binding shape as query_relevant_ids: each path feeds all three
    // arms of its condition, borrowed (AGENTS.md rule 002).
    let mut params_vec = Vec::<&dyn rusqlite::ToSql>::with_capacity(paths.len() * 3);
    for path in paths {
        params_vec.extend(std::iter::repeat_n(path as &dyn rusqlite::ToSql, 3));
    }
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut distinct_paths: HashMap<i64, std::collections::BTreeSet<String>> = HashMap::new();
    let mut first_member_anchor: HashMap<i64, String> = HashMap::new();
    for r in rows {
        let (id, anchor_path) = r?;
        first_member_anchor
            .entry(id)
            .or_insert_with(|| anchor_path.clone());
        distinct_paths.entry(id).or_default().insert(anchor_path);
    }

    let mut scope_stmt = conn.prepare(
        "SELECT s.id, je.value FROM schemas s, \
         json_each(s.scope_json, '$.paths') je WHERE s.status = 'active'",
    )?;
    let scope_rows =
        scope_stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut first_scope_path: HashMap<i64, String> = HashMap::new();
    for r in scope_rows {
        let (id, sp) = r?;
        if paths.iter().any(|target| path_matches(&sp, target)) {
            first_scope_path.entry(id).or_insert_with(|| sp.clone());
            distinct_paths.entry(id).or_default().insert(sp);
        }
    }

    // Both lookup maps die with this loop; consume by remove() (rule 004).
    for (id, set) in distinct_paths {
        counts.insert(
            id,
            PathMatch {
                count: set.len(),
                member_anchor: first_member_anchor.remove(&id),
                scope_path: first_scope_path.remove(&id),
            },
        );
    }
    Ok(counts)
}

/// Schema ids whose `scope.tags` or centroid tags overlap the target `tags`'
/// word parts, with the count of distinct overlapping parts and first match
/// reasons (AC-6). Tags are compared convention-aware via
/// [`crate::ops::ident_parts`] — the same vocabulary [`centroid_match`] scores
/// against free-text queries.
fn tag_match_counts(conn: &Connection, tags: &[String]) -> Result<HashMap<i64, TagMatch>> {
    let mut counts: HashMap<i64, TagMatch> = HashMap::new();
    let mut wanted = std::collections::BTreeSet::new();
    for t in tags {
        wanted.extend(crate::ops::ident_parts(t));
    }
    if wanted.is_empty() {
        return Ok(counts);
    }
    let mut by_schema: HashMap<i64, std::collections::BTreeSet<String>> = HashMap::new();
    let mut first_scope_tag: HashMap<i64, String> = HashMap::new();
    let mut scope_stmt = conn.prepare(
        "SELECT s.id, je.value FROM schemas s, \
         json_each(s.scope_json, '$.tags') je WHERE s.status = 'active'",
    )?;
    let scope_rows =
        scope_stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for r in scope_rows {
        let (id, tag) = r?;
        let parts = crate::ops::ident_parts(&tag);
        if parts.iter().any(|p| wanted.contains(p)) {
            first_scope_tag.entry(id).or_insert_with(|| tag.clone());
        }
        by_schema.entry(id).or_default().extend(parts);
    }

    // json_each walks the tags object's keys inside SQLite, so no full
    // `centroid_json` Value tree is parsed per row. `centroid()` writes
    // tags as an object of tag → member count; the keys are the vocabulary
    // scored against the targets. Parts union per schema before counting —
    // a part shared by two tags of one schema still counts once.
    let mut stmt = conn.prepare(
        "SELECT s.id, je.key FROM schemas s, \
         json_each(s.centroid_json, '$.tags') je WHERE s.status = 'active'",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut first_member_tag: HashMap<i64, String> = HashMap::new();
    for r in rows {
        let (id, tag) = r?;
        let parts = crate::ops::ident_parts(&tag);
        if parts.iter().any(|p| wanted.contains(p)) {
            first_member_tag.entry(id).or_insert_with(|| tag.clone());
        }
        by_schema.entry(id).or_default().extend(parts);
    }
    // Both lookup maps die with this loop; consume by remove() (rule 004).
    for (id, parts) in by_schema {
        let overlap = wanted.intersection(&parts).count();
        if overlap > 0 {
            counts.insert(
                id,
                TagMatch {
                    count: overlap,
                    scope_tag: first_scope_tag.remove(&id),
                    member_tag: first_member_tag.remove(&id),
                },
            );
        }
    }
    Ok(counts)
}

/// One convention-aware centroid/scope hit: a schema whose `scope.paths`,
/// `scope.tags`, or centroid tags overlap the query's word parts (AC-6/AC-7).
/// `overlap` counts matched parts; rank is overlap, then agent-authored, then
/// reward hits, then id. Empty on no overlap — callers fall through unchanged.
pub fn centroid_match(conn: &Connection, query: &str, k: usize) -> Result<Vec<Value>> {
    let parts: std::collections::BTreeSet<String> =
        crate::ops::ident_parts(query).into_iter().collect();
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.statement, s.summary, s.summary_source, s.scope_json, s.centroid_json \
         FROM schemas s WHERE s.status = 'active'",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let reward = reward_hits(conn)?;
    let mut hits: Vec<(usize, i32, i64, i64, Value)> = Vec::new(); // overlap, agent, reward, id, row
    for r in rows {
        let (id, name, statement, summary, source, scope_json, centroid_json) = r?;
        let scope = parse_scope(&scope_json);
        let centroid: Value = serde_json::from_str(&centroid_json).unwrap_or(Value::Null);
        let mut tag_parts: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut first_scope_path: Option<String> = None;
        for sp in &scope.paths {
            let sp_parts = crate::ops::ident_parts(sp);
            if first_scope_path.is_none() && sp_parts.iter().any(|p| parts.contains(p)) {
                first_scope_path = Some(sp.clone());
            }
            tag_parts.extend(sp_parts);
        }
        let mut first_scope_tag: Option<String> = None;
        for st in &scope.tags {
            let st_parts = crate::ops::ident_parts(st);
            if first_scope_tag.is_none() && st_parts.iter().any(|p| parts.contains(p)) {
                first_scope_tag = Some(st.clone());
            }
            tag_parts.extend(st_parts);
        }
        let mut first_member_tag: Option<String> = None;
        // `centroid()` writes tags as an object of tag → member count; the
        // keys are the vocabulary scored against the query.
        if let Some(tags) = centroid["tags"].as_object() {
            for t in tags.keys() {
                let t_parts = crate::ops::ident_parts(t);
                if first_member_tag.is_none() && t_parts.iter().any(|p| parts.contains(p)) {
                    first_member_tag = Some(t.clone());
                }
                tag_parts.extend(t_parts);
            }
        }
        if tag_parts.is_empty() {
            continue;
        }
        let overlap = parts.intersection(&tag_parts).count();
        if overlap == 0 {
            continue;
        }
        let matched_by = if let Some(v) = first_scope_path {
            matched_by_json(super::propose::MatchVia::ScopePath, &v)
        } else if let Some(v) = first_scope_tag {
            matched_by_json(super::propose::MatchVia::ScopeTag, &v)
        } else if let Some(v) = first_member_tag {
            matched_by_json(super::propose::MatchVia::MemberTag, &v)
        } else {
            unreachable!("overlap > 0 implies at least one scope or centroid token matched")
        };
        let agent = if source == "agent" { 0 } else { 1 };
        let reward = reward.get(&id).copied().unwrap_or(0);
        hits.push((
            overlap,
            agent,
            reward,
            id,
            json!({
                "type": "schema",
                "id": id,
                "name": name,
                "statement": statement,
                "summary": summary,
                "summary_source": source,
                "scope": scope,
                "overlap": overlap,
                "matched_by": matched_by,
            }),
        ));
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    Ok(hits.into_iter().take(k).map(|h| h.4).collect())
}

/// Composite `brief` payload for a schema node (AC-7): the schema row plus
/// per-kind enriched members (capped, with truncation reported when the cap
/// bites — spec 0005 Architecture item 2) and reward telemetry — everything
/// an agent needs to act on the concept without a second call.
pub fn node_payload(conn: &Connection, id: i64) -> Result<Value> {
    use anyhow::Context as _;
    let row: (
        String,
        Option<String>,
        String,
        String,
        String,
        String,
        String,
    ) = conn
        .query_row(
            "SELECT name, statement, summary, summary_source, scope_json, status, centroid_json \
             FROM schemas WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?
        .with_context(|| format!("schema {id} not found"))?;
    let centroid: Value = serde_json::from_str(&row.6).unwrap_or(Value::Null);
    let reward = reward_hits(conn)?.get(&id).copied().unwrap_or(0);
    let refs = member_refs(conn, id)?;
    let total = refs.len();
    let cap = total.min(MEMBER_ENRICHMENT_CAP);
    let members = enrich_members(conn, &refs[..cap])?;
    let mut payload = json!({
        "id": id,
        "name": row.0,
        "statement": row.1,
        "summary": row.2,
        "summary_source": row.3,
        "scope": parse_scope(&row.4),
        "status": row.5,
        "centroid": centroid,
        "member_count": total,
        "members": members,
        "truncated": cap < total,
        "anchors": member_anchors(conn, id)?,
        "related_schemas": neighborhood(conn, id)?,
        "reward_hits": reward,
        "origin": origin_for_schema(conn, id)?,
    });
    if cap < total {
        payload["total_members"] = json!(total);
    }
    Ok(payload)
}

/// Immediate member references of a schema in (kind, insertion) order —
/// insertion is the link rowid: deterministic, meaningful for the "first
/// 20" truncation contract, and no per-row CAST.
pub(crate) fn member_refs(conn: &Connection, schema_id: i64) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT source_item_type, source_item_id FROM context_links \
         WHERE relationship_type = 'member_of' AND target_item_type = 'schema' \
          AND target_item_id = ?1 \
         ORDER BY source_item_type, id",
    )?;
    let rows = stmt.query_map([schema_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut members = Vec::new();
    for row in rows {
        members.push(row?);
    }
    Ok(members)
}

/// Cap on enriched members in agent-facing schema reads (`schema show`,
/// `brief schema:<id>` — spec 0005 Architecture items 1-2): inventory
/// schemas can carry hundreds of members and the read path is a single
/// agent-facing call, so past the cap the payload reports
/// `truncated`/`total_members` instead of more rows.
pub(crate) const MEMBER_ENRICHMENT_CAP: usize = 20;

/// The member kinds enriched schema reads detail — the graph node universe
/// [`kind_table`](super::confirm::kind_table) backs, spelled exactly as
/// stored in `context_links` (F-5: `code`, not `code_node`). Anything else
/// passes through bare.
fn enrichable_kind(kind: &str) -> Option<&'static str> {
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

/// Enrich member references with the per-kind details both `schema show`
/// and `brief schema:<id>` surface (spec 0005 Architecture items 1-2):
/// decisions and patterns gain status, contract/severity and anchors; code
/// gains the symbol signature; progress entries gain status; custom data
/// gains its key and value (JSON when parseable); nested schemas gain name
/// and summary. Members with no backing row — or an unenrichable kind like
/// `pr` — stay bare references. The detail maps die in this call, so
/// entries are moved out, never cloned (rule 004).
pub(crate) fn enrich_members(
    conn: &Connection,
    members: &[(String, String)],
) -> Result<Vec<Value>> {
    // Per-kind id buckets; only enrichable kinds with numeric ids enter.
    let mut buckets: HashMap<&'static str, Vec<i64>> = HashMap::new();
    for (kind, raw) in members {
        if let (Some(canon), Ok(id)) = (enrichable_kind(kind), raw.parse::<i64>()) {
            buckets.entry(canon).or_default().push(id);
        }
    }

    // Anchors for the two kinds `brief` anchors, batched in one query up
    // front so the fold-back loop issues no per-member queries.
    let mut anchor_map = fetch_member_anchors(conn, &buckets)?;

    // One batched lookup per kind: id -> the fields the payload inlines.
    let mut details: HashMap<&'static str, HashMap<i64, Value>> = HashMap::new();
    if let Some(ids) = buckets.remove("decision") {
        details.insert(
            "decision",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, summary, status, contract FROM decisions \
                     WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    Ok(json!({
                        "summary": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "contract": r.get::<_, Option<String>>(3)?,
                    }))
                },
            )?,
        );
    }
    if let Some(ids) = buckets.remove("system_pattern") {
        details.insert(
            "system_pattern",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, name, description, severity FROM system_patterns \
                     WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    Ok(json!({
                        "name": r.get::<_, String>(1)?,
                        "description": r.get::<_, Option<String>>(2)?,
                        "severity": r.get::<_, String>(3)?,
                    }))
                },
            )?,
        );
    }
    if let Some(ids) = buckets.remove("progress_entry") {
        details.insert(
            "progress_entry",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, description, status, timestamp FROM progress_entries \
                     WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    Ok(json!({
                        "description": r.get::<_, String>(1)?,
                        "status": r.get::<_, String>(2)?,
                        "timestamp": r.get::<_, String>(3)?,
                    }))
                },
            )?,
        );
    }
    if let Some(ids) = buckets.remove("custom_data") {
        details.insert(
            "custom_data",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, key, value FROM custom_data WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    // Stored TEXT: surfaced as JSON when it parses as such
                    // (mirrors import's round-trip), else as the raw string.
                    let value: String = r.get(2)?;
                    Ok(json!({
                        "key": r.get::<_, String>(1)?,
                        "value": serde_json::from_str::<Value>(&value)
                            .unwrap_or(Value::String(value)),
                    }))
                },
            )?,
        );
    }
    if let Some(ids) = buckets.remove("code") {
        details.insert(
            "code",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, path, symbol, line_count FROM code_nodes \
                     WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    // code_nodes.kind ('file'/'function') is deliberately not
                    // projected: the member discriminator owns the `kind` key.
                    Ok(json!({
                        "path": r.get::<_, String>(1)?,
                        "symbol": r.get::<_, String>(2)?,
                        "line_count": r.get::<_, Option<i64>>(3)?,
                    }))
                },
            )?,
        );
    }
    if let Some(ids) = buckets.remove("schema") {
        details.insert(
            "schema",
            fetch_details(
                conn,
                &format!(
                    "SELECT id, name, summary FROM schemas WHERE id IN ({})",
                    crate::ops::sql_placeholders(ids.len())
                ),
                &ids,
                |r| {
                    Ok(json!({
                        "name": r.get::<_, String>(1)?,
                        "summary": r.get::<_, String>(2)?,
                    }))
                },
            )?,
        );
    }

    // Fold back in link order, moving each member's detail and anchors out
    // of the dying maps (rule 004).
    let mut out = Vec::with_capacity(members.len());
    for (kind, raw) in members {
        let canon = enrichable_kind(kind);
        let id = raw.parse::<i64>().ok();
        let detail = canon
            .zip(id)
            .and_then(|(c, i)| details.get_mut(c).and_then(|m| m.remove(&i)));
        let mut obj = Map::new();
        obj.insert("kind".into(), json!(canon.unwrap_or(kind.as_str())));
        obj.insert(
            "id".into(),
            id.map(Value::from).unwrap_or_else(|| json!(raw)),
        );
        if let Some(Value::Object(fields)) = detail {
            for (k, v) in fields {
                obj.insert(k, v);
            }
        }
        if let (Some(c), Some(i)) = (canon, id) {
            if c == "decision" || c == "system_pattern" {
                // Missing key = unanchored: the payload keeps the
                // unconditional empty array `anchors_for` returned.
                obj.insert(
                    "anchors".into(),
                    json!(anchor_map.remove(&(c, i)).unwrap_or_default()),
                );
            }
        }
        out.push(Value::Object(obj));
    }
    Ok(out)
}

/// Batched `IN` lookup for one member kind: id -> row fields. Id params
/// borrow (rule 002); the map is consumed by [`enrich_members`].
fn fetch_details(
    conn: &Connection,
    sql: &str,
    ids: &[i64],
    fields: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<Value>,
) -> Result<HashMap<i64, Value>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| {
        Ok((r.get::<_, i64>(0)?, fields(r)?))
    })?;
    let mut map = HashMap::with_capacity(ids.len());
    for row in rows {
        let (id, fields) = row?;
        map.insert(id, fields);
    }
    Ok(map)
}

/// Anchors for every decision/system_pattern id in `buckets`, in one
/// `IN`-list query — the batch counterpart to
/// [`crate::ops::anchor::anchors_for`], consumed by move in
/// [`enrich_members`]' fold-back loop (rule 004). Params borrow from
/// `buckets` (rule 002); keyed `(kind, id)` with per-item paths in
/// `item_anchors` insertion order, matching the single-item query.
fn fetch_member_anchors(
    conn: &Connection,
    buckets: &HashMap<&'static str, Vec<i64>>,
) -> Result<HashMap<(&'static str, i64), Vec<String>>> {
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
    for kind in ["decision", "system_pattern"] {
        if let Some(ids) = buckets.get(kind) {
            params.extend(ids.iter().map(|id| id as &dyn rusqlite::ToSql));
        }
    }
    if params.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "SELECT item_type, item_id, path FROM item_anchors \
         WHERE item_type IN ('decision', 'system_pattern') \
         AND item_id IN ({}) ORDER BY id ASC",
        crate::ops::sql_placeholders(params.len())
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut out: HashMap<(&'static str, i64), Vec<String>> = HashMap::new();
    for row in rows {
        let (item_type, item_id, path) = row?;
        // The WHERE clause already filters the kind; `item_id` is INTEGER
        // in `item_anchors`, so it keys a bucket entry directly.
        if let Some(canon) = enrichable_kind(&item_type) {
            out.entry((canon, item_id)).or_default().push(path);
        }
    }
    Ok(out)
}

/// Distinct anchor paths across the schema's anchored members.
pub fn member_anchors(conn: &Connection, schema_id: i64) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT a.path FROM item_anchors a \
         JOIN context_links l ON l.relationship_type = 'member_of' \
          AND l.target_item_type = 'schema' AND l.target_item_id = ?1 \
          AND l.source_item_type = a.item_type \
          AND a.item_id = CAST(l.source_item_id AS INTEGER) \
          AND l.source_item_id = CAST(a.item_id AS TEXT) \
         ORDER BY a.path",
    )?;
    let rows = stmt.query_map([schema_id], |r| r.get::<_, String>(0))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// The schema neighborhood: other schemas sharing at least one member, most
/// shared first. Bounded at 5 — a hint, not a walk.
pub fn neighborhood(conn: &Connection, schema_id: i64) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, COUNT(*) AS shared \
         FROM ( \
           SELECT DISTINCT source_item_type, source_item_id FROM context_links \
           WHERE relationship_type = 'member_of' \
             AND target_item_type = 'schema' AND target_item_id = CAST(?1 AS TEXT) \
         ) m \
         JOIN context_links l ON l.source_item_type = m.source_item_type \
          AND l.source_item_id = m.source_item_id \
          AND l.relationship_type = 'member_of' \
          AND l.target_item_type = 'schema' \
         JOIN schemas s ON s.id = CAST(l.target_item_id AS INTEGER) \
          AND l.target_item_id = CAST(s.id AS TEXT) \
         WHERE s.id != ?1 \
         GROUP BY s.id ORDER BY shared DESC, s.id LIMIT 5",
    )?;
    let rows = stmt.query_map([schema_id], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "shared_members": r.get::<_, i64>(2)?,
        }))
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// Active schemas whose member nodes anchor to the advised paths, given the
/// (item_type, item_id) pairs [`crate::ops::anchor::query_relevant_ids`]
/// resolved for those paths (AC-5). Each entry carries the schema's
/// trigger-and-rule summary so guidance reads before low-level constraints.
pub fn active_for_members(conn: &Connection, members: &[(String, i64)]) -> Result<Vec<Value>> {
    if members.is_empty() {
        return Ok(Vec::new());
    }
    let mut conditions = Vec::with_capacity(members.len());
    let mut params_vec = Vec::<&dyn rusqlite::ToSql>::with_capacity(members.len() * 2);
    for (item_type, item_id) in members {
        conditions.push("(l.source_item_type = ? AND l.source_item_id = CAST(? AS TEXT))");
        params_vec.push(item_type);
        params_vec.push(item_id);
    }
    let sql = format!(
        "SELECT s.id, s.name, s.statement, s.summary, s.scope_json, s.kind, MIN(a.path) \
         FROM schemas s \
         JOIN context_links l ON l.relationship_type = 'member_of' \
          AND l.target_item_type = 'schema' AND l.target_item_id = s.id \
         LEFT JOIN item_anchors a ON a.item_type = l.source_item_type \
          AND a.item_id = CAST(l.source_item_id AS INTEGER) \
          AND l.source_item_id = CAST(a.item_id AS TEXT) \
         WHERE s.status = 'active' AND ({}) \
         GROUP BY s.id ORDER BY s.id",
        conditions.join(" OR ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |r| {
        let scope_json: String = r.get(4)?;
        let anchor_path: Option<String> = r.get(6)?;
        let mut entry = json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "statement": r.get::<_, Option<String>>(2)?,
            "summary": r.get::<_, String>(3)?,
            "scope": parse_scope(&scope_json),
            "kind": r.get::<_, String>(5)?,
        });
        if let Some(p) = anchor_path {
            entry["matched_by"] = matched_by_json(super::propose::MatchVia::MemberAnchor, &p);
        }
        Ok(entry)
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// Active schemas whose `scope.paths` prefixes match `paths` with the
/// exact-or-under semantics of [`path_match_counts`] (spec 0007 AC-5).
pub fn active_for_scope(conn: &Connection, paths: &[String]) -> Result<Vec<Value>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.statement, s.summary, s.scope_json, s.kind \
         FROM schemas s WHERE s.status = 'active' ORDER BY s.id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (id, name, statement, summary, scope_json, kind) = r?;
        let scope = parse_scope(&scope_json);
        let matched = scope
            .paths
            .iter()
            .find(|sp| paths.iter().any(|target| path_matches(sp, target)))
            .cloned();
        if let Some(sp) = matched {
            out.push(json!({
                "id": id,
                "name": name,
                "statement": statement,
                "summary": summary,
                "scope": scope,
                "kind": kind,
                "matched_by": matched_by_json(super::propose::MatchVia::ScopePath, &sp),
            }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::SCHEMA;

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn schema_with_tags(conn: &Connection, id: i64, name: &str, source: &str, tags: &[&str]) {
        // Same shape `confirm()`'s centroid() writes: tag → member count.
        let mut counts = serde_json::Map::new();
        for t in tags {
            counts.insert((*t).to_string(), json!(1));
        }
        conn.execute(
            "INSERT INTO schemas (uuid, name, summary, summary_source, status, centroid_json, \
             created_at, updated_at) VALUES (?1, ?2, 's', ?3, 'active', ?4, 't0', 't0')",
            rusqlite::params![
                format!("u-{name}"),
                name,
                source,
                serde_json::to_string(&json!({ "tags": counts, "anchors": {} })).unwrap(),
            ],
        )
        .unwrap();
        let _ = id;
    }

    fn member(conn: &Connection, schema: i64, kind: &str, id: i64) {
        conn.execute(
            "INSERT INTO context_links (source_item_type, source_item_id, target_item_type, \
             target_item_id, relationship_type, timestamp) \
             VALUES (?1, ?2, 'schema', ?3, 'member_of', 't')",
            rusqlite::params![kind, id.to_string(), schema.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn record_surface_groups_one_event_and_prunes_old_rows() {
        let conn = mem_db();
        // An old row outside the window.
        conn.execute(
            "INSERT INTO retrieval_surfaces (ts, cmd, arg, node_kind, node_id) \
             VALUES ('2020-01-01T00:00:00Z', 'query', 'x', 'schema', 1)",
            [],
        )
        .unwrap();

        record_surface(&conn, "query", Some("gateway"), &[1], &[("decision", 7)]).unwrap();

        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM retrieval_surfaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 2, "old row pruned, two event rows remain: {total}");
        let rows: Vec<(String, String, i64)> = {
            let mut stmt = conn
                .prepare("SELECT ts, node_kind, node_id FROM retrieval_surfaces ORDER BY node_id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, "schema");
        assert_eq!(rows[1].1, "decision");
        assert_eq!(rows[0].0, rows[1].0, "co-surfaced rows share the event ts");
    }

    #[test]
    fn prime_block_ranks_reward_then_centrality_then_agent() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "core", "drafted", &["core"]);
        schema_with_tags(&conn, 2, "cli", "agent", &["cli"]);
        schema_with_tags(&conn, 3, "render", "drafted", &["render"]);
        member(&conn, 1, "decision", 1);
        member(&conn, 1, "decision", 2);
        member(&conn, 2, "decision", 3);
        member(&conn, 3, "decision", 4);
        member(&conn, 3, "decision", 5);
        // reward: 2 hits for schema 2, 1 for schema 1, 0 for schema 3.
        for _ in 0..2 {
            record_surface(&conn, "query", Some("x"), &[2], &[]).unwrap();
        }
        record_surface(&conn, "prime", None, &[1], &[]).unwrap();

        let block = prime_block(&conn, 3, &[], &[]).unwrap();
        let ids: Vec<i64> = block.iter().map(|s| s["id"].as_i64().unwrap()).collect();
        assert_eq!(
            ids,
            vec![2, 1, 3],
            "reward hits dominate: 2 (2 hits), 1 (1 hit), 3 (0 hits)"
        );
        assert_eq!(block[0]["reward_hits"], 2);
        assert_eq!(block[0]["summary_source"], "agent");
    }

    #[test]
    fn prime_block_surfaces_kind_from_schemas_table() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "routine", "drafted", &["routine"]);
        schema_with_tags(&conn, 2, "pile", "drafted", &["pile"]);
        // The scan's kind pass + confirm copy stamp labeled rows; a row that
        // predates a relabel keeps the v14 default and must display as-is.
        conn.execute(
            "UPDATE schemas SET kind = 'story', kind_reasons_json = ?1 \
             WHERE name = 'routine'",
            rusqlite::params![serde_json::to_string(&["One awake stretch."]).unwrap()],
        )
        .unwrap();

        let block = prime_block(&conn, 3, &[], &[]).unwrap();
        let by_name = |name: &str| block.iter().find(|s| s["name"] == name).unwrap().clone();
        assert_eq!(by_name("routine")["kind"], "story");
        assert_eq!(by_name("pile")["kind"], "unclear");
    }

    #[test]
    fn prime_block_ranks_path_anchored_schemas_above_unanchored() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "deploy", "drafted", &["deploy"]);
        schema_with_tags(&conn, 2, "pile", "agent", &["pile"]);
        member(&conn, 1, "decision", 1);
        member(&conn, 2, "decision", 2);
        member(&conn, 2, "decision", 3);
        conn.execute(
            "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
             VALUES ('decision', 1, 'src/deploy.rs', 't')",
            [],
        )
        .unwrap();

        // Path match leads even though schema 2 is agent-authored with more
        // members: context (AC-6) outranks the classic reward/centrality tiers.
        let target = ["src/deploy.rs".to_string()];
        let block = prime_block(&conn, 5, &target, &[]).unwrap();
        assert_eq!(block[0]["id"], 1, "path-anchored schema leads");
        assert_eq!(block[0]["summary"], "s", "entry carries its rule summary");
        assert_eq!(block[0]["context_matches"], 1);
        assert_eq!(block[1]["id"], 2);
        assert_eq!(block[1]["context_matches"], 0);

        // Parent path resolves too (anchor under the path).
        let parent = ["src".to_string()];
        let block = prime_block(&conn, 5, &parent, &[]).unwrap();
        assert_eq!(block[0]["id"], 1);

        // Unrelated path: no anchor resolves, so the classic order applies
        // (centrality 2 beats 1) — no accidental reordering.
        let stray = ["docs/other.md".to_string()];
        let block = prime_block(&conn, 5, &stray, &[]).unwrap();
        assert_eq!(block[0]["id"], 2);
        assert_eq!(block[1]["id"], 1);
    }

    #[test]
    fn prime_block_ranks_tag_matching_schemas_above_unanchored() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "pipeline", "drafted", &["render_pipeline"]);
        schema_with_tags(&conn, 2, "pile", "agent", &["unrelated"]);
        member(&conn, 1, "decision", 1);
        member(&conn, 2, "decision", 2);
        member(&conn, 2, "decision", 3);

        // Tag vocabulary is convention-matched: snake_case centroid tag vs
        // kebab-case target.
        let matching = ["render-pipeline".to_string()];
        let block = prime_block(&conn, 5, &[], &matching).unwrap();
        assert_eq!(block[0]["id"], 1, "tag-matching schema leads");
        assert_eq!(block[0]["context_matches"], 2);
        assert_eq!(block[1]["id"], 2);
        assert_eq!(block[1]["context_matches"], 0);

        // Unrelated tag: unchanged classic order (centrality 2 beats 1).
        let stray = ["deploy".to_string()];
        let block = prime_block(&conn, 5, &[], &stray).unwrap();
        assert_eq!(block[0]["id"], 2);
        assert_eq!(block[1]["id"], 1);
    }

    #[test]
    fn centroid_match_is_convention_aware_and_ranked() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "gateway", "drafted", &["api_gateway"]);
        schema_with_tags(&conn, 2, "render", "agent", &["render pipeline"]);

        // camelCase and kebab-case queries match snake_case tags.
        let hits = centroid_match(&conn, "ApiGateway routing", 3).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["name"], "gateway");

        let hits = centroid_match(&conn, "render-pipeline", 3).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["name"], "render");

        // No overlap: empty — the caller falls through unchanged.
        assert!(centroid_match(&conn, "unrelated wibble", 3)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn composite_helpers_return_members_anchors_and_neighborhood() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "core", "agent", &["core"]);
        schema_with_tags(&conn, 2, "side", "drafted", &["side"]);
        member(&conn, 1, "decision", 1);
        member(&conn, 1, "decision", 2);
        member(&conn, 2, "decision", 2); // shared member → neighborhood
        conn.execute(
            "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
             VALUES ('decision', 1, 'src/a.rs', 't')",
            [],
        )
        .unwrap();

        let members = member_refs(&conn, 1).unwrap();
        assert_eq!(
            members,
            vec![
                ("decision".to_string(), "1".to_string()),
                ("decision".to_string(), "2".to_string())
            ]
        );

        let anchors = member_anchors(&conn, 1).unwrap();
        assert_eq!(anchors, vec!["src/a.rs".to_string()]);

        let hood = neighborhood(&conn, 1).unwrap();
        assert_eq!(hood.len(), 1);
        assert_eq!(hood[0]["id"], 2);
        assert_eq!(hood[0]["shared_members"], 1);
    }

    #[test]
    fn active_for_scope_matches_exact_and_under_and_sets_matched_by() {
        let conn = mem_db();
        conn.execute(
            "INSERT INTO schemas (uuid, name, statement, summary, summary_source, scope_json, \
             status, kind, centroid_json, created_at, updated_at) \
             VALUES ('u-mara', 'mara-broken-leader', 'Mara believes she is broken', \
             'When writing Mara: keep self-doubt', 'agent', \
             '{\"tags\":[\"mara\"],\"paths\":[\"manuscript\"]}', \
             'active', 'schema', '{}', 't0', 't0')",
            [],
        )
        .unwrap();

        let hits = active_for_scope(&conn, &["manuscript/ch19.md".to_string()]).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["name"], "mara-broken-leader");
        assert_eq!(hits[0]["statement"], "Mara believes she is broken");
        assert_eq!(
            hits[0]["matched_by"],
            json!({"via": "scope_path", "value": "manuscript"})
        );

        // Unrelated prefix with shared substring (`manuscripts/x.md`) must not match.
        assert!(
            active_for_scope(&conn, &["manuscripts/ch19.md".to_string()])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn prime_block_and_centroid_match_use_scope_and_prioritize_matched_by() {
        let conn = mem_db();
        conn.execute(
            "INSERT INTO schemas (uuid, name, statement, summary, summary_source, scope_json, \
             status, kind, centroid_json, created_at, updated_at) \
             VALUES ('u-mara', 'mara-broken-leader', 'Mara believes she is broken', \
             'When writing Mara: keep self-doubt', 'agent', \
             '{\"tags\":[\"mara\"],\"paths\":[\"manuscript\"]}', \
             'active', 'schema', '{\"tags\":{\"wound\":2},\"anchors\":{}}', 't0', 't0')",
            [],
        )
        .unwrap();
        member(&conn, 1, "decision", 1);
        conn.execute(
            "INSERT INTO item_anchors (item_type, item_id, path, timestamp) \
             VALUES ('decision', 1, 'manuscript/ch01.md', 't0')",
            [],
        )
        .unwrap();

        // Unscoped prime omits matched_by (context_matches == 0).
        let unscoped = prime_block(&conn, 3, &[], &[]).unwrap();
        assert_eq!(unscoped[0]["context_matches"], 0);
        assert!(unscoped[0].get("matched_by").is_none());

        // Priority 1: member_anchor beats scope_path, scope_tag, member_tag.
        let by_anchor = prime_block(
            &conn,
            3,
            &["manuscript/ch01.md".to_string()],
            &["mara".to_string()],
        )
        .unwrap();
        assert_eq!(
            by_anchor[0]["matched_by"],
            json!({"via": "member_anchor", "value": "manuscript/ch01.md"})
        );

        // Priority 2: scope_path (new chapter unanchored by any member) beats scope_tag.
        let by_scope_path = prime_block(
            &conn,
            3,
            &["manuscript/ch19.md".to_string()],
            &["mara".to_string()],
        )
        .unwrap();
        assert_eq!(
            by_scope_path[0]["matched_by"],
            json!({"via": "scope_path", "value": "manuscript"})
        );

        // Priority 3: scope_tag beats member_tag.
        let by_scope_tag =
            prime_block(&conn, 3, &[], &["mara".to_string(), "wound".to_string()]).unwrap();
        assert_eq!(
            by_scope_tag[0]["matched_by"],
            json!({"via": "scope_tag", "value": "mara"})
        );

        // Priority 4: member_tag when only centroid tag matches.
        let by_member_tag = prime_block(&conn, 3, &[], &["wound".to_string()]).unwrap();
        assert_eq!(
            by_member_tag[0]["matched_by"],
            json!({"via": "member_tag", "value": "wound"})
        );

        // centroid_match also matches scope.tags and scope.paths and attaches matched_by.
        let q_scope_tag = centroid_match(&conn, "mara captain", 3).unwrap();
        assert_eq!(q_scope_tag.len(), 1);
        assert_eq!(
            q_scope_tag[0]["matched_by"],
            json!({"via": "scope_tag", "value": "mara"})
        );
        let q_scope_path = centroid_match(&conn, "manuscript draft", 3).unwrap();
        assert_eq!(
            q_scope_path[0]["matched_by"],
            json!({"via": "scope_path", "value": "manuscript"})
        );
    }

    fn explain_details(conn: &Connection, sql: &str) -> Vec<String> {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        stmt.query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn member_anchors_active_for_members_and_neighborhood_use_sargable_indexes() {
        let conn = mem_db();

        let member_anchors_plan = explain_details(
            &conn,
            "SELECT DISTINCT a.path FROM item_anchors a \
             JOIN context_links l ON l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' AND l.target_item_id = '1' \
              AND l.source_item_type = a.item_type \
              AND a.item_id = CAST(l.source_item_id AS INTEGER) \
              AND l.source_item_id = CAST(a.item_id AS TEXT) \
             ORDER BY a.path",
        );
        assert!(
            member_anchors_plan.iter().any(|d| {
                d.contains("(item_type=? AND item_id=?)")
                    && (d.contains("idx_anchors_item")
                        || d.contains("sqlite_autoindex_item_anchors_1"))
            }),
            "member_anchors must seek item_anchors by (item_type, item_id): {member_anchors_plan:?}"
        );
        assert!(
            !member_anchors_plan.iter().any(|d| d.contains("SCAN a")),
            "member_anchors must not full-scan item_anchors: {member_anchors_plan:?}"
        );

        let active_plan = explain_details(
            &conn,
            "SELECT s.id, s.name, s.statement, s.summary, s.scope_json, s.kind, MIN(a.path) \
             FROM schemas s \
             JOIN context_links l ON l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' AND l.target_item_id = s.id \
             LEFT JOIN item_anchors a ON a.item_type = l.source_item_type \
              AND a.item_id = CAST(l.source_item_id AS INTEGER) \
              AND l.source_item_id = CAST(a.item_id AS TEXT) \
             WHERE s.status = 'active' AND (l.source_item_type = 'decision' AND l.source_item_id = '1') \
             GROUP BY s.id ORDER BY s.id",
        );
        assert!(
            active_plan.iter().any(|d| {
                d.contains("(item_type=? AND item_id=?)")
                    && (d.contains("idx_anchors_item")
                        || d.contains("sqlite_autoindex_item_anchors_1"))
            }),
            "active_for_members must seek item_anchors by (item_type, item_id): {active_plan:?}"
        );

        let hood_plan = explain_details(
            &conn,
            "SELECT s.id, s.name, COUNT(*) AS shared \
             FROM ( \
               SELECT DISTINCT source_item_type, source_item_id FROM context_links \
               WHERE relationship_type = 'member_of' \
                 AND target_item_type = 'schema' AND target_item_id = CAST(1 AS TEXT) \
             ) m \
             JOIN context_links l ON l.source_item_type = m.source_item_type \
              AND l.source_item_id = m.source_item_id \
              AND l.relationship_type = 'member_of' \
              AND l.target_item_type = 'schema' \
             JOIN schemas s ON s.id = CAST(l.target_item_id AS INTEGER) \
              AND l.target_item_id = CAST(s.id AS TEXT) \
             WHERE s.id != 1 \
             GROUP BY s.id ORDER BY shared DESC, s.id LIMIT 5",
        );
        assert!(
            hood_plan.iter().any(|d| d.contains("ix_links_target")),
            "neighborhood must use ix_links_target: {hood_plan:?}"
        );
        assert!(
            hood_plan.iter().any(|d| d.contains("ix_links_source")),
            "neighborhood must use ix_links_source: {hood_plan:?}"
        );
        assert!(
            !hood_plan.iter().any(|d| {
                d.starts_with("SCAN context_links")
                    || d.starts_with("SCAN l")
                    || d.starts_with("SCAN schemas")
                    || d.starts_with("SCAN s")
            }),
            "neighborhood must avoid full table scans on context_links/schemas: {hood_plan:?}"
        );
    }

    #[test]
    fn neighborhood_orders_by_shared_members_and_dedups_source_membership() {
        let conn = mem_db();
        schema_with_tags(&conn, 1, "alpha", "agent", &["a"]);
        schema_with_tags(&conn, 2, "beta", "agent", &["b"]);
        schema_with_tags(&conn, 3, "gamma", "agent", &["c"]);
        // Duplicate member_of row on schema 1 must not double-count shared members.
        member(&conn, 1, "decision", 10);
        member(&conn, 1, "decision", 10);
        member(&conn, 1, "decision", 20);
        member(&conn, 1, "system_pattern", 30);

        member(&conn, 2, "decision", 10);
        member(&conn, 3, "decision", 10);
        member(&conn, 3, "system_pattern", 30);

        let hood = neighborhood(&conn, 1).unwrap();
        assert_eq!(
            hood,
            vec![
                json!({"id": 3, "name": "gamma", "shared_members": 2}),
                json!({"id": 2, "name": "beta", "shared_members": 1}),
            ]
        );
    }
}
