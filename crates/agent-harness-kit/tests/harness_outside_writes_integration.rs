//! `harness.outside_writes` (ADR-89 amendment of 2026-11-09): an edit-tool write
//! into a linked worktree of the session's repository at an old commit that
//! holds no gates, a fresh clone, and the `deny` mode with `allow_paths`. Real
//! git repositories and the real binary. Needs `git`.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const TYPES: &str = "schema_version: 2\nrules:\n  header.required-fields: error\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\", \".github/workflows\", \".urzua/config.yaml\"], by: maintainers}\n";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n";
const ADR: &str = "docs/adr/ADR-1-a.md";

fn session_config(extra: &str) -> String {
    format!("{TYPES}harness:\n{extra}  guardrails:\n    acceptance: {{enabled: true}}\n    protected-paths: {{enabled: true}}\n    editor-hook: {{enabled: true}}\n{AUTHORITY}")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `P/proj`: a first commit with an ungoverned configuration (no `harness`, no
/// `authority`), then a second that adds the gates. Returns the parent, the
/// project and the first commit.
fn project(name: &str, extra: &str) -> (common::TempDir, PathBuf, String) {
    let parent = common::TempDir::new(&format!("urzua-outside-{name}"));
    let proj = parent.join("proj");
    for d in ["docs/adr", ".urzua", ".claude", ".github/workflows"] {
        std::fs::create_dir_all(proj.join(d)).unwrap();
    }
    git(&proj, &["init", "-q"]);
    git(&proj, &["config", "user.email", "t@example.com"]);
    git(&proj, &["config", "user.name", "t"]);
    std::fs::write(proj.join(".urzua/config.yaml"), TYPES).unwrap();
    std::fs::write(proj.join(ADR), PROPOSED).unwrap();
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-q", "-m", "old"]);
    let old = git(&proj, &["rev-parse", "HEAD"]);
    std::fs::write(proj.join(".urzua/config.yaml"), session_config(extra)).unwrap();
    std::fs::write(proj.join(".claude/settings.json"), "{}\n").unwrap();
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-q", "-m", "gates"]);
    (parent, proj, old)
}

fn worktree(parent: &Path, proj: &Path, old: &str) -> PathBuf {
    let wt = parent.join("wt");
    git(
        proj,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
            old,
        ],
    );
    wt
}

/// The editor hook of a session in `proj`, run for a Claude Code tool call.
fn translate(proj: &Path, payload: serde_json::Value) -> serde_json::Value {
    let out = common::run_hook(proj, "edit", &payload.to_string(), None, Some(proj), &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null)
}

#[test]
fn multiedit_and_notebookedit_into_a_linked_worktree_are_judged_under_shared() {
    let (parent, proj, old) = project("translator", "  outside_writes: shared\n");
    let wt = worktree(&parent, &proj, &old);
    std::fs::create_dir_all(wt.join(".github/workflows")).unwrap();
    std::fs::write(wt.join(".github/workflows/x.yml"), "name: x\n").unwrap();
    std::fs::create_dir_all(wt.join(".claude")).unwrap();
    std::fs::write(
        wt.join(".claude/nb.ipynb"),
        r#"{"cells":[{"cell_type":"code","id":"a","metadata":{},"source":"1","outputs":[],"execution_count":null}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#,
    )
    .unwrap();
    let multi = translate(
        &proj,
        serde_json::json!({
            "tool_name": "MultiEdit", "cwd": proj.to_string_lossy(),
            "tool_input": {
                "file_path": wt.join(".github/workflows/x.yml").to_string_lossy(),
                "edits": [{"old_string": "name: x", "new_string": "name: y"}],
            },
        }),
    );
    assert_eq!(
        multi["hookSpecificOutput"]["permissionDecision"], "deny",
        "{multi}"
    );
    let note = translate(
        &proj,
        serde_json::json!({
            "tool_name": "NotebookEdit", "cwd": proj.to_string_lossy(),
            "tool_input": {
                "notebook_path": wt.join(".claude/nb.ipynb").to_string_lossy(),
                "cell_id": "a", "new_source": "2",
            },
        }),
    );
    assert_eq!(
        note["hookSpecificOutput"]["permissionDecision"], "deny",
        "{note}"
    );
}
