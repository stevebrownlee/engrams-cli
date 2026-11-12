//! `engrams check` — run stored checks against files for CI / session-end review.
//!
//! Loads every active pattern carrying a machine-checkable expression (`check_kind`
//! in `regex` | `ast`), determines each pattern's scope from its anchors, collects
//! the files to scan (`--staged` / `--paths` / full workspace), and emits JSON
//! violations `{pattern, pattern_id, file, line, severity, message}`. The caller
//! (`main.rs`) turns a non-empty violation list into exit code 1.
//!
//! Regex checks pre-filter whole files with a single `RegexSet` automaton pass,
//! scan matching lines, and fall back to multiline span matching when a pattern
//! spans across newlines. AST checks batch files per `(pattern, lang)` and shell
//! out to `ast-grep` (`sg`); when `sg` is absent they are skipped with a stderr
//! note, leaving omp TTSR rules authoritative for structural patterns.

use crate::models::{FxHashMap, Pattern};
use crate::ops::pattern::parse_pattern_row;
use anyhow::Result;
use ignore::WalkBuilder;
use regex::{Regex, RegexSetBuilder};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Checkable {
    pattern: Pattern,
    anchors: Vec<String>,
}

pub fn handle(
    conn: &Connection,
    staged: bool,
    paths: &[String],
    root: Option<&Path>,
) -> Result<Value> {
    if staged && root.is_none() {
        anyhow::bail!(
            "check --staged needs a workspace: pass --workspace <dir> or keep the database at <dir>/engrams/context.db"
        );
    }
    let checkables = load_checkables(conn)?;
    let files = collect_files(staged, paths, root)?;
    let violations = run(&checkables, &files)?;
    Ok(json!({
        "violations": violations,
        "files_checked": files.len(),
        "checks": checkables.len(),
    }))
}

/// Load every active pattern with a check expression, oldest id first (stable ordering).
/// Anchors are batch-loaded for only the matched pattern ids and moved into each entry.
fn load_checkables(conn: &Connection) -> Result<Vec<Checkable>> {
    let mut stmt = conn.prepare(
        "SELECT id, uuid, name, description, tags, timestamp, check_kind, check_expr, severity, importance, access_count, last_accessed_at, archived, confidence, last_confirmed_at \
         FROM system_patterns WHERE check_kind IS NOT NULL AND check_expr IS NOT NULL AND archived = 0 \
         ORDER BY id ASC",
    )?;
    let patterns: Vec<Pattern> = stmt
        .query_map([], parse_pattern_row)?
        .collect::<rusqlite::Result<_>>()?;
    let ids: Vec<i64> = patterns.iter().map(|p| p.id).collect();
    let mut anchors_map = crate::ops::anchor::anchors_for_ids(conn, "system_pattern", &ids)?;
    let mut out = Vec::with_capacity(patterns.len());
    for p in patterns {
        let anchors = anchors_map.remove(&p.id).unwrap_or_default();
        out.push(Checkable {
            pattern: p,
            anchors,
        });
    }
    Ok(out)
}

/// Collect the set of `(logical_path, physical_path)` pairs to scan.
/// Uses a `BTreeMap` keyed by `logical_path` so dedup is O(n log n) and output
/// order is deterministic while preserving worktree/child-repo physical paths.
fn collect_files(
    staged: bool,
    paths: &[String],
    root: Option<&Path>,
) -> Result<Vec<(String, PathBuf)>> {
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();

    if staged {
        let r = root.ok_or_else(|| {
            anyhow::anyhow!(
                "check --staged needs a workspace: pass --workspace <dir> or keep the database at <dir>/engrams/context.db"
            )
        })?;
        for resolved in crate::ops::anchor::staged_files_for_workspace(r)? {
            let phys = resolved
                .physical
                .unwrap_or_else(|| r.join(&resolved.logical));
            files.insert(resolved.logical, phys);
        }
    }

    for p in paths {
        for (logical, phys) in collect_path(p, root) {
            files.insert(logical, phys);
        }
    }

    if !staged && paths.is_empty() {
        if let Some(base) = root {
            for result in WalkBuilder::new(base).build() {
                let Ok(entry) = result else { continue };
                if entry.file_type().is_some_and(|t| t.is_file()) {
                    let rel = relativize(entry.path(), base);
                    files.insert(rel, entry.path().to_path_buf());
                }
            }
        }
    }

    Ok(files.into_iter().collect())
}

