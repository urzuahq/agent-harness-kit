//! An MCP call is judged on every path it names, whatever the key, the wrapping
//! or the name of the tool.

mod common;

use std::path::Path;
use std::process::{Command, Output};

const TYPES: &str = "schema_version: 2\nrules:\n  header.required-fields: error\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    extra_dirs: [\"docs/old\"]\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\", \".github/workflows\", \".urzua/config.yaml\"], by: maintainers}\n";
const LOG: &str = "override_log: \".urzua/override-log.md\"\n";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n";
const PATH_1: &str = "docs/adr/ADR-1-a.md";

fn harness(extra: &str) -> String {
    let protected = if extra.is_empty() {
        ", on_unjudged: deny"
    } else {
        extra
    };
    format!("harness:\n  guardrails:\n    acceptance: {{enabled: true{extra}}}\n    protected-paths: {{enabled: true{protected}}}\n    post-command: {{enabled: true}}\n    editor-hook: {{enabled: true}}\n    session-start: {{enabled: true}}\n")
}

fn config(extra: &str) -> String {
    format!("{TYPES}{LOG}{}{AUTHORITY}", harness(extra))
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git should run");
    assert!(out.status.success(), "git {args:?} failed: {out:?}");
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn fixture(name: &str, config: &str) -> common::TempDir {
    let dir = common::TempDir::new(&format!("urzua-review3-{name}"));
    populate(&dir, config);
    dir
}

fn populate(dir: &Path, config: &str) {
    for d in ["docs/adr", ".urzua", ".claude", ".github/workflows"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "t@example.com"]);
    git(dir, &["config", "user.name", "t"]);
    std::fs::write(dir.join(".gitignore"), ".urzua/cache/\n").unwrap();
    std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
    std::fs::write(dir.join(".claude/settings.json"), "{}\n").unwrap();
    std::fs::write(dir.join(".github/workflows/ci.yml"), "name: ci\n").unwrap();
    std::fs::write(dir.join(PATH_1), PROPOSED).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "fixture"]);
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out:?}"))
}

fn decision(v: &serde_json::Value) -> Option<&str> {
    v["hookSpecificOutput"]["permissionDecision"].as_str()
}

fn mcp(dir: &Path, tool: &str, input: serde_json::Value) -> String {
    serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": tool, "cwd": dir.to_string_lossy(), "tool_input": input}).to_string()
}

fn translate(dir: &Path, payload: &str) -> serde_json::Value {
    translate_event(dir, "edit", payload)
}

/// What the binary hook prints for `event`: the hook output the agent harness
/// reads (`additionalContext` for the agent, `systemMessage` for the person).
fn translate_event(dir: &Path, event: &str, payload: &str) -> serde_json::Value {
    let project = (event == "session-start").then_some(dir);
    // The session-start check looks for `urzua` on PATH, so the binary under
    // test is the one it must find, whatever the machine has installed.
    let bin = common::pinned_urzua().parent().unwrap();
    let mut path = vec![common::stub_gh_dir().to_path_buf(), bin.to_path_buf()];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).unwrap();
    let out = common::run_hook(
        dir,
        event,
        payload,
        None,
        project,
        &[("PATH", path.as_os_str())],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    if out.stdout.is_empty() {
        return serde_json::Value::Null;
    }
    json(&out)
}

