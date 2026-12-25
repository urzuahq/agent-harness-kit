//! Each route an edit takes through the kit, and what the agent reads. Real git
//! repositories, a released urzua, and small shell scripts named `urzua` for
//! the cases a release cannot show: one too old, one that never answers.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

const TYPES: &str = "schema_version: 2\nrules: {header.required-fields: error, status.undeclared-value: error}\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\"], by: maintainers}\n";
const ADR: &str = "docs/adr/ADR-1-a.md";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n\n> **Revision log**\n>\n> | Date | Change | Class |\n> |---|---|---|\n> | 2026-11-01 | Filed. | **structural** |\n";

fn accepted() -> String {
    PROPOSED.replace("Status: Proposed", "Status: Accepted")
}

fn config(acceptance: &str, more: &str) -> String {
    format!("{TYPES}harness:\n{more}  guardrails:\n    acceptance: {{enabled: true{acceptance}}}\n    protected-paths: {{enabled: true}}\n    editor-hook: {{enabled: true}}\n{AUTHORITY}")
}

/// A committed repository, with a log file and a `bin` directory beside it.
struct Repo {
    root: common::TempDir,
}

impl Repo {
    fn new(config: &str) -> Repo {
        let repo = Repo {
            root: common::TempDir::new("urzua-kit-edit"),
        };
        let dir = repo.dir();
        for d in ["docs/adr", ".urzua", ".claude"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::create_dir(repo.root.join("bin")).unwrap();
        std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
        std::fs::write(dir.join(ADR), PROPOSED).unwrap();
        std::fs::write(dir.join("notes.txt"), "one\n").unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "alice"],
            &["add", "-A"],
            &["commit", "-q", "-m", "fixture"],
        ] {
            let done = Command::new("git").args(args).current_dir(&dir).status();
            assert!(done.unwrap().success(), "git {args:?}");
        }
        repo
    }

    fn plain() -> Repo {
        Repo::new(&config("", ""))
    }

    fn dir(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// An executable `bin/<name>`, for the front of `PATH`.
    fn script(&self, name: &str, body: &str) {
        let file = self.root.join("bin").join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn call(&self, tool: &str, input: Value) -> Value {
        json!({
            "tool_name": tool, "tool_input": input, "cwd": self.dir(),
            "permission_mode": "default", "session_id": "s1", "tool_use_id": "toolu_1",
        })
    }

    fn write(&self, file: &str, content: &str) -> Value {
        self.call(
            "Write",
            json!({"file_path": self.dir().join(file), "content": content}),
        )
    }

    fn command(&self, mut c: Command) -> Command {
        let path = c
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v.map(ToOwned::to_owned))
            .unwrap();
        let dirs = std::iter::once(self.root.join("bin")).chain(std::env::split_paths(&path));
        c.env("PATH", std::env::join_paths(dirs).unwrap())
            .env("CLAUDE_PROJECT_DIR", self.dir())
            .current_dir(self.dir());
        c
    }

    fn kit(&self, args: &[&str]) -> Command {
        let mut c = self.command(common::kit());
        c.args(["hook", "claude-code", "edit"]).args(args);
        c.env("AGENT_HARNESS_KIT_LOG", self.root.join("log"));
        c
    }

    /// The kit's answer and the one line it logged.
    fn hook(&self, payload: &Value) -> (String, Value) {
        self.hook_as(self.kit(&[]), payload.to_string().as_bytes())
    }

    fn hook_as(&self, mut c: Command, payload: &[u8]) -> (String, Value) {
        let log = self.root.join("log");
        let _ = std::fs::remove_file(&log);
        let out = answered(common::with_stdin(&mut c, payload));
        let lines = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(lines.lines().count(), 1, "{lines}");
        (out, serde_json::from_str(&lines).unwrap())
    }

    /// urzua's own answer to the same payload, taken without the call's id.
    fn own_hook(&self, payload: &Value) -> String {
        let mut payload = payload.clone();
        payload.as_object_mut().unwrap().remove("tool_use_id");
        let mut c = self.command(common::urzua());
        c.args(["harness", "hook", "claude-code", "edit"]);
        let out = common::with_stdin(&mut c, payload.to_string().as_bytes());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

/// The kit's stdout: it exits 0 and says nothing on stderr.
fn answered(out: Output) -> String {
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn refusal(stdout: &str) -> String {
    let v: Value = serde_json::from_str(stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny", "{v}");
    let reason = &v["hookSpecificOutput"]["permissionDecisionReason"];
    reason.as_str().unwrap().to_string()
}

#[test]
fn an_allowed_edit_is_judged_and_answered_as_urzuas_own_hook_answers_it() {
    let repo = Repo::plain();
    let edits = [
        repo.write("notes.txt", "two\n"),
        repo.write(ADR, &PROPOSED.replace("prose", "more prose")),
        repo.call("Edit", json!({"file_path": repo.dir().join(ADR), "old_string": "prose", "new_string": "words"})),
        repo.call("MultiEdit", json!({"file_path": repo.dir().join("notes.txt"), "edits": [{"old_string": "one", "new_string": "two"}, {"old_string": "two", "new_string": "three"}]})),
        repo.call("mcp__fs__write_file", json!({"path": repo.dir().join(ADR), "content": PROPOSED})),
    ];
    for payload in edits {
        let (out, line) = repo.hook(&payload);
        assert_eq!(line["route"], "judge", "{line}");
        assert_eq!(line["decision"], "allow", "{line}");
        assert_eq!(out, repo.own_hook(&payload), "{payload}");
        let on_a_record = payload.to_string().contains(ADR);
        assert_eq!(line["record"], on_a_record, "{line}");
    }
}

#[test]
fn a_refusal_is_one_sentence_of_reason_and_one_of_what_to_do() {
    let repo = Repo::plain();
    let blank = PROPOSED.replace("Status: Proposed\n", "");
    let mut from_subagent = repo.write(ADR, &accepted());
    from_subagent["agent_id"] = json!("a1");
    for (payload, wanted) in [
        (
            repo.write(".claude/settings.json", "{}\n"),
            "urzua refused this edit: .claude/settings.json is a protected path. Leave it as it is and ask a person to make this change outside this session.",
        ),
        (
            repo.write(ADR, &accepted()),
            "urzua refused this edit: only a person in the group 'maintainers' may make this status change in docs/adr/ADR-1-a.md. Leave the status as it is and ask a person in the group 'maintainers' to change it outside this session.",
        ),
        (
            from_subagent,
            "urzua refused this edit: only a person in the group 'maintainers' may make this status change in docs/adr/ADR-1-a.md. Leave the status as it is and ask a person in the group 'maintainers' to change it outside this session.",
        ),
        (
            repo.write(ADR, &blank),
            "urzua refused this edit to docs/adr/ADR-1-a.md: ",
        ),
    ] {
        let (out, line) = repo.hook(&payload);
        assert_eq!((&line["route"], &line["verdict"]), (&json!("judge"), &json!("block")), "{line}");
        let text = refusal(&out);
        assert!(text.starts_with(wanted), "{text}");
        assert!(!text.contains('\n'), "{text}");
        assert_eq!(refusal(&repo.own_hook(&payload)), line["detail"], "the log keeps urzua's text");
    }
}

#[test]
fn an_ask_puts_the_receipted_file_to_the_person_exactly_as_urzuas_own_hook_does() {
    let repo = Repo::new(&config(", in_session: ask", ""));
    repo.script("gh", "echo alice");
    let edits = [
        repo.write(ADR, &accepted()),
        repo.call("Edit", json!({"file_path": repo.dir().join(ADR), "old_string": "Status: Proposed", "new_string": "Status: Accepted"})),
    ];
    for payload in edits {
        let (out, line) = repo.hook(&payload);
        assert_eq!(
            (&line["route"], &line["decision"]),
            (&json!("judge"), &json!("ask")),
            "{line} {out}"
        );
        assert_eq!(out, repo.own_hook(&payload));
        let v: Value = serde_json::from_str(&out).unwrap();
        let input = &v["hookSpecificOutput"]["updatedInput"];
        let written = input["content"].as_str().or(input["new_string"].as_str());
        assert!(
            written.unwrap().contains("approved in this agent session")
                || written.unwrap().contains("as the host session reported"),
            "{input}"
        );
    }
    let mut from_subagent = repo.write(ADR, &accepted());
    from_subagent["agent_id"] = json!("a1");
    let (out, line) = repo.hook(&from_subagent);
    assert_eq!(line["route"], "judge", "{line}");
    assert!(
        refusal(&out).ends_with(
            "Hand back to the main session and make the edit there, where the person can be asked."
        ),
        "{out}"
    );
}

#[test]
fn what_judge_cannot_answer_is_relayed_byte_for_byte() {
    let repo = Repo::plain();
    let outside = repo.root.join("elsewhere.txt");
    let mut elsewhere = repo.write("notes.txt", "two\n");
    elsewhere["tool_input"]["file_path"] = json!(outside);
    let mut dotted = repo.write("notes.txt", "two\n");
    dotted["tool_input"]["file_path"] = json!(repo.dir().join("docs/../.claude/x.json"));
    let mut moved = repo.write("notes.txt", "two\n");
    moved["cwd"] = json!(repo.root.path());
    for (payload, why) in [
        (repo.call("Edit", json!({"file_path": repo.dir().join("notes.txt"), "old_string": "zzz", "new_string": "y"})), "an old_string is not in the file"),
        (repo.call("mcp__fs__edit_file", json!({"path": repo.dir().join(".claude/settings.json"), "content": "x"})), "not one whole-file write"),
        (repo.call("mcp__fs__write_files", json!({"files": [{"path": repo.dir().join("a"), "content": "x"}, {"path": repo.dir().join("b"), "content": "x"}]})), "not one whole-file write"),
        (elsewhere, "not written plainly inside"),
        (dotted, "not written plainly inside"),
        (moved, "not in one governed repository"),
    ] {
        let (out, line) = repo.hook(&payload);
        assert_eq!(line["route"], "urzua-harness", "{line}");
        assert!(line["why"].as_str().unwrap().contains(why), "{line}");
        assert_eq!(out, repo.own_hook(&payload), "{payload}");
    }
    let (out, line) = repo.hook_as(repo.kit(&[]), b"garbage{");
    assert_eq!(line["why"], "the payload is unreadable");
    assert!(refusal(&out).contains("names no file"), "{out}");
}

#[test]
fn a_configuration_judge_cannot_serve_is_relayed() {
    let judged = TYPES.to_string() + "harness:\n  guardrails:\n    protected-paths: {enabled: true, judge: {command: [\"true\"]}}\n" + AUTHORITY;
    for (config, why) in [
        (judged, "a protected-paths judge is configured"),
        (
            "record_types: [\n".to_string(),
            "the configuration cannot be read",
        ),
        (
            "schema_version: 2\nrecord_types: 3\n".to_string(),
            "urzua judge did not judge it",
        ),
    ] {
        let repo = Repo::new(&config);
        let payload = repo.write(".claude/settings.json", "{}\n");
        let (out, line) = repo.hook(&payload);
        assert_eq!(
            (&line["route"], &line["why"]),
            (&json!("urzua-harness"), &json!(why)),
            "{line}"
        );
        assert_eq!(out, repo.own_hook(&payload));
    }
}

#[test]
fn an_override_is_urzuas_to_take_and_is_logged_once() {
    let repo = Repo::new(&(config("", "") + "override_log: .urzua/override-log.md\n"));
    let mut c = repo.kit(&[]);
    c.env("URZUA_HOOK_OVERRIDE", "alice")
        .env("URZUA_HOOK_REASON", "a test of the route");
    let payload = repo.write(ADR, &PROPOSED.replace("Status: Proposed\n", ""));
    let (_, line) = repo.hook_as(c, payload.to_string().as_bytes());
    assert_eq!(
        (&line["route"], &line["why"]),
        (&json!("urzua-harness"), &json!("an override is set")),
        "{line}"
    );
    let log = std::fs::read_to_string(repo.dir().join(".urzua/override-log.md")).unwrap();
    assert_eq!(log.matches("a test of the route").count(), 1, "{log}");
}

#[test]
fn the_question_route_stays_with_urzuas_own_hook() {
    let repo = Repo::new(&config(", in_session: ask", ""));
    repo.script("gh", "echo alice");
    let mut payload = repo.write(ADR, &accepted());
    payload["permission_mode"] = json!("acceptEdits");
    let (out, line) = repo.hook(&payload);
    assert_eq!(
        (&line["route"], &line["why"]),
        (
            &json!("urzua-harness"),
            &json!("the person is asked through the question tool")
        ),
        "{line}"
    );
    assert!(refusal(&out).contains("AskUserQuestion"), "{out}");
}

#[test]
fn an_urzua_without_judge_is_refused_by_name_and_only_where_a_configuration_governs() {
    let repo = Repo::plain();
    repo.script("urzua", "case \"$1\" in --version) echo 'urzua 0.4.14';; *) echo '{\"status\":\"not-run\"}'; exit 2;; esac");
    let (out, line) = repo.hook(&repo.write("notes.txt", "two\n"));
    assert_eq!(line["route"], "kit", "{line}");
    let found = repo.root.join("bin/urzua");
    assert_eq!(
        refusal(&out),
        format!("The urzua found first on PATH, {} (version 0.4.14), cannot judge an edit for agent-harness-kit, which needs 0.4.28 or later. Ask a person to update it or put a newer urzua first on PATH.", found.display())
    );
    let away = common::TempDir::new("urzua-kit-ungoverned");
    let mut c = repo.kit(&[]);
    c.env("CLAUDE_PROJECT_DIR", away.path()).current_dir(&away);
    let payload = json!({"tool_name": "Write", "cwd": away.path(), "tool_input": {"file_path": away.join("x"), "content": "x"}});
    assert_eq!(repo.hook_as(c, payload.to_string().as_bytes()).0, "");
}

#[test]
fn without_urzua_the_edit_goes_ahead_with_a_not_run_report() {
    let repo = Repo::plain();
    let mut absent = repo.kit(&[]);
    absent.env("PATH", "/usr/bin:/bin");
    let broken = Repo::plain();
    broken.script("urzua", "kill -9 $$");
    for (repo, c, why) in [
        (&repo, absent, "urzua is not on PATH"),
        (&broken, broken.kit(&[]), "it was killed"),
    ] {
        let payload = repo.write(".claude/settings.json", "{}\n");
        let (out, line) = repo.hook_as(c, payload.to_string().as_bytes());
        assert_eq!(
            (&line["route"], &line["why"]),
            (&json!("kit"), &json!(why)),
            "{line}"
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v.as_object().unwrap().len(),
            1,
            "no decision, so the edit goes ahead: {v}"
        );
        let report: Value = serde_json::from_str(v["systemMessage"].as_str().unwrap()).unwrap();
        assert_eq!(
            (&report["status"], &report["error_kinds"]),
            (&json!("not-run"), &json!(["environment"]))
        );
        assert!(report["error"].as_str().unwrap().contains(why), "{report}");
    }
}

#[test]
fn an_urzua_that_does_not_answer_before_the_deadline_refuses_the_edit() {
    let repo = Repo::new(&config("", "  limits: {hook_timeout_seconds: 16}\n"));
    for hangs_at in ["describe", "judge"] {
        repo.script("urzua", &format!("[ \"$1\" = {hangs_at} ] && exec sleep 30\necho '{{\"commands\":[{{\"name\":\"judge\"}}]}}'"));
        let started = std::time::Instant::now();
        let (out, line) = repo.hook(&repo.write("notes.txt", "two\n"));
        assert!(started.elapsed().as_secs() < 10, "{hangs_at}");
        assert_eq!(line["why"], "the deadline passed", "{line}");
        assert_eq!(refusal(&out), "urzua did not answer in time, so nobody judged this edit and it is refused. Try the edit again.");
    }
}

#[test]
fn a_tool_that_writes_nothing_starts_no_urzua() {
    let repo = Repo::plain();
    repo.script(
        "urzua",
        &format!("touch {}", repo.root.join("started").display()),
    );
    for (tool, input) in [
        ("Bash", json!({"command": "ls"})),
        ("mcp__fs__read_file", json!({"path": "/a"})),
    ] {
        assert_eq!(repo.hook(&repo.call(tool, input)).0, "");
    }
    assert!(!repo.root.join("started").exists());
}

/// Every file under the repository's git directory that urzua keeps, but for
/// the scope index, a cache keyed by content.
fn traces(repo: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut dirs = vec![repo.join(".git/urzua")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.path() {
                p if p.is_dir() => dirs.push(p),
                p => found.push(p.to_string_lossy().to_string()),
            }
        }
    }
    found.retain(|p| !p.contains("scope-index-"));
    found
}

#[test]
fn a_shadow_says_nothing_leaves_nothing_and_writes_one_line_per_edit() {
    let repo = Repo::new(&config(", in_session: ask", ""));
    repo.script("gh", "echo alice");
    let file = repo.root.join("shadow");
    let shadow = |payload: &Value, over: Option<&str>| {
        let mut c = repo.kit(&["--shadow", file.to_str().unwrap()]);
        c.envs(over.map(|name| ("URZUA_HOOK_OVERRIDE", name)));
        let out = answered(common::with_stdin(&mut c, payload.to_string().as_bytes()));
        assert_eq!(out, "", "the shadow decides nothing");
        let text = std::fs::read_to_string(&file).unwrap();
        serde_json::from_str::<Value>(text.lines().last().unwrap()).unwrap()
    };
    let mut question = repo.write(ADR, &accepted());
    question["permission_mode"] = json!("acceptEdits");
    for (payload, decision, route, record) in [
        (
            repo.write("notes.txt", "two\n"),
            "allow",
            "judge",
            json!(false),
        ),
        (repo.write(ADR, PROPOSED), "allow", "judge", json!(true)),
        (repo.write(ADR, &accepted()), "ask", "judge", json!(true)),
        (repo.write(".claude/x", ""), "refuse", "judge", json!(false)),
        (question, "refuse", "urzua-harness", Value::Null),
    ] {
        let line = shadow(&payload, None);
        assert_eq!(line["kit"]["route"], route, "{line}");
        assert_eq!(
            (&line["kit"]["decision"], &line["urzua"]["decision"]),
            (&json!(decision), &json!(decision)),
            "{line}"
        );
        assert_eq!(
            (&line["equal"], &line["record"], &line["tool"]),
            (&json!(true), &record, &json!("Write")),
            "{line}"
        );
        assert!(
            line["kit"]["ms"].is_number() && line["urzua"]["ms"].is_number(),
            "{line}"
        );
        assert!(
            !line.to_string().contains("docs/adr"),
            "the path is only a hash: {line}"
        );
    }
    let line = shadow(&repo.write(ADR, PROPOSED), Some("alice"));
    assert_eq!(
        (&line["skipped"], &line["equal"]),
        (&json!("an override is set"), &Value::Null),
        "{line}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 6);
    assert_eq!(traces(&repo.dir()), Vec::<String>::new());
    assert!(!repo.dir().join(".urzua/override-log.md").exists());
    repo.own_hook(&{
        let mut p = repo.write(ADR, &accepted());
        p["permission_mode"] = json!("acceptEdits");
        p
    });
    assert!(
        !traces(&repo.dir()).is_empty(),
        "urzua's own hook does store the question"
    );
}
