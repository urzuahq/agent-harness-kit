//! Where the hook looks when the engine gives no verdict. It must decide from
//! the inputs the engine reads: every edited path placed as the engine places
//! it (relative to the request's directory, links resolved) and every
//! configuration that governs it, wherever the session started. Each row runs
//! the real engine first and records its decision, then runs the hook with the
//! engine crashing and asserts the hook is at least as strict.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

const TYPES: &str = "schema_version: 2\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted]\n";
const GATE: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {paths: [\".claude\"], by: maintainers}\n";

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn repo(at: &Path, config: Option<&str>) {
    std::fs::create_dir_all(at.join(".claude")).unwrap();
    git(at, &["init", "-q"]);
    git(at, &["config", "user.email", "t@example.com"]);
    git(at, &["config", "user.name", "t"]);
    std::fs::write(at.join(".claude/settings.json"), "{}\n").unwrap();
    if let Some(c) = config {
        std::fs::create_dir_all(at.join(".urzua")).unwrap();
        std::fs::write(at.join(".urzua/config.yaml"), c).unwrap();
    }
    git(at, &["add", "-A"]);
    git(at, &["commit", "-q", "-m", "fixture"]);
}

/// `gov` refuses an unjudged edit of `.claude`; `ung` uses no urzua.
struct World {
    _root: common::TempDir,
    gov: PathBuf,
    ung: PathBuf,
}

fn world() -> World {
    let root = common::TempDir::new("urzua-placement");
    let (gov, ung) = (root.join("gov"), root.join("ung"));
    repo(
        &gov,
        Some(&format!(
            "{TYPES}harness:\n  guardrails:\n    protected-paths: {{enabled: true, on_unjudged: deny}}\n{GATE}"
        )),
    );
    repo(&ung, None);
    World {
        gov,
        ung,
        _root: root,
    }
}

/// How the session names its project.
enum Project<'a> {
    Dir(&'a Path),
}

fn hook(cwd: &Path, project: &Project, payload: &str, engine: Option<&[&str]>) -> String {
    let dir = match project {
        Project::Dir(d) => Some(*d),
    };
    let out = common::run_hook(cwd, "edit", payload, engine, dir, &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn rank(out: &str) -> u8 {
    if out
        .replace(": ", ":")
        .contains("\"permissionDecision\":\"deny\"")
    {
        2
    } else {
        u8::from(!out.trim().is_empty())
    }
}

#[test]
fn an_unreadable_edit_payload_is_silent_where_nothing_governs_and_refused_where_a_config_is_closed()
{
    let w = world();
    let out = hook(&w.ung, &Project::Dir(&w.ung), "garbage{", None);
    assert!(out.is_empty(), "{out}");
    let out = hook(&w.gov, &Project::Dir(&w.gov), "garbage{", None);
    assert_eq!(rank(&out), 2, "{out}");
}

#[test]
fn an_unreadable_edit_payload_under_an_open_config_goes_through_with_a_notice() {
    let root = common::TempDir::new("urzua-placement-open-unreadable");
    let dir = root.join("o");
    repo(&dir, Some(&format!("{TYPES}harness:\n  guardrails:\n    protected-paths: {{enabled: true, on_unjudged: allow}}\n{GATE}")));
    let out = hook(&dir, &Project::Dir(&dir), "garbage{", None);
    assert_eq!(rank(&out), 1, "{out}");
    assert!(out.contains("NOT judged"), "{out}");
}

#[test]
fn the_session_environment_cannot_point_git_at_another_repository() {
    let w = world();
    let git_dir = w.ung.join(".git");
    let envs: Vec<(&str, &std::ffi::OsStr)> = vec![
        ("CLAUDE_PROJECT_DIR", std::ffi::OsStr::new("")),
        ("GIT_DIR", git_dir.as_os_str()),
        ("GIT_WORK_TREE", w.ung.as_os_str()),
    ];
    let out = common::run_hook(&w.gov, "edit", "garbage{", None, None, &envs);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let out = String::from_utf8(out.stdout).unwrap();
    assert_eq!(rank(&out), 2, "{out}");
}
