//! Wave 1B (`policy-hooks`) acceptance and regression tests:
//! - Archived checkable patterns excluded and pruned from `.omp/rules/` (and skipped by `check`)
//! - Colliding pattern slugs disambiguated (`engrams-<slug>.md` + `engrams-<slug>-<id>.md`)
//! - Multiline regex checks + `RegexSet` line-anchor compatibility + scope pre-filtering
//! - Lazy `sg` availability check + batched `sg run -p <expr> -l <lang> --json=stream`
//! - Release-first binary resolution (with newer-debug fallback) in pre-commit hook & advisor

use assert_cmd::Command;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn engrams(db_path: &Path) -> Command {
    let mut cmd = Command::cargo_bin("engrams").unwrap();
    cmd.arg("--db").arg(db_path);
    cmd.env("ENGRAMS_NO_UPDATE_CHECK", "1");
    cmd
}

fn workspace() -> (TempDir, PathBuf) {
    let temp = TempDir::new().unwrap();
    let db = temp.path().join("engrams").join("context.db");
    (temp, db)
}

#[test]
fn archived_checkable_patterns_are_excluded_and_pruned_from_rules_export() {
    let (temp, db) = workspace();
    let rules_dir = temp.path().join(".omp").join("rules");

    let out1 = engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "Active Rule",
            "--check-kind",
            "regex",
            "--check",
            "FORBIDDEN_ACTIVE",
            "--severity",
            "error",
            "--anchor",
            "src",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let active_id = serde_json::from_slice::<Value>(&out1).unwrap()["id"]
        .as_i64()
        .unwrap();

    let out2 = engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "Retired Interrupt",
            "--check-kind",
            "regex",
            "--check",
            "FORBIDDEN_RETIRED",
            "--severity",
            "error",
            "--anchor",
            "src",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let retired_id = serde_json::from_slice::<Value>(&out2).unwrap()["id"]
        .as_i64()
        .unwrap();

    // Initial export writes both rule files.
    let initial = engrams(&db)
        .args(["install", "--harness", "omp"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let initial_json: Value = serde_json::from_slice(&initial).unwrap();
    assert_eq!(initial_json["rules"].as_i64(), Some(2));
    assert!(rules_dir.join("engrams-active-rule.md").exists());
    assert!(rules_dir.join("engrams-retired-interrupt.md").exists());

    // Archive the second pattern (simulating `engrams prune --apply`).
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE system_patterns SET archived = 1 WHERE id = ?1",
            [retired_id],
        )
        .unwrap();
    }

    // Doctor detects that the on-disk manifest still lists an archived pattern.
    let doc_out = engrams(&db)
        .arg("doctor")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let doc: Value = serde_json::from_slice(&doc_out).unwrap();
    assert_eq!(doc["rules"]["stale"].as_bool(), Some(true));

    // Re-export prunes the archived rule file and removes it from the manifest.
    let refreshed = engrams(&db)
        .args(["rules", "export", "--harness", "omp"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let refreshed_json: Value = serde_json::from_slice(&refreshed).unwrap();
    assert_eq!(refreshed_json["rules"].as_i64(), Some(1));
    assert!(rules_dir.join("engrams-active-rule.md").exists());
    assert!(
        !rules_dir.join("engrams-retired-interrupt.md").exists(),
        "archived pattern rule file must be pruned from .omp/rules"
    );

    let mf_raw = fs::read_to_string(rules_dir.join(".engrams-manifest.json")).unwrap();
    let mf: Value = serde_json::from_str(&mf_raw).unwrap();
    let mf_rules = mf["rules"].as_array().unwrap();
    assert_eq!(mf_rules.len(), 1);
    assert_eq!(mf_rules[0]["pattern_id"].as_i64(), Some(active_id));

    // `engrams check` also ignores the archived pattern while enforcing the active one.
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(
        temp.path().join("src").join("lib.rs"),
        "pub const X: &str = \"FORBIDDEN_RETIRED\";\n",
    )
    .unwrap();
    engrams(&db)
        .args(["check", "--paths", "src/lib.rs"])
        .assert()
        .success();
}

#[test]
fn colliding_pattern_slugs_emit_distinct_rule_files_and_manifest_entries() {
    let (temp, db) = workspace();
    let rules_dir = temp.path().join(".omp").join("rules");

    let out1 = engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "No unwrap()",
            "--description",
            "Avoid bare unwrap() calls",
            "--check-kind",
            "regex",
            "--check",
            r"\.unwrap\(\)",
            "--severity",
            "error",
            "--anchor",
            "src",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id1 = serde_json::from_slice::<Value>(&out1).unwrap()["id"]
        .as_i64()
        .unwrap();

    let out2 = engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "No unwrap",
            "--description",
            "Avoid unwrap_unchecked too",
            "--check-kind",
            "regex",
            "--check",
            r"\.unwrap_unchecked\(",
            "--severity",
            "warn",
            "--anchor",
            "src",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id2 = serde_json::from_slice::<Value>(&out2).unwrap()["id"]
        .as_i64()
        .unwrap();

    let export_out = engrams(&db)
        .args(["rules", "export", "--harness", "omp"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let export_json: Value = serde_json::from_slice(&export_out).unwrap();
    assert_eq!(export_json["rules"].as_i64(), Some(2));

    let first_file = rules_dir.join("engrams-no-unwrap.md");
    let second_fname = format!("engrams-no-unwrap-{id2}.md");
    let second_file = rules_dir.join(&second_fname);
    assert!(
        first_file.exists(),
        "first colliding slug keeps canonical filename"
    );
    assert!(
        second_file.exists(),
        "second colliding slug disambiguates with -<id>"
    );

    let first_body = fs::read_to_string(&first_file).unwrap();
    let second_body = fs::read_to_string(&second_file).unwrap();
    assert!(first_body.contains("name: engrams-no-unwrap\n"));
    assert!(first_body.contains("# No unwrap()\n"));
    assert!(second_body.contains(&format!("name: engrams-no-unwrap-{id2}\n")));
    assert!(second_body.contains("# No unwrap\n"));

    let mf_raw = fs::read_to_string(rules_dir.join(".engrams-manifest.json")).unwrap();
    let mf: Value = serde_json::from_str(&mf_raw).unwrap();
    let rules = mf["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0]["pattern_id"].as_i64(), Some(id1));
    assert_eq!(rules[0]["file"].as_str(), Some("engrams-no-unwrap.md"));
    assert_eq!(rules[1]["pattern_id"].as_i64(), Some(id2));
    assert_eq!(rules[1]["file"].as_str(), Some(second_fname.as_str()));

    // Re-export is deterministic and does not report staleness.
    engrams(&db)
        .args(["rules", "export", "--harness", "omp"])
        .assert()
        .success();
    assert_eq!(
        mf_raw,
        fs::read_to_string(rules_dir.join(".engrams-manifest.json")).unwrap()
    );
}

#[test]
fn multiline_regex_catches_rustfmt_wrapped_chain_with_accurate_line_number() {
    let (temp, db) = workspace();
    fs::create_dir_all(temp.path().join("src").join("ops")).unwrap();
    fs::create_dir_all(temp.path().join("docs")).unwrap();

    // Out-of-scope file: even binary bytes must not interfere when zero checks apply.
    fs::write(
        temp.path().join("docs").join("blob.bin"),
        [0xff_u8, 0xfe, 0x00],
    )
    .unwrap();

    let rust_src = "\
pub fn render(items: &[&str]) -> String {
    let header = \"ok\";
    let joined = items
        .iter()
        .copied()
        .collect::<Vec<_>>()
        .join(\", \");
    format!(\"{header}: {joined}\")
}
";
    fs::write(temp.path().join("src").join("ops").join("fmt.rs"), rust_src).unwrap();

    engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "No collect().join()",
            "--description",
            "Avoid intermediate Vec before join",
            "--check-kind",
            "regex",
            "--check",
            r"\.collect::<Vec<_>>\(\)\s*\.join\(",
            "--severity",
            "error",
            "--anchor",
            "src/ops",
        ])
        .assert()
        .success();

    // Also include a line-anchored pattern to verify RegexSet multi-line pre-filtering.
    engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "No pub fn render",
            "--check-kind",
            "regex",
            "--check",
            r"^pub fn render\(",
            "--severity",
            "warn",
            "--anchor",
            "src/ops",
        ])
        .assert()
        .success();

    let out = engrams(&db)
        .args(["check", "--paths", "src/ops/fmt.rs,docs/blob.bin"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let json: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["files_checked"].as_i64(), Some(2));

    let violations = json["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 2, "violations: {violations:?}");

    let ml = violations
        .iter()
        .find(|v| v["pattern"].as_str() == Some("No collect().join()"))
        .expect("multiline regex violation");
    assert_eq!(ml["file"].as_str(), Some("src/ops/fmt.rs"));
    assert_eq!(
        ml["line"].as_i64(),
        Some(6),
        "multiline match starts on line 6 (.collect::<Vec<_>>())"
    );

    let anchored = violations
        .iter()
        .find(|v| v["pattern"].as_str() == Some("No pub fn render"))
        .expect("line-anchored regex violation");
    assert_eq!(anchored["line"].as_i64(), Some(1));
}

#[cfg(unix)]
#[test]
fn ast_checks_are_lazy_when_out_of_scope_and_batched_per_pattern_and_lang() {
    use std::os::unix::fs::PermissionsExt;

    let (temp, db) = workspace();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::create_dir_all(temp.path().join("other")).unwrap();
    fs::write(temp.path().join("src").join("a.rs"), "fn a() {}\nbad();\n").unwrap();
    fs::write(temp.path().join("src").join("b.rs"), "fn b() {}\n").unwrap();
    fs::write(
        temp.path().join("src").join("c.rs"),
        "fn c1() {}\nfn c2() {}\nbad();\n",
    )
    .unwrap();
    fs::write(temp.path().join("other").join("note.rs"), "bad();\n").unwrap();

    // Fake `sg` binary that logs every invocation and emits --json=stream matches.
    let bin_dir = TempDir::new().unwrap();
    let log_file = bin_dir.path().join("sg_calls.log");
    let sg_script = bin_dir.path().join("sg");
    let script = format!(
        "#!/bin/sh
echo \"$*\" >> \"{log}\"
if [ \"$1\" = \"--version\" ]; then
  echo \"ast-grep 0.30.0\"
  exit 0
fi
# Args: run -p <expr> -l <lang> --json=stream <files...>
shift 6
for f in \"$@\"; do
  case \"$f\" in
    */a.rs) printf '{{\"file\":\"%s\",\"range\":{{\"start\":{{\"line\":1}}}}}}\\n' \"$f\" ;;
    */c.rs) printf '{{\"file\":\"%s\",\"range\":{{\"start\":{{\"line\":2}}}}}}\\n' \"$f\" ;;
  esac
done
exit 0
",
        log = log_file.display()
    );
    fs::write(&sg_script, script).unwrap();
    let mut perms = fs::metadata(&sg_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&sg_script, perms).unwrap();

    engrams(&db)
        .args([
            "pattern",
            "log",
            "--name",
            "No bad() call",
            "--check-kind",
            "ast",
            "--check",
            "bad()",
            "--severity",
            "error",
            "--anchor",
            "src",
        ])
        .assert()
        .success();

    let path_env = format!(
        "{}:{}",
        bin_dir.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // 1. Out-of-scope file must NOT spawn `sg --version` or `sg run`.
    engrams(&db)
        .env("PATH", &path_env)
        .args(["check", "--paths", "other/note.rs"])
        .assert()
        .success();
    assert!(
        !log_file.exists(),
        "sg must not be spawned when no ast pattern is in scope"
    );

    // 2. Three in-scope Rust files must invoke `sg --version` once and `sg run` ONCE.
    let out = engrams(&db)
        .env("PATH", &path_env)
        .args(["check", "--paths", "src"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let json: Value = serde_json::from_slice(&out).unwrap();
    let violations = json["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 2, "violations: {violations:?}");
    assert_eq!(violations[0]["file"].as_str(), Some("src/a.rs"));
    assert_eq!(violations[0]["line"].as_i64(), Some(2));
    assert_eq!(violations[1]["file"].as_str(), Some("src/c.rs"));
    assert_eq!(violations[1]["line"].as_i64(), Some(3));

    let calls: Vec<String> = fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        calls.len(),
        2,
        "expected exactly 1 `--version` + 1 batched `run` call, got: {calls:?}"
    );
    assert_eq!(calls[0], "--version");
    assert!(calls[1].starts_with("run -p bad() -l rust --json=stream "));

    // 3. When `sg` is absent from PATH, the stderr note is emitted exactly once.
    let empty_bin = TempDir::new().unwrap();
    let missing_out = engrams(&db)
        .env("PATH", empty_bin.path())
        .args(["check", "--paths", "src"])
        .output()
        .unwrap();
    assert!(missing_out.status.success());
    let stderr = String::from_utf8_lossy(&missing_out.stderr);
    assert_eq!(
        stderr
            .matches("note: ast-grep (`sg`) not found on PATH; ast checks were skipped.")
            .count(),
        1,
        "stderr note should appear once: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn pre_commit_hook_prefers_release_unless_debug_is_newer() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempDir::new().unwrap();
    std::process::Command::new("git")
        .arg("init")
        .current_dir(repo.path())
        .output()
        .unwrap();

    Command::cargo_bin("engrams")
        .unwrap()
        .env("ENGRAMS_NO_UPDATE_CHECK", "1")
        .arg("--workspace")
        .arg(repo.path())
        .arg("init")
        .assert()
        .success();

    Command::cargo_bin("engrams")
        .unwrap()
        .env("ENGRAMS_NO_UPDATE_CHECK", "1")
        .arg("--workspace")
        .arg(repo.path())
        .args(["install", "--harness", "omp", "--hooks"])
        .assert()
        .success();

    let hook = fs::read_to_string(repo.path().join(".git/hooks/pre-commit")).unwrap();
    assert!(
        hook.contains("target/release/engrams") && hook.contains("-nt"),
        "hook should dynamically compare release vs debug mtimes: {hook}"
    );

    // Stage a dummy file so the hook doesn't exit at the empty-staged fast-path.
    fs::write(repo.path().join("staged.txt"), "hello\n").unwrap();
    std::process::Command::new("git")
        .args(["add", "staged.txt"])
        .current_dir(repo.path())
        .output()
        .unwrap();

    // Provide a hermetic `python3` shim so the test does not depend on host pyenv shims.
    let shim_dir = TempDir::new().unwrap();
    let py_shim = shim_dir.path().join("python3");
    fs::write(&py_shim, "#!/bin/sh\ncat >/dev/null\nexit 0\n").unwrap();
    let mut py_perms = fs::metadata(&py_shim).unwrap().permissions();
    py_perms.set_mode(0o755);
    fs::set_permissions(&py_shim, py_perms).unwrap();
    let hook_path_env = format!(
        "{}:/opt/homebrew/bin:/usr/bin:/bin",
        shim_dir.path().display()
    );

    let marker = repo.path().join("picked.txt");
    let release_dir = repo.path().join("target/release");
    let debug_dir = repo.path().join("target/debug");
    fs::create_dir_all(&release_dir).unwrap();
    fs::create_dir_all(&debug_dir).unwrap();

    let release_bin = release_dir.join("engrams");
    let debug_bin = debug_dir.join("engrams");
    for (bin, label) in [(&release_bin, "release"), (&debug_bin, "debug")] {
        fs::write(
            bin,
            format!(
                "#!/bin/sh\necho {label} > \"{}\"\nprintf '{{\"violations\":[]}}\\n'\n",
                marker.display()
            ),
        )
        .unwrap();
        let mut p = fs::metadata(bin).unwrap().permissions();
        p.set_mode(0o755);
        fs::set_permissions(bin, p).unwrap();
    }

    // Make release newer than debug -> hook picks release.
    std::process::Command::new("touch")
        .args(["-t", "202601010000", debug_bin.to_str().unwrap()])
        .status()
        .unwrap();
    std::process::Command::new("touch")
        .args(["-t", "202601020000", release_bin.to_str().unwrap()])
        .status()
        .unwrap();

    let status = std::process::Command::new("sh")
        .arg(repo.path().join(".git/hooks/pre-commit"))
        .env("PATH", &hook_path_env)
        .current_dir(repo.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "release");

    // Make debug newer than release -> hook picks debug.
    std::process::Command::new("touch")
        .args(["-t", "202601030000", debug_bin.to_str().unwrap()])
        .status()
        .unwrap();

    let status = std::process::Command::new("sh")
        .arg(repo.path().join(".git/hooks/pre-commit"))
        .env("PATH", &hook_path_env)
        .current_dir(repo.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "debug");

    // Installed advisor extension also embeds the release-first mtime check.
    let ext_ts =
        fs::read_to_string(repo.path().join(".omp/extensions/engrams-advisor/index.ts")).unwrap();
    assert!(ext_ts.contains("releaseStat.mtimeMs >= debugStat.mtimeMs"));
}
