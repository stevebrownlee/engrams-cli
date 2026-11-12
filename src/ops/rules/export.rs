use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::{FxHashSet, Pattern};
use crate::ops::anchor;

/// `engrams rules export --harness omp [--out DIR]`.
pub fn handle(
    conn: &Connection,
    harness: &str,
    out: Option<PathBuf>,
    root: Option<&Path>,
) -> Result<Value> {
    if harness != "omp" {
        anyhow::bail!("unsupported harness '{}'; only 'omp' is supported", harness);
    }
    let dir = super::resolve_rules_dir(out.as_deref(), root)?;
    regenerate(conn, &dir)
}

/// Regenerate the full rulebook into `dir`: one `engrams-<slug>.md` per active checkable
/// pattern (disambiguated as `engrams-<slug>-<id>.md` on slug collision; prose-only and
/// archived patterns are skipped), a deterministic manifest, and pruning of any
/// previously-generated rule file whose pattern no longer maps to a rule.
pub fn regenerate(conn: &Connection, dir: &Path) -> Result<Value> {
    fs::create_dir_all(dir)?;
    let patterns = load_checkable_patterns(conn)?;
    let ids: Vec<i64> = patterns.iter().map(|p| p.id).collect();
    let mut anchors_map = anchor::anchors_for_ids(conn, "system_pattern", &ids)?;

    let mut owned: Vec<String> = Vec::with_capacity(patterns.len());
    let mut emitted: FxHashSet<String> =
        FxHashSet::with_capacity_and_hasher(patterns.len(), Default::default());
    let mut manifest_rules: Vec<Value> = Vec::with_capacity(patterns.len());

    for pat in &patterns {
        let mut slug = slugify(&pat.name);
        let mut fname = format!("engrams-{slug}.md");
        if !emitted.insert(fname.clone()) {
            let base_slug = slug;
            slug = format!("{base_slug}-{}", pat.id);
            fname = format!("engrams-{slug}.md");
            let mut suffix = 2u32;
            while !emitted.insert(fname.clone()) {
                slug = format!("{base_slug}-{}-{suffix}", pat.id);
                fname = format!("engrams-{slug}.md");
                suffix += 1;
            }
        }
        let anchors = anchors_map.remove(&pat.id).unwrap_or_default();
        let content = render_rule(pat, &slug, &anchors);
        let hash = hex_sha256(content.as_bytes());
        fs::write(dir.join(&fname), content)?;
        manifest_rules.push(json!({
            "pattern_id": pat.id,
            "slug": slug,
            "file": fname.as_str(),
            "name": &pat.name,
            "timestamp": &pat.timestamp,
            "check_kind": &pat.check_kind,
            "check_expr": &pat.check_expr,
            "severity": &pat.severity,
            "sha256": hash,
        }));
        owned.push(fname);
    }

    prune_stale(dir, &emitted)?;

    // Deterministic manifest: rule objects keyed alphabetically (serde_json BTreeMap),
    // array sorted by pattern id.
    manifest_rules.sort_by_key(|r| r["pattern_id"].as_i64().unwrap_or(0));
    let manifest = json!({
        "harness": "omp",
        "version": 1,
        "rules": manifest_rules,
    });
    let manifest_file = super::manifest_path(dir);
    fs::write(&manifest_file, serde_json::to_string_pretty(&manifest)?)?;

    let mut written: Vec<String> = Vec::with_capacity(owned.len() + 1);
    for f in &owned {
        written.push(dir.join(f).display().to_string());
    }
    written.push(manifest_file.display().to_string());

    Ok(json!({
        "harness": "omp",
        "rules_dir": dir.display().to_string(),
        "rules": patterns.len(),
        "written": written,
    }))
}

