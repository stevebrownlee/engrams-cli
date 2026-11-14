//! In-memory graph model + analytics.
//!
//! The knowledge base is tiny (KBs), so the whole graph is loaded and
//! analytics are computed in memory. Two projections are kept: a weighted
//! **undirected** adjacency (degree, components, path, neighbors, density)
//! and the raw **directed** edge list (PageRank). Symmetric relationships
//! (per `rel::is_symmetric`) contribute both directions to PageRank.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::VecDeque;

use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::models::{FxHashMap, FxHashSet};

use super::rel;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    Code,
    CustomData,
    Decision,
    Pr,
    ProgressEntry,
    Schema,
    SystemPattern,
    Other(Box<str>),
}

impl NodeKind {
    #[inline]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Code => "code",
            Self::CustomData => "custom_data",
            Self::Decision => "decision",
            Self::Pr => "pr",
            Self::ProgressEntry => "progress_entry",
            Self::Schema => "schema",
            Self::SystemPattern => "system_pattern",
            Self::Other(s) => s,
        }
    }

    /// Fold CLI short/hyphenated aliases onto canonical node kinds while
    /// preserving any unknown kind verbatim.
    #[inline]
    pub fn from_alias(raw: &str) -> Self {
        match raw {
            "pattern" | "system-pattern" | "system_pattern" => Self::SystemPattern,
            "progress" | "progress-entry" | "progress_entry" => Self::ProgressEntry,
            "custom" | "custom-data" | "custom_data" => Self::CustomData,
            other => Self::from(other),
        }
    }
}

impl From<&str> for NodeKind {
    #[inline]
    fn from(raw: &str) -> Self {
        match raw {
            "code" => Self::Code,
            "custom_data" => Self::CustomData,
            "decision" => Self::Decision,
            "pr" => Self::Pr,
            "progress_entry" => Self::ProgressEntry,
            "schema" => Self::Schema,
            "system_pattern" => Self::SystemPattern,
            other => Self::Other(other.into()),
        }
    }
}

impl Ord for NodeKind {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl PartialOrd for NodeKind {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn fmt_i64_bytes(n: i64, buf: &mut [u8; 20]) -> &[u8] {
    if n == 0 {
        buf[19] = b'0';
        return &buf[19..20];
    }
    let neg = n < 0;
    let mut mag: u64 = n.unsigned_abs();
    let mut pos = 20;
    while mag > 0 {
        pos -= 1;
        buf[pos] = b'0' + (mag % 10) as u8;
        mag /= 10;
    }
    if neg {
        pos -= 1;
        buf[pos] = b'-';
    }
    &buf[pos..20]
}

#[inline]
fn parse_canonical_i64(s: &str) -> Option<i64> {
    match s.as_bytes() {
        b"0" => Some(0),
        [b'1'..=b'9', ..] => s.parse::<i64>().ok(),
        [b'-', b'1'..=b'9', ..] => s.parse::<i64>().ok(),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeId {
    Int(i64),
    Str(Box<str>),
}

impl NodeId {
    #[inline]
    pub const fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Str(_) => None,
        }
    }

    #[inline]
    pub fn as_bytes<'a>(&'a self, buf: &'a mut [u8; 20]) -> &'a [u8] {
        match self {
            Self::Int(n) => fmt_i64_bytes(*n, buf),
            Self::Str(s) => s.as_bytes(),
        }
    }

    #[inline]
    pub fn as_str<'a>(&'a self, buf: &'a mut [u8; 20]) -> &'a str {
        match self {
            Self::Int(n) => {
                let bytes = fmt_i64_bytes(*n, buf);
                std::str::from_utf8(bytes).expect("ASCII decimal digits")
            }
            Self::Str(s) => s,
        }
    }
}

impl From<i64> for NodeId {
    #[inline]
    fn from(id: i64) -> Self {
        Self::Int(id)
    }
}

impl From<&str> for NodeId {
    #[inline]
    fn from(raw: &str) -> Self {
        match parse_canonical_i64(raw) {
            Some(n) => Self::Int(n),
            None => Self::Str(raw.into()),
        }
    }
}

impl Ord for NodeId {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let mut b1 = [0u8; 20];
        let mut b2 = [0u8; 20];
        self.as_bytes(&mut b1).cmp(other.as_bytes(&mut b2))
    }
}

impl PartialOrd for NodeId {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NodeKey {
    pub kind: NodeKind,
    pub id: NodeId,
}

impl NodeKey {
    #[inline]
    pub const fn new_int(kind: NodeKind, id: i64) -> Self {
        Self {
            kind,
            id: NodeId::Int(id),
        }
    }

