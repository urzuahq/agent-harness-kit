//! The judge of the protected-paths guardrail (`MILE-439`, the maintainer's
//! decision 4282): an edit to a protected path the guardrail would refuse is put
//! to a configured command first, whose verdict allows it with a report line,
//! refuses it, or escalates it to a decider; a command that cannot answer goes
//! to `on_error`. The files urzua keeps itself are never judged, and without a
//! judge nothing changes. Real git repositories and the real binary; the judges
//! are `sh` scripts.
//!
//! Verifies: MILE-439

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const TYPES: &str = "schema_version: 2\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\", \".urzua\"], by: maintainers}\n";
const SETTINGS: &str = ".claude/settings.json";

fn config(judge: &str) -> String {
    format!("{TYPES}harness:\n  adapters: [claude-code]\n  guardrails:\n    acceptance: {{enabled: true}}\n    protected-paths:\n      enabled: true\n{judge}    editor-hook: {{enabled: true}}\n{AUTHORITY}")
}

/// The `judge` key running `sh judge/<script>`, indented under `protected-paths`.
fn judge(script: &str, extra: &str) -> String {
    format!("      judge: {{command: [sh, judge/{script}]{extra}}}\n")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git should run");
    assert!(out.status.success(), "git {args:?} failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const SCRIPTS: [(&str, &str); 9] = [
    (
        "allow.sh",
        "cat > \"$(git rev-parse --path-format=absolute --git-common-dir)/../judge/payload.json\"\necho '{\"verdict\":\"allow\",\"reason\":\"a harness update\"}'\n",
    ),
    (
        "escalate.sh",
        "cat >/dev/null\necho '{\"verdict\":\"escalate\",\"reason\":\"not a bundle file\"}'\n",
    ),
    (
        "refuse.sh",
        "cat >/dev/null\necho '{\"verdict\":\"refuse\",\"reason\":\"weakens a hook\"}'\n",
    ),
    ("slow.sh", "cat >/dev/null\nsleep 30\n"),
    ("garbage.sh", "cat >/dev/null\necho 'not json at all'\n"),
    (
        "unknown.sh",
        "cat >/dev/null\necho '{\"verdict\":\"maybe\",\"reason\":\"x\"}'\n",
    ),
    (
        "fails.sh",
        "cat >/dev/null\necho '{\"verdict\":\"allow\",\"reason\":\"x\"}'\nexit 3\n",
    ),
    (
        "flood.sh",
        "cat >/dev/null\nhead -c 70000 /dev/zero | tr '\\0' 'x'\n",
    ),
    (
        "silent.sh",
        "cat >/dev/null\necho '{\"verdict\":\"allow\",\"reason\":\"x\"}'\n",
    ),
];

fn fixture(name: &str, config: &str) -> common::TempDir {
    let dir = common::TempDir::new(&format!("urzua-protected-judge-{name}"));
    fill(&dir, config);
    dir
}

/// A committed repository at `dir`, with `config`, the record and the judges.
fn fill(dir: &Path, config: &str) {
    for d in ["docs/adr", ".urzua", ".claude", "judge"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "t@example.com"]);
    git(dir, &["config", "user.name", "t"]);
    std::fs::write(
        dir.join(".gitignore"),
        ".urzua/cache/\njudge/payload.json\n",
    )
    .unwrap();
    std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
    std::fs::write(dir.join(SETTINGS), "{}\n").unwrap();
    std::fs::write(
        dir.join("docs/adr/ADR-1-a.md"),
        "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n",
    )
    .unwrap();
    for (file, text) in SCRIPTS {
        std::fs::write(dir.join("judge").join(file), text).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "fixture"]);
}

fn run_with_stdin(c: &mut Command, stdin: &str) -> Output {
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// `urzua harness run edit` for an agent's Write of `content` to `path`.
fn run_edit(dir: &Path, path: &str, content: &str) -> (i32, serde_json::Value) {
    let request = serde_json::json!({
        "event": "edit", "tool": "Write", "paths": [path], "content": content,
        "actor": "agent", "cwd": dir.to_string_lossy(),
    });
    let mut c = common::urzua();
    c.args(["harness", "run", "edit"]).current_dir(dir);
    let out = run_with_stdin(&mut c, &request.to_string());
    let v = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out:?}"));
    (out.status.code().unwrap(), v)
}

