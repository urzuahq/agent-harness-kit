//! The harness runs from the binary. An install writes
//! no executable file and no hash; reformatting what it writes is not drift; a
//! script or pinned entry an older bundle left is named with the steps that
//! remove it; `status` says which registration is in effect; a hook registered
//! twice judges a call once; a session rooted elsewhere is judged by the
//! repository that holds the file. Real git repositories and the real binary.

mod common;

use std::path::Path;
use std::process::Command;

const CONFIG: &str = "schema_version: 2\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\nharness:\n  adapters: [claude-code]\n  instructions_file: AGENTS.md\n  guardrails:\n    acceptance: {enabled: true}\n    protected-paths: {enabled: true}\n    session-start: {enabled: true}\nauthority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\", \".urzua/config.yaml\"], by: maintainers}\n";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n";

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn repo(name: &str, config: &str) -> common::TempDir {
    let dir = common::TempDir::new(&format!("urzua-binhook-{name}"));
    for d in ["docs/adr", ".urzua"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@example.com"]);
    git(&dir, &["config", "user.name", "t"]);
    std::fs::write(dir.join(".gitignore"), ".urzua/cache/\n").unwrap();
    std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
    std::fs::write(dir.join("AGENTS.md"), "# Agents\n").unwrap();
    std::fs::write(dir.join("docs/adr/ADR-1-a.md"), PROPOSED).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "fixture"]);
    dir
}

fn urzua(dir: &Path, args: &[&str]) -> (i32, serde_json::Value) {
    let out = common::urzua()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let v = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.code().unwrap(), v)
}

fn installed(name: &str) -> common::TempDir {
    let dir = repo(name, CONFIG);
    let (code, v) = urzua(&dir, &["harness", "install"]);
    assert_eq!(code, 0, "{v}");
    dir
}

#[test]
fn a_session_rooted_elsewhere_is_judged_by_the_repository_that_holds_the_file() {
    let dir = installed("elsewhere");
    let elsewhere = common::TempDir::new("urzua-binhook-session-elsewhere");
    let payload = serde_json::json!({"tool_name": "Write", "cwd": elsewhere.to_string_lossy(), "tool_input": {"file_path": dir.join(".claude/settings.json").to_string_lossy(), "content": "{}"}}).to_string();
    // The session's project holds no configuration (a user-level plugin in
    // another directory), and the process runs there too.
    let out = common::run_hook(
        &elsewhere,
        "edit",
        &payload,
        None,
        Some(elsewhere.path()),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("\"permissionDecision\": \"deny\""), "{text}");
    let accepted = PROPOSED.replace("Proposed", "Accepted");
    let payload = serde_json::json!({"tool_name": "Write", "cwd": elsewhere.to_string_lossy(), "tool_input": {"file_path": dir.join("docs/adr/ADR-1-a.md").to_string_lossy(), "content": accepted}}).to_string();
    let out = common::run_hook(&elsewhere, "edit", &payload, None, None, &[]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("acceptance"),
        "{out:?}"
    );
}
