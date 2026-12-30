//! The settings entry `agent-harness-kit settings claude-code` prints, run by a
//! shell as the host runs it: whatever becomes of the kit, urzua's hook then
//! answers the same edit, so the kit never lets one through unchecked.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};

const ADR: &str = "docs/adr/ADR-1-a.md";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n\n> **Revision log**\n>\n> | Date | Change | Class |\n> |---|---|---|\n> | 2026-01-01 | First. | **substantive** |\n";
const CONFIG: &str = r#"schema_version: 2
rules: {header.required-fields: error}
record_types:
  adr:
    dir: "docs/adr"
    required_fields: ["Status"]
    statuses:
      values: [Proposed, Accepted, Rejected]
harness:
  adapters: [claude-code]
  guardrails:
    acceptance: {enabled: true, in_session: ask}
    protected-paths: {enabled: true}
    editor-hook: {enabled: true}
authority:
  deciders:
    maintainers: {logins: [alice]}
  gates:
    - {type: adr, to: [Accepted], by: maintainers}
    - {paths: [".claude"], by: maintainers}
"#;

fn printed() -> String {
    let out = common::kit()
        .args(["settings", "claude-code"])
        .current_dir("/")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn entry(settings: &str) -> Value {
    let v: Value = serde_json::from_str(settings).unwrap();
    v["hooks"]["PreToolUse"][0]["hooks"][0].clone()
}

#[test]
fn the_readme_shows_the_settings_the_command_prints() {
    let readme = include_str!("../../../README.md");
    let block = format!("```json\n{}```\n", printed());
    assert!(readme.contains(&block), "README.md does not hold\n{block}");
}

#[test]
fn the_timeout_is_twice_the_time_the_configuration_gives_the_hook() {
    assert_eq!(entry(&printed())["timeout"], 240);
    assert!(entry(&printed())["command"]
        .to_string()
        .contains("-lt 110 "));
    let bench = Bench::new();
    let config = CONFIG.replace(
        "  guardrails:",
        "  limits: {hook_timeout_seconds: 300}\n  guardrails:",
    );
    std::fs::write(bench.repo().join(".urzua/config.yaml"), config).unwrap();
    let out = common::kit()
        .args(["settings", "claude-code"])
        .current_dir(bench.repo())
        .output()
        .unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert_eq!(entry(&out)["timeout"], 600);
    assert!(entry(&out)["command"].to_string().contains("-lt 290 "));
    let refused = |path: Option<&str>, why: &str| {
        let mut c = common::kit();
        c.args(["settings", "claude-code"])
            .current_dir(bench.repo());
        c.envs(path.map(|p| ("PATH", p)));
        let out = c.output().unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(2), "{report}");
        assert_eq!(report["status"], "not-run", "{report}");
        assert!(report["error"].as_str().unwrap().contains(why), "{report}");
    };
    refused(Some("/usr/bin:/bin"), "no urzua to ask was found on PATH");
    for broken in ["record_types: [", "schema_version: 2\nharness: !x {}\n"] {
        std::fs::write(bench.repo().join(".urzua/config.yaml"), broken).unwrap();
        refused(Some("/usr/bin:/bin"), "no urzua to ask was found on PATH");
        refused(None, "urzua did not say to what");
    }
}

/// The shells a host may run the entry in, as far as this machine has them.
fn shells() -> Vec<PathBuf> {
    let found: Vec<PathBuf> = ["bash", "dash", "zsh", "sh"]
        .iter()
        .filter_map(|name| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|d| d.join(name))
                .find(|p| p.is_file())
        })
        .collect();
    println!("shells: {found:?}");
    assert!(found.len() >= 2, "{found:?}");
    found
}

/// A repository, and the only directories of `PATH`: one for the kit and one for
/// urzua, before the system's.
struct Bench {
    root: common::TempDir,
}