/// The Claude Code hook for a Write of `content` to `path`.
fn hook_write(dir: &Path, path: &str, content: &str) -> serde_json::Value {
    let payload = serde_json::json!({
        "tool_name": "Write", "cwd": dir.to_string_lossy(),
        "tool_input": {"file_path": dir.join(path).to_string_lossy(), "content": content},
    });
    hook(dir, &payload)
}

fn hook(dir: &Path, payload: &serde_json::Value) -> serde_json::Value {
    let out = common::run_hook(dir, "edit", &payload.to_string(), None, Some(dir), &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    if out.stdout.is_empty() {
        return serde_json::Value::Null;
    }
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

fn message(v: &serde_json::Value) -> &str {
    v["message"].as_str().unwrap_or_default()
}

#[test]
fn an_allowing_judge_lets_the_edit_through_with_a_report_line() {
    let dir = fixture("allow", &config(&judge("allow.sh", "")));
    let (code, v) = run_edit(&dir, SETTINGS, "{\"a\": 1}\n");
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verdict"], "allow", "{v}");
    let line = "protected-paths: .claude/settings.json allowed by the judge: a harness update";
    assert!(
        v["agent"].as_str().unwrap_or_default().contains(line),
        "{v}"
    );
    let h = hook_write(&dir, SETTINGS, "{\"a\": 1}\n");
    assert_eq!(
        h["hookSpecificOutput"]["permissionDecision"],
        serde_json::Value::Null,
        "{h}"
    );
    assert!(
        h["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_default()
            .contains(line),
        "{h}"
    );
}

#[test]
fn an_mcp_write_the_judge_allows_carries_the_report_line() {
    let dir = fixture("mcp-allow", &config(&judge("allow.sh", "")));
    let payload = serde_json::json!({
        "tool_name": "mcp__fs__write_file", "cwd": dir.to_string_lossy(),
        "tool_input": {"path": dir.join(SETTINGS).to_string_lossy(), "content": "{}\n"},
    });
    let h = hook(&dir, &payload);
    assert_eq!(
        h["hookSpecificOutput"]["permissionDecision"],
        serde_json::Value::Null,
        "{h}"
    );
    assert!(
        h["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_default()
            .contains("allowed by the judge: a harness update"),
        "{h}"
    );
    let payload: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("judge/payload.json")).unwrap())
            .unwrap();
    assert_eq!(payload["tool"], "mcp", "{payload}");
}

#[test]
fn an_escalating_judge_refuses_and_names_a_decider() {
    let dir = fixture("escalate", &config(&judge("escalate.sh", "")));
    let (code, v) = run_edit(&dir, SETTINGS, "{}\n");
    assert_eq!((code, v["verdict"].as_str()), (1, Some("block")), "{v}");
    assert!(
        message(&v).contains("not a bundle file; a decider must approve this"),
        "{v}"
    );
    let h = hook_write(&dir, SETTINGS, "{}\n");
    assert_eq!(h["hookSpecificOutput"]["permissionDecision"], "deny", "{h}");
}

#[test]
fn an_escalated_edit_that_is_also_a_gated_move_is_refused_not_asked() {
    let cfg = config(&judge("escalate.sh", ""))
        .replace(
            "acceptance: {enabled: true}",
            "acceptance: {enabled: true, in_session: ask}",
        )
        .replace(
            "    maintainers: {logins: [Alice]}\n",
            "    maintainers: {logins: [Alice]}\n    reviewers: {logins: [Bob]}\n",
        )
        .replace(
            "by: maintainers}\n    - {paths: [\".claude\", \".urzua\"]",
            "by: reviewers}\n    - {paths: [\".claude\", \".urzua\", \"docs/adr\"]",
        );
    let dir = fixture("escalate-ask", &cfg);
    let adr = "---\nStatus: Accepted\n---\n# ADR-1: T\n\nprose\n";
    let (code, v) = run_edit(&dir, "docs/adr/ADR-1-a.md", adr);
    assert_eq!((code, v["verdict"].as_str()), (1, Some("block")), "{v}");
    assert!(message(&v).contains("the judge escalated it"), "{v}");
    assert!(
        !message(&v).contains("a move the authority table reserves"),
        "{v}"
    );
    let h = hook_write(&dir, "docs/adr/ADR-1-a.md", adr);
    assert_eq!(h["hookSpecificOutput"]["permissionDecision"], "deny", "{h}");
}