/// Active patterns carrying a machine-checkable expression, oldest id first (stable ordering).
pub(crate) fn load_checkable_patterns(conn: &Connection) -> Result<Vec<Pattern>> {
    let mut stmt = conn.prepare(
        "SELECT id, uuid, name, description, tags, timestamp, check_kind, check_expr, severity, importance, access_count, last_accessed_at, archived, confidence, last_confirmed_at \
         FROM system_patterns WHERE check_kind IS NOT NULL AND archived = 0 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], crate::ops::pattern::parse_pattern_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Remove previously-generated `engrams-*.md` files whose pattern no longer maps to a
/// rule this run. Leaves user-authored rules (non-`engrams-` prefix) untouched.
fn prune_stale(dir: &Path, emitted: &FxHashSet<String>) -> Result<()> {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.starts_with("engrams-") && name.ends_with(".md") && !emitted.contains(name)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
    Ok(())
}

/// Render a single omp rule file. Deterministic: fixed field order, sorted scopes.
fn render_rule(pat: &Pattern, slug: &str, anchors: &[String]) -> String {
    let description = pat.description.as_deref().unwrap_or(&pat.name);
    let (interrupt, is_ttsr) = severity_to_interrupt(&pat.severity);

    let mut out = String::with_capacity(512);
    out.push_str("---\n");
    let _ = writeln!(out, "name: engrams-{slug}");
    out.push_str("description: ");
    write_yaml_scalar(&mut out, description);
    out.push('\n');

    if is_ttsr {
        let expr = pat.check_expr.as_deref().unwrap_or("");
        match pat.check_kind.as_deref() {
            Some("ast") => out.push_str("astCondition:\n  - "),
            _ => out.push_str("condition:\n  - "),
        }
        write_yaml_scalar(&mut out, expr);
        out.push('\n');

        out.push_str("scope:\n");
        if anchors.is_empty() {
            out.push_str("  - \"tool:edit(**)\"\n  - \"tool:write(**)\"\n");
        } else {
            let mut globs: BTreeSet<Cow<'_, str>> = BTreeSet::new();
            for a in anchors {
                globs.insert(anchor_to_glob(a));
            }
            for g in &globs {
                write_scope_entry(&mut out, "tool:edit(", g);
                write_scope_entry(&mut out, "tool:write(", g);
            }
        }
        let _ = writeln!(out, "interruptMode: {interrupt}");
    }

    let _ = write!(
        out,
        "---\n\n# {}\n\n{description}\n\n---\n\n_Generated by engrams (pattern #{}). Edit the pattern, not this file. Re-run `engrams rules export --harness omp` to refresh._\n",
        pat.name, pat.id
    );
    out
}

/// Severity → omp `interruptMode` routing (R5: isolated here so a correction is one-site).
/// `error` → hard interrupt; `warn` → advisory (non-interrupting) injection;
/// `info` → rulebook entry only (no TTSR fields exported). Returns `(mode, is_ttsr)`.
#[inline]
fn severity_to_interrupt(severity: &str) -> (&'static str, bool) {
    match severity {
        "error" => ("always", true),
        "warn" => ("never", true),
        "info" => ("", false),
        _ => ("never", true),
    }
}

#[inline]
fn anchor_to_glob(anchor: &str) -> Cow<'_, str> {
    let trimmed = anchor.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if last.contains('.') {
        Cow::Borrowed(trimmed)
    } else {
        Cow::Owned(format!("{trimmed}/**"))
    }
}

/// Lowercase, hyphen-separated slug from a pattern name.
fn slugify(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut prev_dash = true;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "rule".to_string()
    } else {
        slug
    }
}

/// YAML double-quoted scalar: backslash and double-quote escaped directly into `out`.
/// Always-valid, deterministic, and round-trips verbatim through omp's frontmatter parser.
#[inline]
fn write_yaml_scalar(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

#[inline]
fn write_scope_entry(out: &mut String, prefix: &str, glob: &str) {
    out.push_str("  - \"");
    out.push_str(prefix);
    for ch in glob.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push_str(")\"\n");
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_rule_escapes_yaml_scalars_and_sorts_scopes() {
        let pat = Pattern {
            id: 42,
            uuid: "u-42".to_string(),
            name: "No \"raw\" slash\\quote".to_string(),
            description: Some("Escape \"quotes\" and \\slashes".to_string()),
            tags: None,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
            pr_urls: Vec::new(),
            anchors: Vec::new(),
            check_kind: Some("regex".to_string()),
            check_expr: Some(r#"foo\("bar"\)"#.to_string()),
            severity: "error".to_string(),
            importance: 5,
            access_count: 0,
            last_accessed_at: None,
            score: None,
            archived: 0,
            confidence: 1.0,
            last_confirmed_at: None,
            effective_confidence: 1.0,
        };
        let anchors = vec!["src/ops/".to_string(), "src/cli.rs".to_string()];
        let rendered = render_rule(&pat, "no-raw-slash-quote", &anchors);
        assert!(rendered.contains("name: engrams-no-raw-slash-quote\n"));
        assert!(rendered.contains(r#"description: "Escape \"quotes\" and \\slashes""#));
        assert!(rendered.contains(r#"  - "foo\\(\"bar\"\\)""#));
        let cli_idx = rendered.find(r#"  - "tool:edit(src/cli.rs)""#).unwrap();
        let ops_idx = rendered.find(r#"  - "tool:edit(src/ops/**)""#).unwrap();
        assert!(
            cli_idx < ops_idx,
            "scopes should be deterministically sorted"
        );
        assert!(rendered.contains("interruptMode: always\n"));
        assert!(rendered.contains("(pattern #42)"));
    }
}