    #[inline]
    pub fn from_strs(kind: &str, id: &str) -> Self {
        Self {
            kind: NodeKind::from(kind),
            id: NodeId::from(id),
        }
    }

    #[inline]
    pub fn kind_str(&self) -> &str {
        self.kind.as_str()
    }

    #[inline]
    pub fn id_str<'a>(&'a self, buf: &'a mut [u8; 20]) -> &'a str {
        self.id.as_str(buf)
    }
}

impl Ord for NodeKey {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.kind
            .cmp(&other.kind)
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for NodeKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
pub fn intern_rel(raw: &str) -> Cow<'static, str> {
    if let Some(spec) = rel::lookup(raw) {
        return Cow::Borrowed(spec.canonical);
    }
    if let Some(inv) = rel::lookup_inverse(raw) {
        return Cow::Borrowed(inv);
    }
    Cow::Owned(raw.to_owned())
}

#[inline]
pub fn intern_origin(raw: &str) -> Cow<'static, str> {
    match raw {
        "manual" => Cow::Borrowed("manual"),
        "derived" => Cow::Borrowed("derived"),
        "user" => Cow::Borrowed("user"),
        "derived_inverse" => Cow::Borrowed("derived_inverse"),
        "inverse" => Cow::Borrowed("inverse"),
        "anchor" => Cow::Borrowed("anchor"),
        "co_anchor" => Cow::Borrowed("co_anchor"),
        "co_change" => Cow::Borrowed("co_change"),
        "cochange" => Cow::Borrowed("cochange"),
        "ast_import" => Cow::Borrowed("ast_import"),
        other => Cow::Owned(other.to_owned()),
    }
}

pub struct Edge {
    pub src: usize,
    pub tgt: usize,
    pub weight: f64,
    pub rel: Cow<'static, str>,
    pub origin: Cow<'static, str>,
    pub symmetric: bool,
}

pub struct Graph {
    pub nodes: Vec<NodeKey>,
    index: FxHashMap<NodeKey, usize>,
    pub edges: Vec<Edge>,
    undirected: Vec<Vec<(usize, f64, Cow<'static, str>)>>, // (neighbor, weight, rel)
}

fn intern(nodes: &mut Vec<NodeKey>, index: &mut FxHashMap<NodeKey, usize>, key: NodeKey) -> usize {
    if let Some(&i) = index.get(&key) {
        return i;
    }
    let i = nodes.len();
    nodes.push(key.clone());
    index.insert(key, i);
    i
}

pub fn fmt_node(key: &NodeKey) -> String {
    let mut buf = [0u8; 20];
    let kind = key.kind_str();
    let id = key.id_str(&mut buf);
    let mut out = String::with_capacity(kind.len() + 1 + id.len());
    out.push_str(kind);
    out.push(':');
    out.push_str(id);
    out
}

pub fn load(conn: &Connection) -> Result<Graph> {
    let mut nodes: Vec<NodeKey> = Vec::new();
    let mut index: FxHashMap<NodeKey, usize> = FxHashMap::default();

    // Node universe: every knowledge item + schema + code node.
    for (table, kind) in [
        ("decisions", NodeKind::Decision),
        ("system_patterns", NodeKind::SystemPattern),
        ("progress_entries", NodeKind::ProgressEntry),
        ("custom_data", NodeKind::CustomData),
        ("code_nodes", NodeKind::Code),
        ("schemas", NodeKind::Schema),
    ] {
        let mut stmt = conn.prepare(&format!("SELECT id FROM {}", table))?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        for r in rows {
            intern(&mut nodes, &mut index, NodeKey::new_int(kind.clone(), r?));
        }
    }

    // Edges: all context_links (manual + derived). Endpoints not in the
    // tables above (e.g. `pr:<id>`) are interned on first sight.
    let mut edges = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT source_item_type, source_item_id, target_item_type, target_item_id, \
             relationship_type, weight, origin FROM context_links ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let st = row.get_ref(0)?.as_str()?;
            let si = row.get_ref(1)?.as_str()?;
            let tt = row.get_ref(2)?.as_str()?;
            let ti = row.get_ref(3)?.as_str()?;
            let rel_raw = row.get_ref(4)?.as_str()?;
            let weight = row.get::<_, f64>(5)?;
            let origin_raw = row.get_ref(6)?.as_str()?;
            Ok((
                NodeKey::from_strs(st, si),
                NodeKey::from_strs(tt, ti),
                intern_rel(rel_raw),
                weight,
                intern_origin(origin_raw),
            ))
        })?;
        for r in rows {
            let (src_key, tgt_key, relationship, weight, origin) = r?;
            let src = intern(&mut nodes, &mut index, src_key);
            let tgt = intern(&mut nodes, &mut index, tgt_key);
            let symmetric = rel::is_symmetric(&relationship);
            edges.push(Edge {
                src,
                tgt,
                weight,
                rel: relationship,
                origin,
                symmetric,
            });
        }
    }

    let mut undirected = vec![Vec::new(); nodes.len()];
    for e in &edges {
        undirected[e.src].push((e.tgt, e.weight, e.rel.clone()));
        if e.src != e.tgt {
            undirected[e.tgt].push((e.src, e.weight, e.rel.clone()));
        }
    }

    Ok(Graph {
        nodes,
        index,
        edges,
        undirected,
    })
}

