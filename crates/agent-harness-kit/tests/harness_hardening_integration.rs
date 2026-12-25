//! Harness hardening: a Bash edit of a protected
//! path is reported, a commit made inside the same command is reported, an
//! adapter failure fails closed where the configuration says deny, an edit
//! from a cwd outside the repository is still judged, paths match case
//! insensitively, an edit through a symlink is judged as its target, and
//! `export`/`import` name their format. Real git repositories, the real
//! binary and its hook command. Needs `git`, `sh`, and `python3`, which runs the
//! stand-in engines that log each request.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const TYPES: &str = "schema_version: 2\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [Alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\", \".urzua/config.yaml\"], by: maintainers}\n";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n";
const ACCEPTED: &str = "---\nStatus: Accepted\n---\n# ADR-1: T\n\nprose\n";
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
    format!("{TYPES}{}{AUTHORITY}", harness(extra))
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
    let dir = common::TempDir::new(&format!("urzua-hardening-{name}"));
    for d in ["docs/adr", ".urzua", ".claude"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@example.com"]);
    git(&dir, &["config", "user.name", "t"]);
    std::fs::write(dir.join(".gitignore"), ".urzua/cache/\n").unwrap();
    std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
    std::fs::write(dir.join(".claude/settings.json"), "{}\n").unwrap();
    std::fs::write(dir.join(PATH_1), PROPOSED).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "fixture"]);
    dir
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

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out:?}"))
}

fn urzua() -> Command {
    common::urzua()
}

/// The editor hook run the way the settings command runs it, with `engine` as
/// the engine (`urzua harness run edit`, or a stand-in).
fn translate(dir: &Path, payload: &str, engine: &[&str]) -> serde_json::Value {
    translate_home(dir, payload, engine, None)
}