impl Bench {
    fn new() -> Bench {
        let root = common::TempDir::new("urzua-kit settings");
        let bench = Bench { root };
        for d in ["repo/docs/adr", "repo/.urzua", "kit", "urzua"] {
            std::fs::create_dir_all(bench.root.join(d)).unwrap();
        }
        std::fs::write(bench.repo().join(".urzua/config.yaml"), CONFIG).unwrap();
        std::fs::write(bench.repo().join(ADR), PROPOSED).unwrap();
        common::executable(&bench.root.join("urzua/gh"), "echo alice");
        let urzua = std::fs::canonicalize(common::pinned_urzua()).unwrap();
        std::os::unix::fs::symlink(urzua, bench.root.join("urzua/urzua")).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "alice"],
            &["add", "-A"],
            &["commit", "-q", "-m", "fixture"],
        ] {
            let repo = bench.repo();
            let git = Command::new("git").args(args).current_dir(repo).status();
            assert!(git.unwrap().success(), "git {args:?}");
        }
        bench
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// What `command` prints for `payload` in `shell`, as the host would see it.
    fn run(&self, shell: &std::path::Path, command: &str, payload: &Value) -> String {
        self.run_in(Command::new(shell), command, payload)
    }

    fn run_in(&self, mut c: Command, command: &str, payload: &Value) -> String {
        let path = [self.root.join("kit"), self.root.join("urzua")];
        let path = path
            .into_iter()
            .chain(["/usr/bin".into(), "/bin".into()])
            .collect::<Vec<PathBuf>>();
        c.args(["-c", command])
            .current_dir(self.repo())
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("CLAUDE_PROJECT_DIR", self.repo())
            .env_remove("AGENT_HARNESS_KIT_LOG")
            .env_remove("URZUA_HOOK_OVERRIDE");
        let out = common::with_stdin(&mut c, payload.to_string().as_bytes());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, file: &str, content: &str) -> Value {
        json!({
            "session_id": "s", "hook_event_name": "PreToolUse",
            "tool_name": "Write", "cwd": self.repo(), "permission_mode": "default",
            "tool_input": {"file_path": self.repo().join(file), "content": content},
        })
    }

    /// One edit urzua allows, one it asks the person about and one it refuses.
    fn edits(&self) -> [(&'static str, Value); 3] {
        let accepted = PROPOSED.replace("Status: Proposed", "Status: Accepted");
        [
            (
                "allow",
                self.write("notes.txt", "it's 100% \\n \"quoted\"\n\n"),
            ),
            ("ask", self.write(ADR, &accepted)),
            ("deny", self.write(".claude/settings.json", "{}\n")),
        ]
    }
}

fn decision(stdout: &str) -> String {
    let v: Value = serde_json::from_str(stdout).unwrap_or_default();
    let d = v["hookSpecificOutput"]["permissionDecision"].as_str();
    d.unwrap_or("allow").to_string()
}

/// The ways the kit can fail, each a file named as the kit. `$REAL` is the kit.
const FAILURES: [(&str, u32, &str); 14] = [
    (
        "the start of a refusal",
        0o755,
        "cat >/dev/null; printf '{\"hookSpecificOutput\": {\"hookEventName\": \"PreToolUse\", \"permission'",
    ),
    (
        "the start of a message",
        0o755,
        "cat >/dev/null; printf '{\"systemMessage\": \"urzua'",
    ),
    (
        "an answer and a failed exit",
        0o755,
        "cat >/dev/null; echo '{\"systemMessage\": \"x\"}'; exit 3",
    ),
    ("nothing to say and a failed exit", 0o755, "cat >/dev/null; echo '{}'; exit 1"),
    (
        "an object that is no answer",
        0o755,
        "cat >/dev/null; echo '{\"hookSpecificOutput\":{}}'",
    ),
    ("missing", 0, ""),
    ("not allowed to run", 0o644, "exit 0"),
    ("a crash", 0o755, "kill -ABRT $$"),
    ("a crash of the real kit at its start", 0o755, "ulimit -v 2000; exec \"$REAL\" \"$@\""),
    ("a panic's exit code", 0o755, "cat >/dev/null; exit 101"),
    (
        "the real kit killed while it judges",
        0o755,
        "exec 3<&0; PATH=\"${0%/*}/slow:$PATH\" \"$REAL\" \"$@\" <&3 & sleep 0.3; kill -9 $!; kill -9 $$",
    ),
    ("garbage", 0o755, "cat >/dev/null; echo 'not an answer'"),
    ("half an answer", 0o755, "cat >/dev/null; printf '{\"hookSpecificOutput\": {\"hookEv'"),
    ("an empty answer", 0o755, "exit 0"),
];