/// Expand a single `--paths` entry (file or directory) to `(logical, physical)` pairs.
fn collect_path(p: &str, root: Option<&Path>) -> Vec<(String, PathBuf)> {
    let resolved = crate::ops::anchor::resolve_workspace_path(p, root);
    let path = Path::new(p);
    let abs = if let Some(phys) = resolved.physical.filter(|ph| ph.exists()) {
        phys
    } else if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(r) = root {
        let candidate = r.join(path);
        if candidate.exists() {
            candidate
        } else {
            r.join(&resolved.logical)
        }
    } else {
        return Vec::new();
    };
    let meta = match fs::metadata(&abs) {
        Ok(m) => m,
        Err(_) => {
            // May be a deleted-in-worktree staged file or a typo; pass it
            // through so a missing staged file is reported by scope, not lost.
            return vec![(resolved.logical, abs)];
        }
    };
    if meta.is_file() {
        return vec![(resolved.logical, abs)];
    }
    if meta.is_dir() {
        let mut out = Vec::new();
        for result in WalkBuilder::new(&abs).build() {
            let Ok(entry) = result else { continue };
            if entry.file_type().is_some_and(|t| t.is_file()) {
                let child_logical = match entry.path().strip_prefix(&abs) {
                    Ok(sub) if !sub.as_os_str().is_empty() => {
                        if resolved.logical.is_empty() {
                            sub.to_string_lossy().into_owned()
                        } else {
                            format!("{}/{}", resolved.logical, sub.to_string_lossy())
                        }
                    }
                    _ => resolved.logical.clone(),
                };
                out.push((child_logical, entry.path().to_path_buf()));
            }
        }
        return out;
    }
    Vec::new()
}

struct RegexEntry<'a> {
    checkable: &'a Checkable,
    regex: Regex,
    slot: usize,
}

struct AstEntry<'a> {
    checkable: &'a Checkable,
    batches: BTreeMap<&'static str, Vec<(&'a Path, &'a str)>>,
}

fn run(checkables: &[Checkable], files: &[(String, PathBuf)]) -> Result<Vec<Value>> {
    if checkables.is_empty() || files.is_empty() {
        return Ok(Vec::new());
    }

    let mut regex_exprs: Vec<&str> = Vec::with_capacity(checkables.len());
    let mut regex_entries: Vec<RegexEntry<'_>> = Vec::with_capacity(checkables.len());
    let mut ast_entries: Vec<AstEntry<'_>> = Vec::new();

    for c in checkables {
        match c.pattern.check_kind.as_deref() {
            Some("regex") => {
                let expr = c.pattern.check_expr.as_deref().unwrap_or("");
                if let Ok(regex) = Regex::new(expr) {
                    let slot = regex_exprs.len();
                    regex_exprs.push(expr);
                    regex_entries.push(RegexEntry {
                        checkable: c,
                        regex,
                        slot,
                    });
                }
            }
            Some("ast") if c.pattern.check_expr.is_some() => {
                ast_entries.push(AstEntry {
                    checkable: c,
                    batches: BTreeMap::new(),
                });
            }
            _ => {}
        }
    }

    if regex_entries.is_empty() && ast_entries.is_empty() {
        return Ok(Vec::new());
    }

    let regex_set = if regex_exprs.is_empty() {
        None
    } else {
        RegexSetBuilder::new(&regex_exprs)
            .multi_line(true)
            .crlf(true)
            .size_limit(64 * (1 << 20))
            .build()
            .ok()
    };

    let mut violations = Vec::new();
    let sg_present: OnceCell<bool> = OnceCell::new();
    let mut in_scope_regex: Vec<usize> = Vec::with_capacity(regex_entries.len());
    let mut in_scope_ast: Vec<usize> = Vec::with_capacity(ast_entries.len());

    for (rel, abs) in files {
        in_scope_regex.clear();
        for (idx, entry) in regex_entries.iter().enumerate() {
            if in_scope(rel, &entry.checkable.anchors) {
                in_scope_regex.push(idx);
            }
        }
        in_scope_ast.clear();
        for (idx, entry) in ast_entries.iter().enumerate() {
            if in_scope(rel, &entry.checkable.anchors) {
                in_scope_ast.push(idx);
            }
        }

        if in_scope_regex.is_empty() && in_scope_ast.is_empty() {
            continue;
        }

        if !in_scope_regex.is_empty() {
            let Ok(content) = fs::read_to_string(abs) else {
                continue; // deleted / binary / unreadable
            };
            if let Some(set) = &regex_set {
                let matches = set.matches(&content);
                if matches.matched_any() {
                    for &idx in &in_scope_regex {
                        let entry = &regex_entries[idx];
                        if matches.matched(entry.slot) {
                            scan_regex_matches(
                                &entry.checkable.pattern,
                                &entry.regex,
                                rel,
                                &content,
                                &mut violations,
                            );
                        }
                    }
                }
            } else {
                for &idx in &in_scope_regex {
                    let entry = &regex_entries[idx];
                    scan_regex_matches(
                        &entry.checkable.pattern,
                        &entry.regex,
                        rel,
                        &content,
                        &mut violations,
                    );
                }
            }
        } else if !abs.is_file() {
            continue;
        }

        if !in_scope_ast.is_empty() && *sg_present.get_or_init(sg_available) {
            if let Some(lang) = lang_for(abs) {
                for &idx in &in_scope_ast {
                    ast_entries[idx]
                        .batches
                        .entry(lang)
                        .or_default()
                        .push((abs.as_path(), rel.as_str()));
                }
            }
        }
    }

    for entry in &ast_entries {
        for (lang, batch) in &entry.batches {
            run_ast_batch(&entry.checkable.pattern, lang, batch, &mut violations)?;
        }
    }

    if sg_present.get() == Some(&false) {
        eprintln!("note: ast-grep (`sg`) not found on PATH; ast checks were skipped. Install ast-grep to run structural checks locally; omp TTSR rules remain authoritative.");
    }

    Ok(violations)
}