impl Graph {
    /// Membership probe for the overlay ghost filter: true when `key` is
    /// in this graph's node universe.
    pub fn contains(&self, key: &NodeKey) -> bool {
        self.index.contains_key(key)
    }

    /// Weighted degree per node (sum of incident undirected edge weights).
    /// Empty sums are normalized: Rust's `sum()` yields `-0.0` for empty iterators.
    pub fn degree(&self) -> Vec<f64> {
        self.undirected
            .iter()
            .map(|nbrs| {
                let s: f64 = nbrs.iter().map(|(_, w, _)| w).sum();
                if s == 0.0 {
                    0.0
                } else {
                    s
                }
            })
            .collect()
    }

    /// PageRank over the directed edge list; symmetric rels contribute both
    /// directions. Damping 0.85, ≤100 iterations, L1 stop < 1e-6, dangling
    /// mass redistributed uniformly. Empty graph → empty vec.
    pub fn pagerank(&self) -> Vec<f64> {
        let n = self.nodes.len();
        if n == 0 {
            return Vec::new();
        }
        let mut out: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        for e in &self.edges {
            out[e.src].push((e.tgt, e.weight));
            if e.symmetric && e.src != e.tgt {
                out[e.tgt].push((e.src, e.weight));
            }
        }
        let out_sum: Vec<f64> = out
            .iter()
            .map(|v| v.iter().map(|(_, w)| w).sum::<f64>())
            .collect();
        let damping = 0.85;
        let mut rank = vec![1.0 / n as f64; n];
        let mut next = vec![0.0_f64; n];
        for _ in 0..100 {
            let dangling: f64 = (0..n).filter(|&i| out_sum[i] == 0.0).map(|i| rank[i]).sum();
            let base_mass = (1.0 - damping) / n as f64 + damping * dangling / n as f64;
            next.fill(base_mass);
            for (i, outs) in out.iter().enumerate() {
                if out_sum[i] == 0.0 {
                    continue;
                }
                let contrib = damping * rank[i] / out_sum[i];
                for &(j, w) in outs {
                    next[j] += contrib * w;
                }
            }
            let delta: f64 = rank.iter().zip(&next).map(|(a, b)| (a - b).abs()).sum();
            std::mem::swap(&mut rank, &mut next);
            if delta < 1e-6 {
                break;
            }
        }
        rank
    }