#[test]
fn a_kit_that_gives_no_answer_leaves_the_edit_to_urzuas_hook() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let installed = include_str!("../src/harness/hook/installed-hook.sh");
    let bench = Bench::new();
    let kit = bench.root.join("kit/agent-harness-kit");
    std::fs::create_dir(bench.root.join("kit/slow")).unwrap();
    common::executable(&bench.root.join("kit/slow/urzua"), "sleep 2");
    for shell in shells() {
        for (wanted, payload) in bench.edits() {
            let _ = std::fs::remove_file(&kit);
            let alone = bench.run(&shell, installed, &payload);
            assert_eq!(decision(&alone), wanted, "{alone}");
            for (name, mode, body) in FAILURES {
                // macOS has no limit on a process's memory to crash it with.
                if body.contains("ulimit") && !cfg!(target_os = "linux") {
                    continue;
                }
                let _ = std::fs::remove_file(&kit);
                if mode != 0 {
                    let real = env!("CARGO_BIN_EXE_agent-harness-kit");
                    common::executable(&kit, &format!("REAL='{real}'\n{body}"));
                    let mode = std::fs::Permissions::from_mode(mode);
                    std::fs::set_permissions(&kit, mode).unwrap();
                }
                let said = bench.run(&shell, &command, &payload);
                assert_eq!(said, alone, "{name}, {wanted}, {shell:?}");
            }
        }
    }
}

/// Whether the process in `file` ends soon.
fn ended(file: &std::path::Path) -> bool {
    let pid = std::fs::read_to_string(file).unwrap();
    (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let alive = Command::new("kill").args(["-0", pid.trim()]).output();
        !alive.unwrap().status.success()
    })
}

#[test]
fn a_kit_that_hangs_is_stopped_and_nothing_is_left_running() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let short = command.replace("-lt 110 ", "-lt 2 ");
    assert_ne!(command, short);
    let installed = include_str!("../src/harness/hook/installed-hook.sh");
    let bench = Bench::new();
    let (kit, slept) = (bench.root.join("kit-pid"), bench.root.join("sleep-pid"));
    let note = |file: &std::path::Path| format!("echo $$ >'{}'", file.display());
    common::executable(
        &bench.root.join("kit/sleep"),
        &format!("{}\nexec /bin/sleep \"$@\"", note(&slept)),
    );
    let stuck = "trap '' HUP INT TERM; exec /bin/sleep 600";
    let real = env!("CARGO_BIN_EXE_agent-harness-kit");
    let hangs = [
        ("a kit that ignores signals", stuck.to_string()),
        ("half an answer", format!("printf '{{\"hookSpec'; {stuck}")),
        (
            "a whole answer",
            format!("cat >/dev/null; echo '{{}}'; {stuck}"),
        ),
    ];
    for shell in shells() {
        for ((name, body), (wanted, payload)) in hangs.iter().zip(bench.edits()) {
            let body = format!("{}\n{body}", note(&kit));
            common::executable(&bench.root.join("kit/agent-harness-kit"), &body);
            let started = std::time::Instant::now();
            let said = bench.run(&shell, &short, &payload);
            let took = started.elapsed().as_secs();
            let case = format!("{name}, {wanted}, {shell:?}, {took} s");
            assert_eq!(said, bench.run(&shell, installed, &payload), "{case}");
            assert!((2..10).contains(&took), "{case}");
            assert!(ended(&kit) && ended(&slept), "{case}");
        }
        let body = format!("exec '{real}' \"$@\"");
        common::executable(&bench.root.join("kit/agent-harness-kit"), &body);
        for (wanted, payload) in bench.edits() {
            let _ = std::fs::remove_file(&slept);
            let said = bench.run(&shell, &command, &payload);
            assert_eq!(decision(&said), wanted, "{shell:?}");
            assert!(!slept.exists() || ended(&slept), "{wanted}, {shell:?}");
        }
    }
}

