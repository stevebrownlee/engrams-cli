mod cli;
mod db;
mod models;
mod ops;
mod release;
mod schema;

use anyhow::Result;
use clap::Parser;
use std::io::Write;

fn main() {
    if let Err(e) = run() {
        eprintln!("{}", serde_json::json!({ "error": e.to_string() }));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = cli::Cli::parse();

    if matches!(cli.command, cli::Command::Instructions) {
        print!("{}", include_str!("assets/instructions.md"));
        return Ok(());
    }

    let ws = db::resolve_workspace(cli.db.as_deref(), cli.workspace.as_deref())?;

    let db_existed = ws.db_path.exists();
    let is_init = matches!(cli.command, cli::Command::Init);
    let has_explicit_db =
        cli.db.is_some() || std::env::var("ENGRAMS_DB").is_ok_and(|p| !p.is_empty());

    // Fail closed before `db::open` (creating no directories or files) when a
    // non-`init` workspace/CWD command targets a path with no existing database
    // (Decision 538 / Idea 5).
    if !db_existed && !is_init {
        if let Some(root) = ws.root.as_deref() {
            if let Some(parent_store) = db::find_parent_store_root(root) {
                anyhow::bail!(
                    "no engrams database at {} (found parent workspace database at {}); pass --workspace {} or run 'engrams init' to create a separate store",
                    ws.db_path.display(),
                    parent_store.join("engrams").join("context.db").display(),
                    parent_store.display()
                );
            }
        }
        if !has_explicit_db {
            anyhow::bail!(
                "no engrams database at {}; run 'engrams init' to initialize this workspace or pass --workspace <dir>",
                ws.db_path.display()
            );
        }
    }

    let is_migrate_or_init = matches!(cli.command, cli::Command::Migrate | cli::Command::Init);
    // Open (creating if needed) and validate schema version in a single PRAGMA read.
    let mut conn = db::open_and_validate(&ws.db_path, is_migrate_or_init)?;
    // Skip UpdateChecker on machine hook subcommands so pre-edit/pre-commit hooks
    // never stat/parse release_cache.json or spawn background GitHub TLS threads.
    let checker =
        (!should_skip_update_check(&cli.command)).then(|| release::UpdateChecker::new(&ws.db_path));

    let is_check = matches!(cli.command, cli::Command::Check { .. });
    let is_single_item_get = matches!(
        &cli.command,
        cli::Command::Decision {
            cmd: cli::DecisionCmd::Get { .. }
        } | cli::Command::Pattern {
            cmd: cli::PatternCmd::Get { .. }
        } | cli::Command::Custom {
            cmd: cli::CustomCmd::Get { .. }
        } | cli::Command::Schema {
            cmd: cli::SchemaCmd::Show { .. }
        }
    );

    let mut result = ops::dispatch(&mut conn, cli.command, &ws, !db_existed)?;

    if !cli.fields.is_empty() {
        project_fields(&mut result, &cli.fields);
    }

    let mut out = std::io::BufWriter::with_capacity(16 * 1024, std::io::stdout().lock());
    if cli.compact {
        strip_nulls(&mut result);
        if !is_single_item_get {
            clamp_compact_prose(&mut result);
        }
        write_line_safe_json(&mut out, &result, 0)?;
    } else {
        serde_json::to_writer_pretty(&mut out, &result)?;
    }
    out.write_all(b"\n")?;
    out.flush()?;
    drop(out);
    if is_check {
        if let Some(arr) = result.get("violations").and_then(|v| v.as_array()) {
            if !arr.is_empty() {
                // Exit 1 *after* printing the violations JSON so CI catches it
                // without an error-shape output obscuring the findings.
                if let Some(c) = checker {
                    c.print_notification();
                }
                std::process::exit(1);
            }
        }
    }
    // Print notification if a new version is available
    if let Some(c) = checker {
        c.print_notification();
    }

    Ok(())
}

fn should_skip_update_check(cmd: &cli::Command) -> bool {
    matches!(
        cmd,
        cli::Command::Advise { .. } | cli::Command::Check { .. }
    )
}

/// Canonical-name fallbacks: request `summary`/`name`, get a hit's `title` value.
const FIELD_ALIASES: &[(&str, &str)] = &[("summary", "title"), ("name", "title")];

fn project_fields(val: &mut serde_json::Value, fields: &[String]) {
    match val {
        serde_json::Value::Object(map) => {
            // Miss-guidance (query's empty-result advice) survives projection:
            // an agent requesting narrow fields still needs re-targeting help.
            let guidance = map.remove("miss_guidance");
            let mut new_map = serde_json::Map::new();
            for f in fields {
                if let Some(v) = map.remove(f) {
                    new_map.insert(f.clone(), v);
                } else if let Some((_, src)) = FIELD_ALIASES.iter().find(|(alias, _)| alias == f) {
                    if let Some(v) = map.remove(*src) {
                        new_map.insert(f.clone(), v);
                    }
                }
            }
            if let Some(g) = guidance {
                new_map.insert("miss_guidance".to_string(), g);
            }
            *map = new_map;
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                project_fields(item, fields);
            }
        }
        _ => {}
    }
}