fn scan_regex_matches(
    pattern: &Pattern,
    re: &Regex,
    rel: &str,
    content: &str,
    violations: &mut Vec<Value>,
) {
    let mut hit_lines: Vec<usize> = Vec::new();
    for (i, line) in content.lines().enumerate() {
        if re.is_match(line) {
            hit_lines.push(i + 1);
        }
    }
    // Always check whole-file matches spanning `\n` as well so a single-line hit
    // earlier in the file never masks a multiline violation of the same pattern.
    let mut cur_byte = 0;
    let mut cur_line = 1;
    for m in re.find_iter(content) {
        if m.as_str().as_bytes().contains(&b'\n') {
            cur_line += content[cur_byte..m.start()]
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
            cur_byte = m.start();
            hit_lines.push(cur_line);
        }
    }
    hit_lines.sort_unstable();
    hit_lines.dedup();
    for line in hit_lines {
        violations.push(violation(pattern, rel, line));
    }
}

/// Shell out to `sg run -p <expr> -l <lang> --json=stream <abs_paths...>` once per
/// `(ast_pattern, lang)` batch and map each reported match back to its `rel_path`.
fn run_ast_batch(
    pattern: &Pattern,
    lang: &str,
    batch: &[(&Path, &str)],
    violations: &mut Vec<Value>,
) -> Result<()> {
    let Some(expr) = pattern.check_expr.as_deref() else {
        return Ok(());
    };
    for chunk in batch.chunks(512) {
        let mut path_map: FxHashMap<&Path, usize> =
            FxHashMap::with_capacity_and_hasher(chunk.len(), Default::default());
        for (idx, &(abs, _)) in chunk.iter().enumerate() {
            path_map.insert(abs, idx);
        }
        let canon_map: OnceCell<FxHashMap<PathBuf, usize>> = OnceCell::new();

        let mut cmd = Command::new("sg");
        cmd.args(["run", "-p", expr, "-l", lang, "--json=stream"]);
        for &(abs, _) in chunk {
            cmd.arg(abs);
        }
        let Ok(out) = cmd.output() else {
            continue;
        };
        if !out.status.success() && out.stdout.is_empty() {
            continue;
        }

        let mut batch_hits: Vec<(usize, usize)> = Vec::new();
        let trimmed = out.stdout.trim_ascii();
        if trimmed.starts_with(b"[") {
            let parsed: Vec<Value> = serde_json::from_slice(trimmed).unwrap_or_default();
            for m in &parsed {
                if let Some(hit) = extract_ast_hit(m, chunk, &path_map, &canon_map) {
                    batch_hits.push(hit);
                }
            }
        } else {
            for line_bytes in trimmed.split(|&b| b == b'\n') {
                let line_bytes = line_bytes.trim_ascii();
                if line_bytes.is_empty() {
                    continue;
                }
                if let Ok(m) = serde_json::from_slice::<Value>(line_bytes) {
                    if let Some(hit) = extract_ast_hit(&m, chunk, &path_map, &canon_map) {
                        batch_hits.push(hit);
                    }
                }
            }
        }

        batch_hits.sort_unstable();
        for (file_idx, line) in batch_hits {
            violations.push(violation(pattern, chunk[file_idx].1, line));
        }
    }
    Ok(())
}