/// [`translate`] with `HOME` set to `home`, for a path that starts with `~`.
fn translate_home(
    dir: &Path,
    payload: &str,
    engine: &[&str],
    home: Option<&Path>,
) -> serde_json::Value {
    let envs: Vec<(&str, &std::ffi::OsStr)> =
        home.map(|h| ("HOME", h.as_os_str())).into_iter().collect();
    let out = common::run_hook(
        dir,
        "edit",
        payload,
        common::engine_or_own(engine),
        None,
        &envs,
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // An allowed call prints nothing.
    if out.stdout.is_empty() {
        return serde_json::Value::Null;
    }
    json(&out)
}

fn decision(v: &serde_json::Value) -> Option<&str> {
    v["hookSpecificOutput"]["permissionDecision"].as_str()
}

const ENGINE: [&str; 4] = ["urzua", "harness", "run", "edit"];

#[test]
fn an_unreadable_payload_is_refused_when_acceptance_or_protected_paths_deny_unjudged() {
    let dir = fixture("closed-payload", &config(""));
    let v = translate(&dir, "garbage{", &ENGINE);
    assert_eq!(decision(&v), Some("deny"), "{v}");
    assert!(
        v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("names no file"),
        "{v}"
    );
}

#[test]
fn an_unreadable_payload_is_decided_from_the_session_and_an_open_configuration_lets_it_through() {
    let dir = fixture("open-payload", &config(", on_unjudged: allow"));
    let v = translate(&dir, "garbage{", &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judged"),
        "{v}"
    );
    // No gate on at all: the same.
    let off = format!("{TYPES}harness:\n  guardrails:\n    editor-hook: {{enabled: true}}\n    session-start: {{enabled: true}}\n");
    let dir = fixture("off-payload", &off);
    let v = translate(&dir, "garbage{", &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn an_unreadable_payload_is_let_through_with_a_report_when_protected_paths_sets_no_on_unjudged() {
    let only = format!("{TYPES}harness:\n  guardrails:\n    protected-paths: {{enabled: true}}\n    editor-hook: {{enabled: true}}\n{AUTHORITY}");
    let dir = fixture("unset-payload", &only);
    let v = translate(&dir, "garbage[", &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judged"),
        "{v}"
    );
}

/// An `Edit` whose `old_string` is not in `file`, from `dir`.
fn unplaceable(dir: &Path, file: &str) -> String {
    serde_json::json!({
        "tool_name": "Edit", "cwd": dir.to_string_lossy(),
        "tool_input": {"file_path": dir.join(file).to_string_lossy(), "old_string": "absent text", "new_string": "x"},
    })
    .to_string()
}

#[test]
fn an_edit_the_translator_cannot_place_is_refused_on_a_gated_record_or_protected_path_when_the_configuration_denies(
) {
    let dir = fixture("closed-place", &config(""));
    // A gated record, a protected path and the configuration itself: refused.
    for file in [PATH_1, ".claude/settings.json", ".urzua/config.yaml"] {
        let v = translate(&dir, &unplaceable(&dir, file), &ENGINE);
        assert_eq!(decision(&v), Some("deny"), "{file}: {v}");
    }
    // Case-variant spellings and a path through a symlink are the same files.
    std::os::unix::fs::symlink("../.claude", dir.join("docs/cl")).unwrap();
    for file in [
        "Docs/ADR/ADR-1-a.md",
        ".CLAUDE/settings.json",
        "docs/cl/settings.json",
    ] {
        let v = translate(&dir, &unplaceable(&dir, file), &ENGINE);
        assert_eq!(decision(&v), Some("deny"), "{file}: {v}");
    }
    let dir = fixture("open-place", &config(", on_unjudged: allow"));
    let v = translate(&dir, &unplaceable(&dir, PATH_1), &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
}

#[test]
fn an_edit_the_translator_cannot_place_is_allowed_with_a_notice_on_any_other_file() {
    let dir = fixture("ungated-place", &config(""));
    std::fs::write(dir.join("notes.txt"), "hello\n").unwrap();
    // An existing ungated file, one that does not exist, and a record directory
    // no gate names: the edit tool's own failure handles an absent old_string.
    for file in ["notes.txt", "missing/nothing.txt", "README.md"] {
        let v = translate(&dir, &unplaceable(&dir, file), &ENGINE);
        assert_eq!(decision(&v), None, "{file}: {v}");
        assert!(
            v["systemMessage"].as_str().unwrap().contains("NOT judge"),
            "{file}: {v}"
        );
    }
    // An unreadable payload names no file, so it is still refused.
    let v = translate(&dir, "garbage{", &ENGINE);
    assert_eq!(decision(&v), Some("deny"), "{v}");
}

// ============================================================ third pass
// The gaps #378 left: NotebookEdit and file-writing MCP tools, a gitignored
// protected file written by shell, Unicode case, and hardlinks.

fn notebook_payload(dir: &Path, file: &str) -> String {
    serde_json::json!({
        "tool_name": "NotebookEdit", "cwd": dir.to_string_lossy(),
        "tool_input": {
            "notebook_path": dir.join(file).to_string_lossy(),
            "cell_id": "c1", "new_source": "print('edited')", "edit_mode": "replace",
        },
    })
    .to_string()
}

#[test]
fn a_notebook_edit_that_cannot_be_placed_is_refused_only_on_a_protected_path() {
    let dir = fixture("notebook-unplaced", &config(""));
    // The notebook does not exist, so the edit cannot be applied to it.
    let v = translate(&dir, &notebook_payload(&dir, ".claude/none.ipynb"), &ENGINE);
    assert_eq!(decision(&v), Some("deny"), "{v}");
    let v = translate(&dir, &notebook_payload(&dir, "none.ipynb"), &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
}

fn mcp(dir: &Path, tool: &str, input: serde_json::Value) -> String {
    serde_json::json!({"tool_name": tool, "cwd": dir.to_string_lossy(), "tool_input": input})
        .to_string()
}

#[test]
fn an_mcp_write_it_cannot_judge_applies_on_unjudged_only_to_a_gated_or_protected_target() {
    let dir = fixture("mcp-unjudged", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    let edit = |f: &str| {
        mcp(
            &dir,
            "mcp__fs__edit_file",
            serde_json::json!({"path": abs(f), "edits": [{"oldText": "a", "newText": "b"}]}),
        )
    };
    // Edit-shaped input, or a move/delete by name, cannot be turned into the
    // file's text: refused on a protected path or a gated record only.
    for f in [".claude/settings.json", PATH_1, ".CLAUDE/settings.json"] {
        let v = translate(&dir, &edit(f), &ENGINE);
        assert_eq!(decision(&v), Some("deny"), "{f}: {v}");
    }
    let v = translate(&dir, &edit("notes.txt"), &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__fs__delete_file",
            serde_json::json!({"path": abs(".claude/settings.json")}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), Some("deny"), "{v}");
    // Reads and tools with no file in them are not edits and say nothing.
    for (tool, input) in [
        (
            "mcp__fs__read_file",
            serde_json::json!({"path": abs(".claude/settings.json")}),
        ),
        (
            "mcp__github__create_issue",
            serde_json::json!({"title": "t", "body": "b"}),
        ),
    ] {
        let out = common::run_hook(&dir, "edit", &mcp(&dir, tool, input), None, None, &[]);
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stdout.is_empty(), "{tool}: {out:?}");
    }
    // With on_unjudged: allow the unjudged protected target is allowed, loudly.
    let dir = fixture("mcp-unjudged-open", &config(", on_unjudged: allow"));
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__fs__edit_file",
            serde_json::json!({"path": dir.join(".claude/settings.json").to_string_lossy(), "edits": [{}]}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    assert!(v["systemMessage"].as_str().unwrap().contains("NOT judge"));
}

const PROTECTED: &str = ".claude/settings.json";

fn denied_mcp(dir: &Path, tool: &str, input: serde_json::Value) -> serde_json::Value {
    let v = translate(dir, &mcp(dir, tool, input), &ENGINE);
    assert_eq!(decision(&v), Some("deny"), "{tool}: {v}");
    v
}

#[test]
fn a_path_under_a_non_path_key_is_read_however_many_other_strings_the_call_carries() {
    let dir = fixture("mcp-many-strings", &config(""));
    let abs = dir.join(PROTECTED).to_string_lossy().to_string();
    for junk in [0usize, 70, 300] {
        let mut input = serde_json::Map::new();
        for i in 0..junk {
            input.insert(format!("junk{i}"), format!("value {i}").into());
        }
        input.insert("location".into(), abs.clone().into());
        input.insert("content".into(), "x".into());
        denied_mcp(&dir, "mcp__x__save_note", input.into());
    }
    // A long list of tags before it is not a way past the scan either.
    let tags: Vec<String> = (0..200).map(|i| format!("tag {i}")).collect();
    denied_mcp(
        &dir,
        "mcp__x__save_note",
        serde_json::json!({"tags": tags, "location": abs, "content": "x"}),
    );
}

#[test]
fn a_call_with_more_strings_than_the_translator_reads_is_unjudged_and_refused_under_deny() {
    let dir = fixture("mcp-too-many-strings", &config(""));
    let mut input = serde_json::Map::new();
    for i in 0..700 {
        input.insert(format!("junk{i}"), format!("value {i}").into());
    }
    input.insert("content".into(), "x".into());
    denied_mcp(&dir, "mcp__x__save_note", input.clone().into());
    // Where the configuration allows an unjudged edit, it is allowed, loudly.
    let open = fixture("mcp-too-many-strings-open", &config(", on_unjudged: allow"));
    let v = translate(
        &open,
        &mcp(&open, "mcp__x__save_note", input.into()),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
}

#[test]
fn a_path_used_as_a_dictionary_key_is_read_as_a_path() {
    let dir = fixture("mcp-dict-keys", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    denied_mcp(
        &dir,
        "mcp__x__write_files",
        serde_json::json!({"files": {abs(PROTECTED): "x"}}),
    );
    denied_mcp(
        &dir,
        "mcp__x__write_files",
        serde_json::json!({abs(PROTECTED): "x"}),
    );
    // A gated record's move to an accepting status, written as a map entry.
    denied_mcp(
        &dir,
        "mcp__x__write_files",
        serde_json::json!({"files": {abs(PATH_1): ACCEPTED}}),
    );
    denied_mcp(
        &dir,
        "mcp__x__write_files",
        serde_json::json!({"files": {abs(PROTECTED): {"mode": "0644"}}}),
    );
    // An ordinary file in a map is allowed.
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_files",
            serde_json::json!({"files": {abs("notes.txt"): "hi"}}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn a_file_uri_is_a_path_whatever_its_case_and_however_many_slashes() {
    let dir = fixture("mcp-file-uri", &config(""));
    let abs = dir.join(PROTECTED).to_string_lossy().to_string();
    for uri in [
        format!("file:{abs}"),
        format!("FILE://{abs}"),
        format!("File:///{}", abs.trim_start_matches('/')),
        format!("file://localhost{abs}"),
        format!("file://{abs}"),
    ] {
        denied_mcp(
            &dir,
            "mcp__x__write_note",
            serde_json::json!({"uri": uri, "content": "x"}),
        );
    }
    // Another scheme is not a path.
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_note",
            serde_json::json!({"uri": format!("https://example.com{abs}"), "content": "x"}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn a_call_with_more_record_writes_than_the_limit_is_unjudged_and_refused_under_deny() {
    let dir = fixture("mcp-record-cap", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    let items: Vec<serde_json::Value> = (2..12)
        .map(|n| serde_json::json!({"path": abs(&format!("docs/adr/ADR-{n}.md")), "content": PROPOSED}))
        .collect();
    let input = serde_json::json!({"files": items});
    let v = denied_mcp(&dir, "mcp__x__write_files", input.clone());
    let reason = v["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("more than the 8"), "{reason}");
    // Eight are judged.
    let eight = serde_json::json!({"files": &items[..8]});
    let v = translate(&dir, &mcp(&dir, "mcp__x__write_files", eight), &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
    // With on_unjudged: allow the large call is allowed, loudly.
    let open = fixture("mcp-record-cap-open", &config(", on_unjudged: allow"));
    let abs = |f: &str| open.join(f).to_string_lossy().to_string();
    let items: Vec<serde_json::Value> = (2..12)
        .map(|n| serde_json::json!({"path": abs(&format!("docs/adr/ADR-{n}.md")), "content": PROPOSED}))
        .collect();
    let v = translate(
        &open,
        &mcp(
            &open,
            "mcp__x__write_files",
            serde_json::json!({"files": items}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
}

fn many_files(dir: &Path, count: usize, protected_at: usize) -> serde_json::Value {
    let items: Vec<serde_json::Value> = (0..count)
        .map(|n| {
            let file = if n == protected_at {
                PROTECTED.to_string()
            } else {
                format!("notes/n{n}.txt")
            };
            serde_json::json!({"path": dir.join(file).to_string_lossy(), "content": "x"})
        })
        .collect();
    serde_json::json!({"files": items})
}

#[test]
fn files_beyond_the_cap_are_unjudged_and_refused_under_deny_allowed_loudly_otherwise() {
    let dir = fixture("mcp-item-cap", &config(""));
    // 513 files with the protected one as the last: it is beyond what is read,
    // so the call is an edit that was not judged, and the protected path
    // it names makes the guardrail refuse it.
    let v = translate(
        &dir,
        &mcp(&dir, "mcp__x__write_files", many_files(&dir, 513, 512)),
        &ENGINE,
    );
    assert_eq!(decision(&v), Some("deny"), "{v}");
    let reason = v["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("NOT judge"), "{reason}");
    // The 512 that are read are judged in full, and none is protected.
    let v = translate(
        &dir,
        &mcp(&dir, "mcp__x__write_files", many_files(&dir, 512, 9999)),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    assert!(v.is_null(), "{v}");
    // Where unjudged edits are allowed, the overflow is allowed with a notice.
    let open = fixture("mcp-item-cap-open", &config(", on_unjudged: allow"));
    let v = translate(
        &open,
        &mcp(&open, "mcp__x__write_files", many_files(&open, 513, 512)),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    assert!(
        v["systemMessage"].as_str().unwrap().contains("NOT judge"),
        "{v}"
    );
}

#[test]
fn a_gated_status_among_many_files_is_judged_with_its_own_content() {
    let dir = fixture("mcp-batch-contents", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    // Another file's content must not stand in for the record's.
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_files",
            serde_json::json!({"files": [
                {"path": abs("notes.txt"), "content": "hi"},
                {"path": abs(PATH_1), "content": ACCEPTED},
            ]}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), Some("deny"), "{v}");
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_files",
            serde_json::json!({"files": [
                {"path": abs("notes.txt"), "content": ACCEPTED},
                {"path": abs(PATH_1), "content": PROPOSED},
            ]}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn an_unjudged_notice_names_urzua_once() {
    let dir = fixture("mcp-notice-once", &config(", on_unjudged: allow"));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__fs__edit_file",
            serde_json::json!({"path": abs("notes.txt"), "edits": [{"oldText": "a", "newText": "b"}]}),
        ),
        &ENGINE,
    );
    let message = v["systemMessage"].as_str().unwrap();
    assert_eq!(
        message.matches("urzua did NOT judge").count(),
        1,
        "{message}"
    );
    assert!(!message.contains("(urzua harness"), "{message}");
    // Refused under deny, the reason reads once too.
    let closed = fixture("mcp-notice-once-deny", &config(""));
    let v = translate(
        &closed,
        &mcp(
            &closed,
            "mcp__fs__edit_file",
            serde_json::json!({"path": closed.join(PROTECTED).to_string_lossy(), "edits": [{"oldText": "a", "newText": "b"}]}),
        ),
        &ENGINE,
    );
    let reason = v["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert_eq!(reason.matches("urzua did NOT judge").count(), 1, "{reason}");
    assert!(!reason.contains("(urzua harness"), "{reason}");
}

// ============================================================ sixth pass

#[test]
fn an_mcp_path_starting_with_tilde_or_home_is_the_home_directory() {
    // The project sits under HOME, as a filesystem MCP server would resolve it.
    let dir = fixture("mcp-tilde", &config(""));
    let home = dir.parent().unwrap().to_path_buf();
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    for spelled in [
        format!("~/{name}/.claude/settings.json"),
        format!("$HOME/{name}/.claude/settings.json"),
        format!("${{HOME}}/{name}/.claude/./settings.json"),
        format!("~/{name}/docs/../.claude/settings.json"),
    ] {
        let payload = mcp(
            &dir,
            "mcp__fs__write_file",
            serde_json::json!({"path": spelled, "content": "{}"}),
        );
        let v = translate_home(&dir, &payload, &ENGINE, Some(&home));
        assert_eq!(decision(&v), Some("deny"), "{spelled}: {v}");
        // The same text in a list of paths.
        let payload = mcp(
            &dir,
            "mcp__fs__move_file",
            serde_json::json!({"source": "a.txt", "destination": spelled}),
        );
        let v = translate_home(&dir, &payload, &ENGINE, Some(&home));
        assert_eq!(decision(&v), Some("deny"), "move to {spelled}: {v}");
    }
    // An ordinary file under the home directory stays allowed.
    let payload = mcp(
        &dir,
        "mcp__fs__write_file",
        serde_json::json!({"path": format!("~/{name}/notes.txt"), "content": "x"}),
    );
    let v = translate_home(&dir, &payload, &ENGINE, Some(&home));
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn a_path_nested_under_a_content_key_is_judged_and_a_string_there_is_still_content() {
    let dir = fixture("mcp-nested-content", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    for key in [
        "data", "payload", "value", "body", "contents", "text", "content",
    ] {
        let as_dict = serde_json::json!({key: {"path": abs(".claude/x.json"), "content": "{}"}});
        let as_list = serde_json::json!({key: [{"path": abs(".claude/x.json"), "content": "{}"}]});
        for input in [as_dict, as_list] {
            let v = translate(&dir, &mcp(&dir, "mcp__x__save", input.clone()), &ENGINE);
            assert_eq!(decision(&v), Some("deny"), "{key}: {input}: {v}");
        }
        // A gated record's move nested the same way.
        let input = serde_json::json!({key: {"path": abs(PATH_1), "content": ACCEPTED}});
        let v = translate(&dir, &mcp(&dir, "mcp__x__save", input.clone()), &ENGINE);
        assert_eq!(decision(&v), Some("deny"), "{key}: {input}: {v}");
        // A string under the key is content, not a path to judge.
        let input = serde_json::json!({"path": abs("notes.txt"), key: abs(".claude/x.json")});
        let v = translate(&dir, &mcp(&dir, "mcp__x__save", input.clone()), &ENGINE);
        assert_eq!(decision(&v), None, "{key}: {input}: {v}");
    }
}

// `urzua mcp` and the editor hook (SPEC-26, SPEC-19): the hook reads an MCP call
// as a write by the words in its tool name, so the server's names are load-bearing.

/// The tool names `urzua mcp` advertises, read from the real server.
fn urzua_mcp_tool_names(dir: &Path) -> Vec<String> {
    let mut c = common::urzua();
    c.arg("mcp").current_dir(dir);
    let out = run_with_stdin(
        &mut c,
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n",
    );
    let reply: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn every_urzua_mcp_tool_is_left_alone_by_the_editor_hook_even_when_it_names_a_gated_path() {
    let dir = fixture("mcp-urzua-read", &config(""));
    let names = urzua_mcp_tool_names(&dir);
    assert_eq!(names.len(), 5, "{names:?}");
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    for name in names {
        let tool = format!("mcp__urzua__{name}");
        for target in [PATH_1, ".claude/settings.json"] {
            let input = serde_json::json!({"path": abs(target), "id": "ADR-1"});
            let out = common::run_hook(&dir, "edit", &mcp(&dir, &tool, input), None, None, &[]);
            assert_eq!(out.status.code(), Some(0), "{tool}: {out:?}");
            assert!(
                out.stdout.is_empty(),
                "{tool} on {target} was judged: {out:?}"
            );
        }
    }
}

#[test]
fn a_planted_write_named_urzua_mcp_tool_is_judged_as_a_write() {
    // The other half of the pair above: it shows the hook does read the name, so
    // the read-named tools passing is not the hook ignoring `mcp__urzua__*`.
    let dir = fixture("mcp-urzua-write", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    for tool in [
        "mcp__urzua__urzua_write_record",
        "mcp__urzua__urzua_fix_apply",
    ] {
        let v = translate(
            &dir,
            &mcp(
                &dir,
                tool,
                serde_json::json!({"path": abs(PATH_1), "content": ACCEPTED}),
            ),
            &ENGINE,
        );
        assert_eq!(decision(&v), Some("deny"), "{tool}: {v}");
        let v = translate(
            &dir,
            &mcp(
                &dir,
                tool,
                serde_json::json!({"path": abs(".claude/settings.json"), "content": "{}"}),
            ),
            &ENGINE,
        );
        assert_eq!(decision(&v), Some("deny"), "{tool}: {v}");
    }
}

// ================================================================ review 7
// The harness findings of an external review: a request the engine cannot
// parse, an MCP decoy content key, a working directory that cannot be entered,
// the kill switch in `status`, and the cost of judging a call with many paths.

#[test]
fn a_lone_surrogate_in_a_tool_input_is_refused_by_the_translator_where_a_gate_denies() {
    let payload = |dir: &Path| {
        format!(
            "{{\"tool_name\":\"Write\",\"cwd\":\"{}\",\"tool_input\":{{\"file_path\":\"{}\",\"content\":\"x\\udfff\"}}}}",
            dir.to_string_lossy(),
            dir.join("notes.txt").to_string_lossy()
        )
    };
    let dir = fixture("surrogate-translated", &config(""));
    let v = translate(&dir, &payload(&dir), &ENGINE);
    assert_eq!(decision(&v), Some("deny"), "{v}");
    // A payload that cannot be read is decided from the session: an open
    // configuration lets it through with a notice.
    let open = fixture("surrogate-translated-open", &config(", on_unjudged: allow"));
    let v = translate(&open, &payload(&open), &ENGINE);
    assert_eq!(decision(&v), None, "{v}");
}

#[test]
fn an_mcp_call_with_more_than_one_candidate_content_string_is_unplaceable() {
    let dir = fixture("mcp-decoy", &config(""));
    let abs = |f: &str| dir.join(f).to_string_lossy().to_string();
    // The accepted status is in the string a server may write; the one the
    // translator would judge is harmless.
    for (first, second) in [("content", "text"), ("text", "content"), ("body", "data")] {
        let mut input = serde_json::Map::new();
        input.insert("path".into(), abs(PATH_1).into());
        input.insert(first.into(), PROPOSED.into());
        input.insert(second.into(), ACCEPTED.into());
        let v = denied_mcp(&dir, "mcp__x__write_file", input.into());
        let reason = v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(reason.contains("NOT judge"), "{first}/{second}: {reason}");
    }
    // The same string twice is one candidate: judged as the whole-file write.
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_file",
            serde_json::json!({"path": abs(PATH_1), "content": ACCEPTED, "text": ACCEPTED}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), Some("deny"), "judged as the gated write: {v}");
    assert!(
        v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("refused"),
        "{v}"
    );
    // Not a gated target: allowed with a notice. Where unjudged edits are
    // allowed, a gated one is too.
    let v = translate(
        &dir,
        &mcp(
            &dir,
            "mcp__x__write_file",
            serde_json::json!({"path": abs("notes.txt"), "content": "a", "text": "b"}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
    let open = fixture("mcp-decoy-open", &config(", on_unjudged: allow"));
    let v = translate(
        &open,
        &mcp(
            &open,
            "mcp__x__write_file",
            serde_json::json!({"path": open.join(PATH_1).to_string_lossy(), "content": PROPOSED, "text": ACCEPTED}),
        ),
        &ENGINE,
    );
    assert_eq!(decision(&v), None, "{v}");
}