fn strip_nulls(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::Object(map) => {
            map.retain(|k, v| {
                if v.is_null() {
                    return false;
                }
                if let Some(arr) = v.as_array() {
                    if arr.is_empty() && matches!(k.as_str(), "pr_urls" | "anchors" | "overrides") {
                        return false;
                    }
                }
                true
            });
            for v in map.values_mut() {
                strip_nulls(v);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                strip_nulls(v);
            }
        }
        _ => {}
    }
}

const COMPACT_LINE_MAX: usize = 500;
const COMPACT_PROSE_MAX: usize = 320;
const SPACES: &[u8; 64] = &[b' '; 64];

/// Extra escaped bytes beyond the raw UTF-8 byte length for each byte in `serde_json` output.
const JSON_ESCAPE_EXTRA: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 0x20 {
        table[i] = 5; // \u00XX = 6 bytes (+5 over raw byte)
        i += 1;
    }
    table[0x08] = 1; // \b
    table[0x09] = 1; // \t
    table[0x0A] = 1; // \n
    table[0x0C] = 1; // \f
    table[0x0D] = 1; // \r
    table[b'"' as usize] = 1; // \"
    table[b'\\' as usize] = 1; // \\
    table
};

#[inline]
fn json_escaped_str_len(s: &str) -> usize {
    let mut extra = 0usize;
    for &b in s.as_bytes() {
        extra += JSON_ESCAPE_EXTRA[b as usize] as usize;
    }
    2 + s.len() + extra
}

fn clamp_prose_str(s: &mut String, key_len: usize, was_truncated: &mut bool) {
    let max_escaped = COMPACT_LINE_MAX.saturating_sub(key_len + 24);
    let limit = COMPACT_PROSE_MAX.min(max_escaped);
    if s.len() <= limit && s.len().saturating_mul(6) + 2 <= max_escaped {
        return;
    }
    let mut escaped_len = json_escaped_str_len(s);
    if s.len() <= limit && escaped_len <= max_escaped {
        return;
    }
    let mut end = s.len().min(limit);
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
    escaped_len = json_escaped_str_len(s);
    while escaped_len > max_escaped && s.len() > 4 {
        s.pop(); // remove ellipsis
        let mut next_end = s.len().saturating_sub(16);
        while next_end > 0 && !s.is_char_boundary(next_end) {
            next_end -= 1;
        }
        s.truncate(next_end);
        s.push('…');
        escaped_len = json_escaped_str_len(s);
    }
    *was_truncated = true;
}

fn clamp_compact_prose(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::Object(map) => {
            let mut was_truncated = false;
            for (k, v) in map.iter_mut() {
                if let serde_json::Value::String(s) = v {
                    clamp_prose_str(s, k.len(), &mut was_truncated);
                }
            }
            if was_truncated && !map.contains_key("truncated") {
                map.insert("truncated".to_string(), serde_json::Value::Bool(true));
            }
            for v in map.values_mut() {
                clamp_compact_prose(v);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                clamp_compact_prose(v);
            }
        }
        _ => {}
    }
}