    /// Union-find component id per node, over the undirected projection.
    pub fn components(&self) -> Vec<usize> {
        let n = self.nodes.len();
        let mut parent: Vec<usize> = (0..n).collect();
        for e in &self.edges {
            union(&mut parent, e.src, e.tgt);
        }
        (0..n).map(|i| find(&mut parent, i)).collect()
    }

    /// BFS shortest path over the undirected projection. Each hop carries
    /// the rel that connected it (first node has `None`).
    pub fn shortest_path(
        &self,
        from: &NodeKey,
        to: &NodeKey,
    ) -> Option<Vec<(NodeKey, Option<String>)>> {
        let &s = self.index.get(from)?;
        let &t = self.index.get(to)?;
        let n = self.nodes.len();
        let mut prev: Vec<Option<(usize, Cow<'static, str>)>> = vec![None; n];
        let mut visited = vec![false; n];
        visited[s] = true;
        let mut queue = VecDeque::from([s]);
        while let Some(u) = queue.pop_front() {
            if u == t {
                break;
            }
            for (v, _, rel) in &self.undirected[u] {
                if !visited[*v] {
                    visited[*v] = true;
                    prev[*v] = Some((u, rel.clone()));
                    queue.push_back(*v);
                }
            }
        }
        if !visited[t] {
            return None;
        }
        let mut path = vec![(self.nodes[s].clone(), None)];
        let mut tail = Vec::new();
        let mut cur = t;
        while cur != s {
            let (p, rel) = prev[cur].take().unwrap();
            tail.push((self.nodes[cur].clone(), Some(rel.into_owned())));
            cur = p;
        }
        tail.reverse();
        path.extend(tail);
        Some(path)
    }

    /// BFS to `depth`, optionally restricted to one rel, with hop distance.
    pub fn neighbors(&self, node: &NodeKey, depth: u32, rel: Option<&str>) -> Vec<(NodeKey, u32)> {
        let Some(&s) = self.index.get(node) else {
            return Vec::new();
        };
        let n = self.nodes.len();
        let mut dist = vec![u32::MAX; n];
        dist[s] = 0;
        let mut queue = VecDeque::from([s]);
        let mut out = Vec::new();
        while let Some(u) = queue.pop_front() {
            let d = dist[u];
            if d >= depth {
                continue;
            }
            for (v, _, r) in &self.undirected[u] {
                if let Some(filter) = rel {
                    if r.as_ref() != filter {
                        continue;
                    }
                }
                if dist[*v] == u32::MAX {
                    dist[*v] = d + 1;
                    out.push((self.nodes[*v].clone(), d + 1));
                    queue.push_back(*v);
                }
            }
        }
        out
    }

    /// Directed BFS over edges of a single rel, following edge direction.
    /// Returns `(node, depth)` in BFS order, excluding the start node.
    /// Cycle-safe: each node is visited at most once.
    pub fn transitive_reachable(&self, start: &NodeKey, rel: &str) -> Vec<(NodeKey, u32)> {
        let Some(&s) = self.index.get(start) else {
            return Vec::new();
        };
        let n = self.nodes.len();
        let mut out_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in &self.edges {
            if e.rel.as_ref() == rel {
                out_adj[e.src].push(e.tgt);
            }
        }
        let mut dist = vec![u32::MAX; n];
        dist[s] = 0;
        let mut queue = VecDeque::from([s]);
        let mut out = Vec::new();
        while let Some(u) = queue.pop_front() {
            let d = dist[u];
            for &v in &out_adj[u] {
                if dist[v] == u32::MAX {
                    dist[v] = d + 1;
                    out.push((self.nodes[v].clone(), d + 1));
                    queue.push_back(v);
                }
            }
        }
        out
    }

    /// Directed BFS over edges of a single rel, tracking the parent each
    /// node was discovered from. `reverse` walks edges backwards (tgt → src).
    /// Returns `(node, depth, parent)` in BFS order, excluding the start
    /// node. Cycle-safe: each node is visited at most once.
    pub fn transitive_reachable_traced(
        &self,
        start: &NodeKey,
        rel: &str,
        reverse: bool,
    ) -> Vec<(NodeKey, u32, NodeKey)> {
        let Some(&s) = self.index.get(start) else {
            return Vec::new();
        };
        let n = self.nodes.len();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in &self.edges {
            if e.rel.as_ref() == rel {
                if reverse {
                    adj[e.tgt].push(e.src);
                } else {
                    adj[e.src].push(e.tgt);
                }
            }
        }
        let mut dist = vec![u32::MAX; n];
        dist[s] = 0;
        let mut queue = VecDeque::from([s]);
        let mut out = Vec::new();
        while let Some(u) = queue.pop_front() {
            let d = dist[u];
            for &v in &adj[u] {
                if dist[v] == u32::MAX {
                    dist[v] = d + 1;
                    out.push((self.nodes[v].clone(), d + 1, self.nodes[u].clone()));
                    queue.push_back(v);
                }
            }
        }
        out
    }

    /// Directed cycles over the subgraph restricted to `rels` (e.g. the
    /// canonical transitive rels). Each cycle is reported once as a closed
    /// node path (first node repeated at the end). Self-loops are reported
    /// as `[n, n]`.
    pub fn cycles(&self, rels: &[&str]) -> Vec<Vec<NodeKey>> {
        let n = self.nodes.len();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in &self.edges {
            if rels.contains(&e.rel.as_ref()) {
                adj[e.src].push(e.tgt);
            }
        }
        let mut color = vec![0u8; n]; // 0 = unvisited, 1 = on stack, 2 = done
        let mut stack: Vec<usize> = Vec::new();
        let mut seen: FxHashSet<Vec<usize>> = FxHashSet::default();
        let mut found: Vec<Vec<usize>> = Vec::new();
        for s in 0..n {
            if color[s] == 0 {
                cycle_dfs(s, &adj, &mut color, &mut stack, &mut seen, &mut found);
            }
        }
        found
            .iter()
            .map(|cyc| {
                let mut path: Vec<NodeKey> = cyc.iter().map(|&i| self.nodes[i].clone()).collect();
                path.push(self.nodes[cyc[0]].clone());
                path
            })
            .collect()
    }

    /// Nodes with weighted degree ≤ 1.
    pub fn orphans(&self) -> Vec<NodeKey> {
        self.degree()
            .iter()
            .enumerate()
            .filter(|(_, d)| **d <= 1.0)
            .map(|(i, _)| self.nodes[i].clone())
            .collect()
    }

    /// Simple-graph density: unique connected pairs / (N*(N-1)/2).
    pub fn density(&self) -> f64 {
        let n = self.nodes.len();
        if n < 2 {
            return 0.0;
        }
        let mut pairs: FxHashSet<(usize, usize)> = FxHashSet::default();
        for e in &self.edges {
            if e.src != e.tgt {
                pairs.insert((e.src.min(e.tgt), e.src.max(e.tgt)));
            }
        }
        pairs.len() as f64 / (n as f64 * (n as f64 - 1.0) / 2.0)
    }
}

/// Gray-stack DFS: a back edge to an on-stack node yields one cycle, the
/// stack slice from that node to the top. Cycles are deduped by their
/// rotation-normalized node sequence.
fn cycle_dfs(
    u: usize,
    adj: &[Vec<usize>],
    color: &mut [u8],
    stack: &mut Vec<usize>,
    seen: &mut FxHashSet<Vec<usize>>,
    found: &mut Vec<Vec<usize>>,
) {
    color[u] = 1;
    stack.push(u);
    for &v in &adj[u] {
        match color[v] {
            0 => cycle_dfs(v, adj, color, stack, seen, found),
            1 => {
                let pos = stack.iter().position(|&x| x == v).unwrap();
                let cyc = stack[pos..].to_vec();
                let minpos = cyc
                    .iter()
                    .enumerate()
                    .min_by_key(|&(_, &x)| x)
                    .map(|(i, _)| i)
                    .unwrap();
                let mut norm: Vec<usize> = cyc[minpos..].to_vec();
                norm.extend_from_slice(&cyc[..minpos]);
                if seen.insert(norm) {
                    found.push(cyc);
                }
            }
            _ => {}
        }
    }
    stack.pop();
    color[u] = 2;
}

fn find(parent: &mut [usize], x: usize) -> usize {
    let mut root = x;
    while parent[root] != root {
        root = parent[root];
    }
    let mut cur = x;
    while parent[cur] != root {
        let next = parent[cur];
        parent[cur] = root;
        cur = next;
    }
    root
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra] = rb;
    }
}