fn extract_ast_hit(
    m: &Value,
    chunk: &[(&Path, &str)],
    path_map: &FxHashMap<&Path, usize>,
    canon_map: &OnceCell<FxHashMap<PathBuf, usize>>,
) -> Option<(usize, usize)> {
    let line = m
        .get("range")
        .and_then(|r| r.get("start"))
        .and_then(|s| s.get("line"))
        .and_then(|l| l.as_u64())
        .map(|n| n as usize + 1) // sg lines are 0-indexed
        .unwrap_or(1);

    if let Some(file_str) = m.get("file").and_then(|f| f.as_str()) {
        return resolve_ast_chunk_idx(file_str, chunk, path_map, canon_map).map(|idx| (idx, line));
    }

    (chunk.len() == 1).then_some((0, line))
}

fn resolve_ast_chunk_idx(
    file_str: &str,
    chunk: &[(&Path, &str)],
    path_map: &FxHashMap<&Path, usize>,
    canon_map: &OnceCell<FxHashMap<PathBuf, usize>>,
) -> Option<usize> {
    let reported_path = Path::new(file_str);

    // 1. Exact lookup against the literal `abs` path passed to `sg`.
    if let Some(&idx) = path_map.get(reported_path) {
        return Some(idx);
    }

    // 2. Exact relative path match (e.g. `src/ops/mod.rs` or `./src/ops/mod.rs`).
    let stripped = reported_path.strip_prefix(".").unwrap_or(reported_path);
    for (idx, &(_, rel)) in chunk.iter().enumerate() {
        if stripped == Path::new(rel) {
            return Some(idx);
        }
    }

    // 3. Lazily initialized per-chunk canonical path map (resolves macOS `/var`
    //    vs `/private/var` or symlinked workspace directories unambiguously).
    if let Ok(reported_canon) = fs::canonicalize(reported_path) {
        let cmap = canon_map.get_or_init(|| {
            let mut map = FxHashMap::with_capacity_and_hasher(chunk.len(), Default::default());
            for (idx, &(abs, _)) in chunk.iter().enumerate() {
                if let Ok(c) = fs::canonicalize(abs) {
                    map.insert(c, idx);
                }
            }
            map
        });
        if let Some(&idx) = cmap.get(&reported_canon) {
            return Some(idx);
        }
    }

    // 4. Last-resort suffix match picking the longest matching `rel` so
    //    `src/ops/mod.rs` wins over root `mod.rs`.
    if let Some((idx, _)) = chunk
        .iter()
        .enumerate()
        .filter(|(_, &(_, rel))| !rel.is_empty() && reported_path.ends_with(rel))
        .max_by_key(|(_, &(_, rel))| rel.len())
    {
        return Some(idx);
    }

    (chunk.len() == 1).then_some(0)
}

#[inline]
fn violation(pattern: &Pattern, file: &str, line: usize) -> Value {
    json!({
        "pattern": &pattern.name,
        "pattern_id": pattern.id,
        "file": file,
        "line": line,
        "severity": &pattern.severity,
        "message": pattern.description.as_deref().unwrap_or(""),
    })
}