#[test]
fn an_mcp_call_is_judged_on_every_path_it_names_wherever_it_names_it() {
    let dir = fixture("s1", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    let uri = format!("file://{}", abs(".claude/settings.json"));
    let cases = [
        (
            "mcp__fs__remove",
            serde_json::json!({"from": abs(".claude/settings.json")}),
        ),
        (
            "mcp__fs__move_file",
            serde_json::json!({"source": abs(".claude/settings.json"), "destination": abs("moved.json")}),
        ),
        (
            "mcp__fs__move_file",
            serde_json::json!({"source": abs("notes.txt"), "destination": abs(".claude/settings.json")}),
        ),
        (
            "mcp__fs__write_files",
            serde_json::json!({"files": [{"path": abs("ok.txt"), "content": "a"}, {"path": abs(".claude/settings.json"), "content": "{}"}]}),
        ),
        (
            "mcp__fs__write_file",
            serde_json::json!({"target": {"path": abs(".claude/settings.json")}, "content": "{}"}),
        ),
        (
            "mcp__fs__write_file",
            serde_json::json!({"uri": uri, "content": "{}"}),
        ),
        (
            "mcp__fs__batch",
            serde_json::json!({"operations": [{"op": "rm", "paths": [abs(".claude/settings.json")]}]}),
        ),
        (
            "mcp__x__do",
            serde_json::json!({"a": {"b": {"c": [abs(PATH_1)]}}}),
        ),
    ];
    for (tool, input) in cases {
        let v = translate(&dir, &mcp(&dir, tool, input.clone()));
        assert_eq!(decision(&v), Some("deny"), "{tool} {input}: {v}");
    }
    // Reads, calls that name no governed file, and a write elsewhere say nothing.
    let silent = [
        (
            "mcp__fs__read_file",
            serde_json::json!({"path": abs(".claude/settings.json")}),
        ),
        (
            "mcp__fs__list_directory",
            serde_json::json!({"from": abs(".claude")}),
        ),
        (
            "mcp__fs__move_file",
            serde_json::json!({"source": abs("a.txt"), "destination": abs("b.txt")}),
        ),
        (
            "mcp__github__create_issue",
            serde_json::json!({"title": "t", "body": "b", "labels": ["x"]}),
        ),
        (
            "mcp__fs__write_files",
            serde_json::json!({"files": [{"path": abs("ok.txt"), "content": "a"}]}),
        ),
    ];
    for (tool, input) in silent {
        let v = translate(&dir, &mcp(&dir, tool, input.clone()));
        if tool == "mcp__fs__move_file" {
            // An unjudgeable move is stated, not refused.
            assert_eq!(decision(&v), None, "{tool}: {v}");
        } else {
            assert!(v.is_null(), "{tool} {input}: {v}");
        }
    }
    // A call nested deeper than the translator reads is an edit that was not
    // judged: refused under on_unjudged: deny.
    let mut deep = serde_json::json!({"path": abs("ok.txt"), "content": "x"});
    for _ in 0..40 {
        deep = serde_json::json!({"wrap": deep});
    }
    let v = translate(&dir, &mcp(&dir, "mcp__fs__write_file", deep.clone()));
    assert_eq!(decision(&v), Some("deny"), "{v}");
    let open = fixture("s1-open", &config(", on_unjudged: allow"));
    let v = translate(&open, &mcp(&open, "mcp__fs__write_file", deep));
    assert_eq!(decision(&v), None, "{v}");
}

fn denies(dir: &Path, tool: &str, input: serde_json::Value) -> bool {
    decision(&translate(dir, &mcp(dir, tool, input))) == Some("deny")
}

#[test]
fn a_tool_named_for_reading_is_still_judged_when_the_call_names_an_output_or_carries_content() {
    let dir = fixture("s2", &config(""));
    let p = dir
        .join(".claude/settings.json")
        .to_string_lossy()
        .to_string();
    for (tool, input) in [
        (
            "mcp__x__fetch",
            serde_json::json!({"url": "https://example.com/a", "output_path": p}),
        ),
        (
            "mcp__x__get_file",
            serde_json::json!({"id": "1", "save_to": p}),
        ),
        (
            "mcp__x__query",
            serde_json::json!({"sql": "select 1", "outfile": p}),
        ),
        (
            "mcp__x__get",
            serde_json::json!({"path": p, "content": "{}\n"}),
        ),
        (
            "mcp__x__log",
            serde_json::json!({"path": p, "content": "{}\n"}),
        ),
        (
            "mcp__x__check_in",
            serde_json::json!({"path": p, "content": "{}\n"}),
        ),
    ] {
        assert!(denies(&dir, tool, input.clone()), "{tool}: {input}");
    }
    // Plain reads stay quiet.
    for (tool, input) in [
        ("mcp__x__get_file", serde_json::json!({"path": p})),
        (
            "mcp__x__fetch",
            serde_json::json!({"url": "https://example.com/a"}),
        ),
        ("mcp__x__info", serde_json::json!({"path": p, "limit": 3})),
    ] {
        assert!(
            translate(&dir, &mcp(&dir, tool, input.clone())).is_null(),
            "{tool}: {input}"
        );
    }
}

#[test]
fn an_mcp_path_is_read_after_trimming_and_normalising_whatever_the_wrapping() {
    let dir = fixture("s3", &config(""));
    let p = dir
        .join(".claude/settings.json")
        .to_string_lossy()
        .to_string();
    let long = format!("{}{}", "/.".repeat(2100), p);
    assert!(long.len() > 4096);
    for (label, path) in [
        ("trailing newline", format!("{p}\n")),
        ("leading space", format!(" {p}")),
        ("trailing space and tab", format!("{p} \t")),
        ("nul", format!("{p}\0ignored")),
        ("over-long, collapses", long),
        (
            "dot segments",
            format!("{}/docs/../.claude/./settings.json", dir.to_string_lossy()),
        ),
    ] {
        assert!(
            denies(
                &dir,
                "mcp__x__write_file",
                serde_json::json!({"path": path, "content": "{}\n"})
            ),
            "{label}"
        );
    }
    // An ordinary file with the same wrapping is not refused.
    let ok = dir.join("notes.txt").to_string_lossy().to_string();
    assert!(!denies(
        &dir,
        "mcp__x__write_file",
        serde_json::json!({"path": format!(" {ok}\n"), "content": "x\n"})
    ));
}

#[test]
fn a_read_named_mcp_tool_with_body_data_payload_or_value_is_judged_as_a_write() {
    let dir = fixture("s2-keys", &config(""));
    let p = dir
        .join(".claude/settings.json")
        .to_string_lossy()
        .to_string();
    for key in ["body", "data", "payload", "value"] {
        assert!(
            denies(
                &dir,
                "mcp__x__get",
                serde_json::json!({"path": p, key: "{}\n"})
            ),
            "{key}"
        );
    }
}