/// Exact compact JSON byte length of `val` if `<= limit`, short-circuiting with
/// `None` as soon as the accumulated length exceeds `limit` with zero heap allocations.
fn compact_len_up_to(val: &serde_json::Value, limit: usize) -> Option<usize> {
    match val {
        serde_json::Value::Null | serde_json::Value::Bool(true) => (4 <= limit).then_some(4),
        serde_json::Value::Bool(false) => (5 <= limit).then_some(5),
        serde_json::Value::Number(n) => {
            struct ByteCounter(usize);
            impl Write for ByteCounter {
                #[inline]
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    self.0 += buf.len();
                    Ok(buf.len())
                }
                #[inline]
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut counter = ByteCounter(0);
            serde_json::to_writer(&mut counter, n).ok()?;
            (counter.0 <= limit).then_some(counter.0)
        }
        serde_json::Value::String(s) => {
            if 2usize.saturating_add(s.len()) > limit {
                return None;
            }
            let len = json_escaped_str_len(s);
            (len <= limit).then_some(len)
        }
        serde_json::Value::Array(arr) => {
            if arr.is_empty() {
                return (2 <= limit).then_some(2);
            }
            let mut total = arr.len().saturating_add(1);
            if total > limit {
                return None;
            }
            for item in arr {
                total += compact_len_up_to(item, limit - total)?;
            }
            Some(total)
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                return (2 <= limit).then_some(2);
            }
            let mut total = map.len().saturating_mul(2).saturating_add(1);
            if total > limit {
                return None;
            }
            for (k, v) in map {
                if 2usize.saturating_add(k.len()) > limit - total {
                    return None;
                }
                total = total.saturating_add(json_escaped_str_len(k));
                if total > limit {
                    return None;
                }
                total += compact_len_up_to(v, limit - total)?;
            }
            Some(total)
        }
    }
}

#[inline]
fn write_spaces<W: Write>(out: &mut W, mut count: usize) -> std::io::Result<()> {
    while count >= SPACES.len() {
        out.write_all(SPACES)?;
        count -= SPACES.len();
    }
    if count > 0 {
        out.write_all(&SPACES[..count])?;
    }
    Ok(())
}