#[test]
fn a_function_named_kill_or_sleep_changes_nothing_about_the_watcher() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let short = command.replace("-lt 110 ", "-lt 2 ");
    let bench = Bench::new();
    let kit = bench.root.join("kit/agent-harness-kit");
    let [(_, allowed), _, (_, refused)] = bench.edits();
    for shell in shells() {
        let with = |name: &str, command: &str, payload: &Value| {
            let mut c = Command::new(&shell);
            c.env(format!("BASH_FUNC_{name}%%"), "() { :; }");
            bench.run_in(c, command, payload)
        };
        common::executable(&kit, "trap '' HUP INT TERM; exec /bin/sleep 20");
        let started = std::time::Instant::now();
        let said = with("kill", &short, &refused);
        assert_eq!(decision(&said), "deny", "{shell:?}");
        assert!(started.elapsed().as_secs() < 10, "{shell:?}: not stopped");
        let real = env!("CARGO_BIN_EXE_agent-harness-kit");
        common::executable(&kit, &format!("/bin/sleep 1; exec '{real}' \"$@\""));
        // Only the kit says `{}`; urzua's hook says nothing.
        assert_eq!(with("sleep", &command, &allowed), "{}\n", "{shell:?}");
    }
}

#[test]
fn a_session_starts_with_one_line_only_when_the_kit_does_not_work() {
    let settings: Value = serde_json::from_str(&printed()).unwrap();
    let start = &settings["hooks"]["SessionStart"][0];
    assert_eq!(start["matcher"], "startup|resume");
    let command = start["hooks"][0]["command"].as_str().unwrap();
    let bench = Bench::new();
    let kit = bench.root.join("kit/agent-harness-kit");
    let event = json!({"hook_event_name": "SessionStart", "source": "startup"});
    for shell in shells() {
        let _ = std::fs::remove_file(&kit);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_agent-harness-kit"), &kit).unwrap();
        assert_eq!(bench.run(&shell, command, &event), "", "{shell:?}");
        for (name, mode, body) in FAILURES {
            let _ = std::fs::remove_file(&kit);
            // The two that do not fail on a call that edits nothing, or not on macOS.
            if name.contains("killed") || body.contains("ulimit") {
                continue;
            }
            if mode != 0 {
                common::executable(&kit, body);
                std::fs::set_permissions(&kit, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            let said = bench.run(&shell, command, &event);
            let said: Value = serde_json::from_str(&said).unwrap();
            let line = said["systemMessage"].as_str().unwrap();
            assert!(
                line.starts_with("agent-harness-kit does not work here, so urzua's hook, if"),
                "{name}: {line}"
            );
        }
    }
}

#[test]
fn a_kit_that_answers_decides_as_urzuas_hook_does() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let bench = Bench::new();
    let real = env!("CARGO_BIN_EXE_agent-harness-kit");
    let ran = bench.root.join("ran");
    common::executable(
        &bench.root.join("kit/agent-harness-kit"),
        &format!(
            "AGENT_HARNESS_KIT_LOG='{}' exec '{real}' \"$@\"",
            ran.display()
        ),
    );
    // With no urzua hook to fall back on, an answer can only be the kit's.
    let command = command.split("; fi; \\printf").next().unwrap().to_string() + "; fi";
    for shell in shells() {
        for (wanted, payload) in bench.edits() {
            let _ = std::fs::remove_file(&ran);
            let said = bench.run(&shell, &command, &payload);
            assert_eq!(decision(&said), wanted, "{shell:?}: {said}");
            assert_eq!(said == "{}\n", wanted == "allow", "{said}");
            let log: Value = serde_json::from_str(&std::fs::read_to_string(&ran).unwrap()).unwrap();
            assert_eq!(log["route"], "judge", "{log}");
        }
    }
}

#[test]
fn with_neither_the_kit_nor_urzua_the_entry_says_what_urzuas_does() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let installed = include_str!("../src/harness/hook/installed-hook.sh");
    let bench = Bench::new();
    std::fs::remove_file(bench.root.join("urzua/urzua")).unwrap();
    for shell in shells() {
        for (_, payload) in bench.edits() {
            let alone = bench.run(&shell, installed, &payload);
            assert!(alone.contains("not-run"), "{alone}");
            assert_eq!(bench.run(&shell, &command, &payload), alone, "{shell:?}");
        }
    }
}