/// min/max/mean/median over a degree vector.
pub fn degree_stats(deg: &[f64]) -> Value {
    if deg.is_empty() {
        return json!({"min": 0.0, "max": 0.0, "mean": 0.0, "median": 0.0});
    }
    let mut sorted = deg.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let len = sorted.len();
    let mean = sorted.iter().sum::<f64>() / len as f64;
    let median = if len % 2 == 1 {
        sorted[len / 2]
    } else {
        (sorted[len / 2 - 1] + sorted[len / 2]) / 2.0
    };
    json!({
        "min": sorted[0],
        "max": sorted[len - 1],
        "mean": mean,
        "median": median,
    })
}

/// Compact summary for prime/doctor: counts + top-3 PageRank nodes.
pub fn summary(conn: &Connection) -> Result<Value> {
    let g = load(conn)?;
    let ranks = g.pagerank();
    let mut order: Vec<usize> = (0..g.nodes.len()).collect();
    order.sort_by(|a, b| ranks[*b].partial_cmp(&ranks[*a]).unwrap_or(Ordering::Equal));
    let top_central: Vec<Value> = order
        .iter()
        .take(3)
        .map(|&i| json!({"node": fmt_node(&g.nodes[i]), "score": ranks[i]}))
        .collect();
    Ok(json!({
        "nodes": g.nodes.len(),
        "edges": g.edges.len(),
        "density": g.density(),
        "orphans": g.orphans().len(),
        "top_central": top_central,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dkey(id: i64) -> NodeKey {
        NodeKey::new_int(NodeKind::Decision, id)
    }

    /// Hand-build a graph over decision nodes `n` with directed edges
    /// `(src, tgt, rel)`.
    fn chain_graph(n: usize, edges: &[(usize, usize, &str)]) -> Graph {
        let nodes: Vec<NodeKey> = (1..=n).map(|i| dkey(i as i64)).collect();
        let index: FxHashMap<NodeKey, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i))
            .collect();
        let mut undirected = vec![Vec::new(); n];
        let mut es = Vec::new();
        for &(s, t, rel_name) in edges {
            let rel = intern_rel(rel_name);
            undirected[s].push((t, 1.0, rel.clone()));
            if s != t {
                undirected[t].push((s, 1.0, rel.clone()));
            }
            es.push(Edge {
                src: s,
                tgt: t,
                weight: 1.0,
                rel,
                origin: intern_origin("manual"),
                symmetric: false,
            });
        }
        Graph {
            nodes,
            index,
            edges: es,
            undirected,
        }
    }

    #[test]
    fn node_key_sort_matches_string_pair_lexicographical_ordering() {
        let kinds = [
            "code",
            "commit",
            "custom_data",
            "decision",
            "pr",
            "progress_entry",
            "schema",
            "system_pattern",
            "zzz_custom",
        ];
        let ids = [
            "0",
            "00",
            "01",
            "1",
            "2",
            "10",
            "20",
            "100",
            "-0",
            "-1",
            "-2",
            "-10",
            "-100",
            "+5",
            "9223372036854775807",
            "-9223372036854775808",
            "99999999999999999999999999",
            "https://github.com/org/repo/pull/1",
            "https://github.com/org/repo/pull/10",
            "https://github.com/org/repo/pull/2",
        ];

        let mut string_pairs: Vec<(String, String)> = Vec::new();
        let mut node_keys: Vec<NodeKey> = Vec::new();
        for &k in &kinds {
            for &id in &ids {
                string_pairs.push((k.to_string(), id.to_string()));
                node_keys.push(NodeKey::from_strs(k, id));
            }
        }
        // Also verify direct integer construction equals string construction and sorts identically.
        for &n in &[0_i64, 1, 2, 10, 20, 100, -1, -2, -10, i64::MIN, i64::MAX] {
            assert_eq!(
                NodeKey::new_int(NodeKind::Decision, n),
                NodeKey::from_strs("decision", &n.to_string())
            );
        }

        string_pairs.sort();
        node_keys.sort();

        let formatted_node_keys: Vec<(String, String)> = node_keys
            .iter()
            .map(|k| {
                let mut buf = [0u8; 20];
                (k.kind_str().to_string(), k.id_str(&mut buf).to_string())
            })
            .collect();
        assert_eq!(formatted_node_keys, string_pairs);
    }

    #[test]
    fn intern_rel_and_origin_borrow_known_vocabulary() {
        assert!(matches!(
            intern_rel("depends_on"),
            Cow::Borrowed("depends_on")
        ));
        assert!(matches!(
            intern_rel("superseded_by"),
            Cow::Borrowed("superseded_by")
        ));
        assert!(matches!(intern_rel("custom_rel"), Cow::Owned(_)));

        for known in [
            "manual",
            "derived",
            "user",
            "derived_inverse",
            "co_anchor",
            "co_change",
            "ast_import",
        ] {
            assert!(matches!(intern_origin(known), Cow::Borrowed(_)));
        }
        assert!(matches!(intern_origin("external_sync"), Cow::Owned(_)));
    }

    #[test]
    fn transitive_reachable_follows_direction_with_depth() {
        // 1 -supersedes-> 2 -supersedes-> 3
        let g = chain_graph(3, &[(0, 1, "supersedes"), (1, 2, "supersedes")]);
        let r = g.transitive_reachable(&dkey(1), "supersedes");
        assert_eq!(r, vec![(dkey(2), 1), (dkey(3), 2)]);
        // Against direction: nothing reachable.
        assert!(g.transitive_reachable(&dkey(3), "supersedes").is_empty());
        // Other rels are ignored.
        assert!(g.transitive_reachable(&dkey(1), "depends_on").is_empty());
    }

    #[test]
    fn transitive_reachable_terminates_on_cycles() {
        let g = chain_graph(
            3,
            &[
                (0, 1, "depends_on"),
                (1, 2, "depends_on"),
                (2, 0, "depends_on"),
            ],
        );
        let mut r = g.transitive_reachable(&dkey(1), "depends_on");
        r.sort();
        assert_eq!(r.len(), 2); // nodes 2 and 3, each once
    }

    #[test]
    fn cycles_finds_cycle_once_with_closed_path() {
        let g = chain_graph(
            3,
            &[
                (0, 1, "depends_on"),
                (1, 2, "depends_on"),
                (2, 0, "depends_on"),
            ],
        );
        let cyc = g.cycles(&["depends_on", "supersedes"]);
        assert_eq!(cyc.len(), 1);
        let path: Vec<String> = cyc[0].iter().map(fmt_node).collect();
        assert_eq!(path.first(), path.last());
        assert_eq!(path.len(), 4);
        // A DAG has no cycles.
        let dag = chain_graph(3, &[(0, 1, "supersedes"), (1, 2, "supersedes")]);
        assert!(dag.cycles(&["supersedes"]).is_empty());
    }

    #[test]
    fn cycles_reports_self_loop() {
        let g = chain_graph(1, &[(0, 0, "depends_on")]);
        let cyc = g.cycles(&["depends_on"]);
        assert_eq!(cyc.len(), 1);
        assert_eq!(cyc[0].len(), 2);
    }
}