fn write_line_safe_json<W: Write>(
    out: &mut W,
    val: &serde_json::Value,
    indent: usize,
) -> std::io::Result<()> {
    match val {
        serde_json::Value::Array(arr) if !arr.is_empty() => {
            if let Some(limit) = COMPACT_LINE_MAX.checked_sub(indent) {
                if compact_len_up_to(val, limit).is_some() {
                    return serde_json::to_writer(&mut *out, val).map_err(std::io::Error::other);
                }
            }
            out.write_all(b"[\n")?;
            let child_indent = indent + 1;
            let len = arr.len();
            for (i, item) in arr.iter().enumerate() {
                write_spaces(out, child_indent)?;
                write_line_safe_json(out, item, child_indent)?;
                if i + 1 < len {
                    out.write_all(b",\n")?;
                } else {
                    out.write_all(b"\n")?;
                }
            }
            write_spaces(out, indent)?;
            out.write_all(b"]")
        }
        serde_json::Value::Object(map) if !map.is_empty() => {
            if let Some(limit) = COMPACT_LINE_MAX.checked_sub(indent) {
                if compact_len_up_to(val, limit).is_some() {
                    return serde_json::to_writer(&mut *out, val).map_err(std::io::Error::other);
                }
            }
            out.write_all(b"{\n")?;
            let child_indent = indent + 1;
            let len = map.len();
            for (i, (k, v)) in map.iter().enumerate() {
                write_spaces(out, child_indent)?;
                serde_json::to_writer(&mut *out, k).map_err(std::io::Error::other)?;
                out.write_all(b":")?;
                let k_json_len = json_escaped_str_len(k);
                write_line_safe_json(out, v, child_indent + k_json_len + 1)?;
                if i + 1 < len {
                    out.write_all(b",\n")?;
                } else {
                    out.write_all(b"\n")?;
                }
            }
            write_spaces(out, indent)?;
            out.write_all(b"}")
        }
        _ => serde_json::to_writer(&mut *out, val).map_err(std::io::Error::other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn legacy_clamp_compact_prose(val: &mut Value) {
        match val {
            Value::Object(map) => {
                let mut was_truncated = false;
                for (k, v) in map.iter_mut() {
                    if let Value::String(s) = v {
                        let max_escaped = COMPACT_LINE_MAX.saturating_sub(k.len() + 24);
                        let limit = COMPACT_PROSE_MAX.min(max_escaped);
                        let mut escaped_len = serde_json::to_string(s).map_or(0, |j| j.len());
                        if s.len() > limit || escaped_len > max_escaped {
                            let mut end = s.len().min(limit);
                            while end > 0 && !s.is_char_boundary(end) {
                                end -= 1;
                            }
                            s.truncate(end);
                            s.push('…');
                            escaped_len = serde_json::to_string(s).map_or(0, |j| j.len());
                            while escaped_len > max_escaped && s.len() > 4 {
                                s.pop();
                                let mut next_end = s.len().saturating_sub(16);
                                while next_end > 0 && !s.is_char_boundary(next_end) {
                                    next_end -= 1;
                                }
                                s.truncate(next_end);
                                s.push('…');
                                escaped_len = serde_json::to_string(s).map_or(0, |j| j.len());
                            }
                            was_truncated = true;
                        }
                    }
                }
                if was_truncated && !map.contains_key("truncated") {
                    map.insert("truncated".to_string(), Value::Bool(true));
                }
                for v in map.values_mut() {
                    legacy_clamp_compact_prose(v);
                }
            }
            Value::Array(arr) => {
                for v in arr {
                    legacy_clamp_compact_prose(v);
                }
            }
            _ => {}
        }
    }

    fn legacy_write_line_safe_json<W: Write>(
        out: &mut W,
        val: &Value,
        indent: usize,
    ) -> std::io::Result<()> {
        let single = serde_json::to_string(val).unwrap_or_default();
        if indent + single.len() <= COMPACT_LINE_MAX {
            return out.write_all(single.as_bytes());
        }
        match val {
            Value::Array(arr) if !arr.is_empty() => {
                out.write_all(b"[\n")?;
                let child_indent = indent + 1;
                for (i, item) in arr.iter().enumerate() {
                    for _ in 0..child_indent {
                        out.write_all(b" ")?;
                    }
                    legacy_write_line_safe_json(out, item, child_indent)?;
                    if i + 1 < arr.len() {
                        out.write_all(b",\n")?;
                    } else {
                        out.write_all(b"\n")?;
                    }
                }
                for _ in 0..indent {
                    out.write_all(b" ")?;
                }
                out.write_all(b"]")
            }
            Value::Object(map) if !map.is_empty() => {
                out.write_all(b"{\n")?;
                let child_indent = indent + 1;
                let len = map.len();
                for (i, (k, v)) in map.iter().enumerate() {
                    for _ in 0..child_indent {
                        out.write_all(b" ")?;
                    }
                    let k_json = serde_json::to_string(k).unwrap_or_default();
                    out.write_all(k_json.as_bytes())?;
                    out.write_all(b":")?;
                    legacy_write_line_safe_json(out, v, child_indent + k_json.len() + 1)?;
                    if i + 1 < len {
                        out.write_all(b",\n")?;
                    } else {
                        out.write_all(b"\n")?;
                    }
                }
                for _ in 0..indent {
                    out.write_all(b" ")?;
                }
                out.write_all(b"}")
            }
            _ => out.write_all(single.as_bytes()),
        }
    }

    #[test]
    fn test_json_escaped_str_len_matches_serde_json() {
        for b in 0u8..=127u8 {
            let s = String::from_utf8(vec![b]).unwrap();
            assert_eq!(
                json_escaped_str_len(&s),
                serde_json::to_string(&s).unwrap().len(),
                "mismatch for ASCII byte 0x{b:02x}"
            );
        }

        let cases = [
            "",
            "plain ascii string",
            r#"quotes " and \ backslashes \\"#,
            "\x00\x01\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x1f\x7f",
            "multi-byte: café … \u{07ff} \u{0800} \u{2028} \u{2029} \u{fffd}",
            "emojis: 🦀 🚀 👨‍👩‍👧‍👦 🏳️‍🌈",
            "mixed: \"🦀\"\n\\tab\t\x00end…",
        ];
        for s in cases {
            assert_eq!(
                json_escaped_str_len(s),
                serde_json::to_string(s).unwrap().len(),
                "mismatch for {s:?}"
            );
        }
    }

    #[test]
    fn test_compact_len_up_to_exact_and_short_circuits() {
        let samples = vec![
            json!(null),
            json!(true),
            json!(false),
            json!(0),
            json!(-1),
            json!(i64::MIN),
            json!(u64::MAX),
            json!(0.0),
            json!(-0.0),
            json!(1.2345678901234567e-15),
            json!(1e30),
            json!(""),
            json!("hello \"world\" \n\t\x00 🦀"),
            json!([]),
            json!({}),
            json!([1, "two", null, true, false, [], {}]),
            json!({
                "alpha": [1, 2, {"nested\nkey": "val\x01🦀"}],
                "empty_arr": [],
                "empty_obj": {},
            }),
        ];

        for v in &samples {
            let exact = serde_json::to_string(v).unwrap().len();
            assert_eq!(compact_len_up_to(v, usize::MAX), Some(exact));
            for limit in 0..=(exact + 3) {
                let got = compact_len_up_to(v, limit);
                if exact <= limit {
                    assert_eq!(got, Some(exact), "limit={limit} for {v:?}");
                } else {
                    assert_eq!(got, None, "limit={limit} for {v:?}");
                }
            }
        }
    }

    #[test]
    fn test_clamp_compact_prose_equivalence() {
        let samples = vec![
            json!({
                "short": "tiny",
                "medium": "a".repeat(200),
                "exact_320": "b".repeat(320),
                "over_320": "c".repeat(321),
                "control_heavy": "\x00".repeat(90),
                "emoji_boundary": format!("{}🦀🦀🦀", "x".repeat(318)),
                "nested": [
                    {"summary": format!("{}\n\"\\", "y".repeat(400))},
                    {"already": "z".repeat(400), "truncated": false}
                ]
            }),
            json!([
                {"k": "\x1f".repeat(120)},
                {"long_key_".repeat(45): "hello world with control \x01\x02\x03"}
            ]),
        ];

        for sample in samples {
            let mut actual = sample.clone();
            let mut expected = sample;
            clamp_compact_prose(&mut actual);
            legacy_clamp_compact_prose(&mut expected);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn test_write_line_safe_json_equivalence_and_boundaries() {
        // Construct exact 499, 500, and 501 byte compact JSON objects:
        // `{"k":"..."}` has 7 structural/key bytes (`{"k":"` = 6, `"}` = 2 -> 8 bytes total + payload).
        let obj_499 = json!({ "k": "a".repeat(491) });
        let obj_500 = json!({ "k": "a".repeat(492) });
        let obj_501 = json!({ "k": "a".repeat(493) });
        assert_eq!(serde_json::to_string(&obj_499).unwrap().len(), 499);
        assert_eq!(serde_json::to_string(&obj_500).unwrap().len(), 500);
        assert_eq!(serde_json::to_string(&obj_501).unwrap().len(), 501);

        // Deep nesting > 64 indent spaces to exercise multi-chunk `write_spaces`.
        let mut deep = json!({ "leaf": "v".repeat(500) });
        for _ in 0..70 {
            deep = json!([deep]);
        }

        let cases = vec![
            json!(null),
            json!([]),
            json!({}),
            obj_499,
            obj_500,
            obj_501,
            json!([
                "x".repeat(495),
                "x".repeat(496),
                [],
                {},
                {"esc\"key\\\n\x01": ["y".repeat(260), "z".repeat(260)]}
            ]),
            deep,
        ];

        for v in &cases {
            for indent in [0usize, 1, 2, 65, 505] {
                let mut actual = Vec::new();
                let mut expected = Vec::new();
                write_line_safe_json(&mut actual, v, indent).unwrap();
                legacy_write_line_safe_json(&mut expected, v, indent).unwrap();
                assert_eq!(
                    actual,
                    expected,
                    "byte mismatch at indent={indent} for {}",
                    serde_json::to_string(v).unwrap()
                );
                let parsed: Value = serde_json::from_slice(&actual).unwrap();
                assert_eq!(&parsed, v);
            }
        }
    }

    #[test]
    fn test_should_skip_update_check_for_machine_hooks() {
        let advise = cli::Cli::parse_from(["engrams", "advise", "src/main.rs"]);
        assert!(should_skip_update_check(&advise.command));

        let check = cli::Cli::parse_from(["engrams", "check", "--staged"]);
        assert!(should_skip_update_check(&check.command));

        let prime = cli::Cli::parse_from(["engrams", "prime"]);
        assert!(!should_skip_update_check(&prime.command));

        let usage = cli::Cli::parse_from(["engrams", "usage", "--since", "2w"]);
        assert!(!should_skip_update_check(&usage.command));
    }
}
