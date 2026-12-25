//! `harness.limits` (ADR-101 amendment of 2026-11-15, SPEC-3): undeclared, every
//! limit is the built-in value; a raised value takes effect in the engine, the
//! installed hook entry and the translator; a value below a floor and an unknown
//! key stop the load. Real git repositories, the real binary and translator.
//! Needs `git`, `python3` and `sh`.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::Command;

const TYPES: &str = "schema_version: 2\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: []\n    statuses:\n      values: [Proposed, Accepted]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted], by: maintainers}\n    - {paths: [\".claude\"], by: maintainers}\n";

fn config(limits: &str) -> String {
    format!(
        "{TYPES}harness:\n  adapters: [claude-code]\n{limits}  guardrails:\n    editor-hook: {{enabled: true}}\n    session-start: {{enabled: true}}\n    acceptance: {{enabled: true}}\n    protected-paths: {{enabled: true}}\n{AUTHORITY}"
    )
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn fixture(name: &str, config: &str) -> common::TempDir {
    let dir = common::TempDir::new(&format!("urzua-limits-{name}"));
    for d in ["docs/adr", ".urzua", ".claude"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@example.com"]);
    git(&dir, &["config", "user.name", "t"]);
    std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "fixture"]);
    dir
}

fn translate(dir: &Path, tool: &str, input: serde_json::Value) -> serde_json::Value {
    let payload = serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": tool, "cwd": dir.to_string_lossy(), "tool_input": input}).to_string();
    let out = common::run_hook(dir, "edit", &payload, None, Some(dir), &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null)
}

#[test]
fn a_raised_cap_judges_more_of_a_call_and_beyond_it_is_still_not_judged() {
    let mut deep = serde_json::json!({"path": "ok.txt", "content": "x"});
    for _ in 0..27 {
        deep = serde_json::json!({"wrap": deep});
    }
    let files: Vec<serde_json::Value> = (0..520)
        .map(|n| serde_json::json!({"path": format!("f{n}.txt"), "content": "x"}))
        .collect();
    let calls = [
        ("mcp__fs__write_file", deep),
        (
            "mcp__fs__write_files",
            serde_json::json!({ "files": files }),
        ),
    ];
    let unjudged = |v: &serde_json::Value| v.to_string().contains("did NOT judge");

    let plain = fixture("cap-plain", &config(""));
    for (tool, input) in &calls {
        let v = translate(&plain, tool, input.clone());
        assert!(unjudged(&v), "{tool} beyond the floor is not judged: {v}");
    }
    let raised = fixture(
        "cap-raised",
        &config("  limits: {input_depth: 40, paths_per_call: 600}\n"),
    );
    for (tool, input) in &calls {
        let v = translate(&raised, tool, input.clone());
        assert!(!unjudged(&v), "{tool} within the raised cap is judged: {v}");
    }
    let mut deeper = serde_json::json!({"path": "ok.txt", "content": "x"});
    for _ in 0..45 {
        deeper = serde_json::json!({"wrap": deeper});
    }
    let v = translate(&raised, "mcp__fs__write_file", deeper);
    assert!(
        unjudged(&v),
        "beyond the raised cap is still not judged: {v}"
    );
}