/// A name, the shell's flags and the variables.
type Environment = (&'static str, Vec<&'static str>, Vec<(&'static str, String)>);

/// What a user's environment can hold that changes what a shell does.
fn environments(bench: &Bench) -> Vec<Environment> {
    let rc = "alias cat='echo alias'\ncat() { echo function; }\nprintf() { echo function; }\nexport ahk_in=1 ahk_out=1\nreadonly p=1\nset -aeu\n";
    std::fs::write(
        bench.root.join("bash_env"),
        format!("shopt -s expand_aliases\n{rc}"),
    )
    .unwrap();
    std::fs::write(bench.root.join(".zshenv"), rc).unwrap();
    let at = |file: &str| bench.root.join(file).to_string_lossy().to_string();
    let var = |k, v: &str| (k, v.to_string());
    vec![
        (
            "the entry's names are exported",
            vec![],
            vec![var("ahk_in", "1"), var("ahk_out", "1")],
        ),
        ("set -a", vec!["-a"], vec![]),
        ("set -aefu", vec!["-aefu"], vec![var("ahk_in", "1")]),
        (
            "SHELLOPTS",
            vec![],
            vec![var(
                "SHELLOPTS",
                "allexport:errexit:nounset:noglob:noclobber:pipefail",
            )],
        ),
        (
            "IFS and CDPATH",
            vec![],
            vec![var("IFS", "{\":p"), var("CDPATH", "/usr")],
        ),
        (
            "exported functions",
            vec![],
            vec![
                var("BASH_FUNC_cat%%", "() { echo function; }"),
                var("BASH_FUNC_printf%%", "() { echo function; }"),
            ],
        ),
        (
            "a startup file",
            vec![],
            vec![("BASH_ENV", at("bash_env")), ("ZDOTDIR", at(""))],
        ),
    ]
}

#[test]
fn a_large_edit_is_judged_whatever_the_environment_holds() {
    let command = entry(&printed())["command"].as_str().unwrap().to_string();
    let bench = Bench::new();
    let kit = bench.root.join("kit/agent-harness-kit");
    let real = env!("CARGO_BIN_EXE_agent-harness-kit");
    let large = "x".repeat(200_000);
    let edits = [
        ("deny", bench.write(".claude/settings.json", &large)),
        ("allow", bench.write("notes.txt", &large)),
    ];
    for shell in shells() {
        for (name, flags, vars) in environments(&bench) {
            for (wanted, payload) in &edits {
                for (there, garbage) in [(true, false), (false, false), (false, true)] {
                    let _ = std::fs::remove_file(&kit);
                    if there {
                        std::os::unix::fs::symlink(real, &kit).unwrap();
                    } else if garbage {
                        common::executable(&kit, "exec cat");
                    }
                    let mut c = Command::new(&shell);
                    c.args(&flags).envs(vars.iter().map(|(k, v)| (k, v)));
                    let said = bench.run_in(c, &command, payload);
                    let case = format!("{name}, {wanted}, kit {there}, {shell:?}: {said:.300}");
                    assert!(!said.contains("not-run"), "{case}");
                    assert_eq!(decision(&said), *wanted, "{case}");
                    // The kit's `{}` and its refusal are not what urzua's hook prints,
                    // but where the environment defines functions the kit relays that
                    // hook's answer.
                    let judges = !["a startup file", "exported functions"].contains(&name);
                    let kits = said == "{}\n" || said.contains("urzua refused this edit");
                    assert!(kits == there || !judges && there, "{case}");
                }
            }
        }
    }
}
