use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

const FX_SEED: u64 = 0x517c_c1b7_2722_0a95;

#[allow(dead_code)] // Wired across graph and schema maps in Waves 1-2
#[derive(Default, Clone)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[allow(dead_code)] // Wired across graph and schema maps in Waves 1-2
    #[inline]
    fn add_to_hash(&mut self, i: u64) {
        self.hash = (self.hash.rotate_left(5) ^ i).wrapping_mul(FX_SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while let Some((&chunk, rest)) = bytes.split_first_chunk::<8>() {
            self.add_to_hash(u64::from_ne_bytes(chunk));
            bytes = rest;
        }
        if let Some((&chunk, rest)) = bytes.split_first_chunk::<4>() {
            self.add_to_hash(u32::from_ne_bytes(chunk) as u64);
            bytes = rest;
        }
        if let Some((&chunk, rest)) = bytes.split_first_chunk::<2>() {
            self.add_to_hash(u16::from_ne_bytes(chunk) as u64);
            bytes = rest;
        }
        if let Some(&byte) = bytes.first() {
            self.add_to_hash(byte as u64);
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_to_hash(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

#[allow(dead_code)] // Wired across graph and schema maps in Waves 1-2
pub(crate) type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

#[allow(dead_code)] // Wired across graph and schema maps in Waves 1-2
pub(crate) type FxHashSet<T> = HashSet<T, BuildHasherDefault<FxHasher>>;

/// Single source of truth for the decisions row projection. SELECT lists must
/// embed this (or `DECISION_COLS_QUALIFIED`) so column order can never drift
/// from positional row parsers.
pub const DECISION_COLS: &str = "id, uuid, summary, rationale, implementation_details, tags, timestamp, status, commit_sha, importance, access_count, last_accessed_at, archived, contract";

/// `DECISION_COLS` qualified with the `d` table alias at compile time.
pub const DECISION_COLS_QUALIFIED: &str = "d.id, d.uuid, d.summary, d.rationale, d.implementation_details, d.tags, d.timestamp, d.status, d.commit_sha, d.importance, d.access_count, d.last_accessed_at, d.archived, d.contract";

/// `DECISION_COLS` qualified with the `d` table alias, zero-alloc static slice.
#[inline]
pub fn decision_cols_qualified() -> &'static str {
    DECISION_COLS_QUALIFIED
}

#[derive(Serialize)]
pub struct Decision {
    pub id: i64,
    pub uuid: String,
    pub summary: String,
    pub rationale: Option<String>,
    pub implementation_details: Option<String>,
    pub tags: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    pub timestamp: String,
    #[serde(skip_serializing_if = "is_active")]
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pr_urls: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<String>,
    #[serde(skip_serializing_if = "is_default_importance")]
    pub importance: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_accessed_at: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub access_count: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub archived: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

impl Decision {
    /// Parse a `Decision` positionally from columns `0..=13` in exact [`DECISION_COLS`] order.
    pub fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let tags = match row.get_ref(5)?.as_str_or_null()? {
            Some(s) => match serde_json::from_str::<Value>(s) {
                Ok(v) if !v.is_null() => Some(v),
                _ => None,
            },
            None => None,
        };

        Ok(Self {
            id: row.get(0)?,
            uuid: row.get(1)?,
            summary: row.get(2)?,
            rationale: row.get(3)?,
            implementation_details: row.get(4)?,
            tags,
            timestamp: row.get(6)?,
            status: row.get(7)?,
            commit_sha: row.get(8)?,
            pr_urls: Vec::new(),
            anchors: Vec::new(),
            importance: row.get(9)?,
            access_count: row.get(10)?,
            last_accessed_at: row.get(11)?,
            archived: row.get(12)?,
            contract: row.get(13)?,
            score: None,
        })
    }
}

#[derive(Serialize)]
pub struct Progress {
    pub id: i64,
    pub timestamp: String,
    pub status: String,
    pub description: String,
    pub parent_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
}

#[derive(Serialize)]
pub struct Pattern {
    pub id: i64,
    pub uuid: String,
    pub name: String,
    pub description: Option<String>,
    pub tags: Option<Value>,
    pub timestamp: String,
    /// Machine-checkable expression kind: "regex" | "ast" (NULL = prose-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_kind: Option<String>,
    /// The check expression (regex source or ast-grep pattern); NULL when prose-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_expr: Option<String>,
    /// Enforcement severity: "info" | "warn" | "error".
    pub severity: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pr_urls: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<String>,
    #[serde(skip_serializing_if = "is_default_importance")]
    pub importance: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_accessed_at: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub access_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(skip_serializing_if = "is_zero")]
    pub archived: i64,
    /// Stored consolidation confidence in (0, 1]; 1.0 = full trust.
    pub confidence: f64,
    /// When confidence was last confirmed; NULL = treat creation timestamp as anchor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_confirmed_at: Option<String>,
    /// Read-time confidence: stored value decayed from its last confirmation.
    pub effective_confidence: f64,
}

#[derive(Serialize)]
pub struct CustomData {
    pub id: i64,
    pub category: String,
    pub key: String,
    pub value: Value,
    pub timestamp: String,
}

fn default_link_origin() -> String {
    "manual".to_string()
}

fn default_link_weight() -> f64 {
    1.0
}

/// Direction of a link relative to a queried item, reported by `link list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Direction {
    #[serde(rename = "outgoing")]
    Outgoing,
    #[serde(rename = "incoming")]
    Incoming,
}

#[derive(Serialize, Deserialize)]
pub struct Link {
    pub id: i64,
    pub source_item_type: String,
    pub source_item_id: String,
    pub target_item_type: String,
    pub target_item_id: String,
    pub relationship_type: String,
    #[serde(default)]
    pub description: Option<String>,
    pub timestamp: String,
    #[serde(default = "default_link_origin")]
    pub origin: String,
    #[serde(default = "default_link_weight")]
    pub weight: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
}

#[derive(Serialize)]
pub struct ContextDoc {
    pub content: Value,
    pub version: i64,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct HistoryRow {
    pub version: i64,
    pub content: Value,
    pub timestamp: String,
    pub change_source: Option<String>,
}

fn is_active(s: &String) -> bool {
    s == "active"
}

fn is_default_importance(n: &i64) -> bool {
    *n == 5
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Parse the `tags` column as stored by `decision log` / `pattern add`: a
/// JSON array is the canonical format. Rows written before tags became
/// structured (and hand-seeded fixtures) may carry plain comma text, so a
/// comma split is the documented fallback; JSON parsing wins whenever it
/// applies. Single shared source: `graph::rebuild` and `schemas::confirm`
/// must not drift on tag semantics.
pub(crate) fn parse_tags(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    if let Ok(tags) = serde_json::from_str::<Vec<String>>(raw) {
        return tags;
    }
    raw.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect()
}

/// Database table backing each member kind (the graph's node universe).
pub(crate) fn kind_table(kind: &str) -> Option<&'static str> {
    match kind {
        "decision" => Some("decisions"),
        "system_pattern" => Some("system_patterns"),
        "progress_entry" => Some("progress_entries"),
        "custom_data" => Some("custom_data"),
        "code" => Some("code_nodes"),
        "schema" => Some("schemas"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        decision_cols_qualified, parse_tags, Decision, FxHashMap, FxHashSet, DECISION_COLS,
        DECISION_COLS_QUALIFIED,
    };

    #[test]
    fn parse_tags_handles_json_and_plain_text() {
        assert_eq!(
            parse_tags(Some(r#"["core","graph"]"#)),
            vec!["core", "graph"]
        );
        assert_eq!(parse_tags(Some("core, graph")), vec!["core", "graph"]);
        assert_eq!(parse_tags(Some("")), Vec::<String>::new());
        assert_eq!(parse_tags(None), Vec::<String>::new());
    }

    #[test]
    fn decision_cols_qualified_matches_prefixed_decision_cols() {
        let mut expected = String::new();
        for (i, col) in DECISION_COLS.split(", ").enumerate() {
            if i > 0 {
                expected.push_str(", ");
            }
            expected.push_str("d.");
            expected.push_str(col);
        }
        assert_eq!(DECISION_COLS_QUALIFIED, expected);
        assert_eq!(decision_cols_qualified(), DECISION_COLS_QUALIFIED);
    }

    #[test]
    fn decision_from_row_matches_schema_projection() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::schema::SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO decisions (uuid, timestamp, summary, rationale, implementation_details, tags, status, commit_sha, importance, access_count, last_accessed_at, archived, contract) \
             VALUES ('u-1', '2026-11-12T00:00:00Z', 'Sum', 'Rat', 'Impl', '[\"perf\",\"wave0\"]', 'superseded', 'abc1234', 8, 3, '2026-11-12T01:00:00Z', 1, 'fn foo()')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (uuid, timestamp, summary) VALUES ('u-2', '2026-11-12T02:00:00Z', 'Minimal')",
            [],
        )
        .unwrap();

        let sql = format!("SELECT {DECISION_COLS} FROM decisions ORDER BY id ASC");
        let mut stmt = conn.prepare(&sql).unwrap();
        let rows: Vec<Decision> = stmt
            .query_map([], Decision::from_row)
            .unwrap()
            .map(|r| r.unwrap())
            .collect();

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, 1);
        assert_eq!(rows[0].uuid, "u-1");
        assert_eq!(rows[0].summary, "Sum");
        assert_eq!(rows[0].rationale.as_deref(), Some("Rat"));
        assert_eq!(rows[0].implementation_details.as_deref(), Some("Impl"));
        assert_eq!(rows[0].tags, Some(serde_json::json!(["perf", "wave0"])));
        assert_eq!(rows[0].timestamp, "2026-11-12T00:00:00Z");
        assert_eq!(rows[0].status, "superseded");
        assert_eq!(rows[0].commit_sha.as_deref(), Some("abc1234"));
        assert_eq!(rows[0].importance, 8);
        assert_eq!(rows[0].access_count, 3);
        assert_eq!(
            rows[0].last_accessed_at.as_deref(),
            Some("2026-11-12T01:00:00Z")
        );
        assert_eq!(rows[0].archived, 1);
        assert_eq!(rows[0].contract.as_deref(), Some("fn foo()"));
        assert!(rows[0].pr_urls.is_empty());
        assert!(rows[0].anchors.is_empty());
        assert!(rows[0].score.is_none());

        assert_eq!(rows[1].id, 2);
        assert_eq!(rows[1].uuid, "u-2");
        assert_eq!(rows[1].summary, "Minimal");
        assert!(rows[1].rationale.is_none());
        assert!(rows[1].tags.is_none());
        assert_eq!(rows[1].status, "active");
        assert_eq!(rows[1].importance, 5);
        assert_eq!(rows[1].access_count, 0);
        assert_eq!(rows[1].archived, 0);
        assert!(rows[1].contract.is_none());
    }

    #[test]
    fn fx_collections_roundtrip() {
        let mut map: FxHashMap<i64, &str> = FxHashMap::default();
        map.insert(42, "wave0");
        assert_eq!(map.get(&42), Some(&"wave0"));

        let mut set: FxHashSet<String> = FxHashSet::default();
        assert!(set.insert("decision:1".to_string()));
        assert!(!set.insert("decision:1".to_string()));
    }
}