/// A file is in scope for a pattern if the pattern has no anchors (all files) or
/// the file lives under one of the anchor paths. Mirrors the export's
/// `tool:edit(<anchor>/**)` globbing.
#[inline]
fn in_scope(file: &str, anchors: &[String]) -> bool {
    if anchors.is_empty() {
        return true;
    }
    let norm = file.trim_start_matches("./");
    anchors.iter().any(|a| {
        let a = a.trim_end_matches('/');
        norm == a
            || norm
                .strip_prefix(a)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

#[inline]
fn relativize(p: &Path, base: &Path) -> String {
    let rel = p.strip_prefix(base).unwrap_or(p);
    let rel = rel.strip_prefix(".").unwrap_or(rel);
    match rel.to_string_lossy() {
        Cow::Borrowed(s) => s.trim_start_matches("./").to_owned(),
        Cow::Owned(mut s) => {
            if s.starts_with("./") {
                s.drain(..2);
            }
            s
        }
    }
}

/// Map a file extension to the ast-grep `--lang` identifier.
fn lang_for(path: &Path) -> Option<&'static str> {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => Some("rust"),
        Some("ts") | Some("tsx") => Some("tsx"),
        Some("js") | Some("jsx") | Some("mjs") | Some("cjs") => Some("js"),
        Some("py") => Some("python"),
        Some("go") => Some("Go"),
        Some("c") => Some("c"),
        Some("cpp") | Some("cc") | Some("cxx") => Some("cpp"),
        Some("java") => Some("Java"),
        Some("rb") => Some("Ruby"),
        _ => None,
    }
}

fn sg_available() -> bool {
    Command::new("sg")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relativize_strips_workspace_and_curdir_prefix() {
        assert_eq!(
            relativize(Path::new("/ws/src/ops/check.rs"), Path::new("/ws")),
            "src/ops/check.rs"
        );
        assert_eq!(
            relativize(Path::new("./src/ops/check.rs"), Path::new("/other")),
            "src/ops/check.rs"
        );
    }

    #[test]
    fn in_scope_matches_exact_file_and_dir_prefix_only() {
        let anchors = vec!["src/ops/".to_string(), "tests/policy.rs".to_string()];
        assert!(in_scope("src/ops/check.rs", &anchors));
        assert!(in_scope("./src/ops", &anchors));
        assert!(in_scope("tests/policy.rs", &anchors));
        assert!(!in_scope("src/ops_extra/foo.rs", &anchors));
        assert!(!in_scope("docs/index.md", &anchors));
    }

    #[test]
    fn resolve_ast_chunk_idx_prefers_canonical_and_longest_rel_over_root_mod_rs() {
        let tmp = tempfile::tempdir().unwrap();
        let real_ws = tmp.path().join("real_ws");
        fs::create_dir_all(real_ws.join("src/ops")).unwrap();
        fs::write(real_ws.join("mod.rs"), "pub fn root() {}\n").unwrap();
        fs::write(real_ws.join("src/ops/mod.rs"), "pub fn nested() {}\n").unwrap();

        #[cfg(unix)]
        let link_ws = {
            let p = tmp.path().join("link_ws");
            std::os::unix::fs::symlink(&real_ws, &p).unwrap();
            p
        };
        #[cfg(not(unix))]
        let link_ws = real_ws.clone();

        let abs_root = link_ws.join("mod.rs");
        let abs_nested = link_ws.join("src/ops/mod.rs");
        // Sorted lexicographically just like `collect_files`'s BTreeMap: `"mod.rs"` comes first!
        let chunk: Vec<(&Path, &str)> = vec![
            (abs_root.as_path(), "mod.rs"),
            (abs_nested.as_path(), "src/ops/mod.rs"),
        ];
        let mut path_map: FxHashMap<&Path, usize> = FxHashMap::default();
        for (i, &(abs, _)) in chunk.iter().enumerate() {
            path_map.insert(abs, i);
        }
        let canon_map: OnceCell<FxHashMap<PathBuf, usize>> = OnceCell::new();

        // 1. Canonical physical path (simulating `/private/var/...` vs `/var/...`) resolves to index 1.
        let canon_nested = fs::canonicalize(real_ws.join("src/ops/mod.rs")).unwrap();
        assert_eq!(
            resolve_ast_chunk_idx(
                canon_nested.to_str().unwrap(),
                &chunk,
                &path_map,
                &canon_map
            ),
            Some(1)
        );
        assert_eq!(
            resolve_ast_chunk_idx("./src/ops/mod.rs", &chunk, &path_map, &canon_map),
            Some(1)
        );
        assert_eq!(
            resolve_ast_chunk_idx("./mod.rs", &chunk, &path_map, &canon_map),
            Some(0)
        );
        // 4. Nonexistent path fallback still picks longest `rel` (`src/ops/mod.rs` -> 1, not `mod.rs` -> 0).
        assert_eq!(
            resolve_ast_chunk_idx(
                "/nonexistent/prefix/src/ops/mod.rs",
                &chunk,
                &path_map,
                &canon_map
            ),
            Some(1)
        );
    }
}
