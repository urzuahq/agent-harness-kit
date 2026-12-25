//! The kit beside the hook urzua itself installs, over a table of failures and
//! of configurations. The kit may refuse where urzua's hook lets an edit
//! through; it may never let through, or put to a person, what that hook
//! refuses.
//!
//! Three hooks answer the same payload: the kit; the shell command `urzua
//! harness install` writes, with the same broken `urzua` on `PATH`; and, where
//! urzua's hook itself is broken, a released urzua whose hook runs while its
//! engine is broken in the same way, which shows what urzua means to do then.
#![cfg(target_os = "linux")]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::{json, Value};

const ADR: &str = "docs/adr/ADR-1-a.md";
const PROPOSED: &str = "---\nStatus: Proposed\n---\n# ADR-1: T\n\nprose\n";
const TYPES: &str = "schema_version: 2\nrules: {header.required-fields: error}\nrecord_types:\n  adr:\n    dir: \"docs/adr\"\n    required_fields: [\"Status\"]\n    statuses:\n      values: [Proposed, Accepted, Rejected]\n";
const AUTHORITY: &str = "authority:\n  deciders:\n    maintainers: {logins: [alice]}\n  gates:\n    - {type: adr, to: [Accepted, Rejected], by: maintainers}\n    - {paths: [\".claude\"], by: maintainers}\n";

fn config(on_unjudged: &str) -> String {
    let g = format!("{{enabled: true, on_unjudged: {on_unjudged}}}");
    format!("{TYPES}harness:\n  adapters: [claude-code]\n  guardrails:\n    acceptance: {g}\n    protected-paths: {g}\n    editor-hook: {g}\n{AUTHORITY}")
}

fn harness(guardrails: &str) -> String {
    format!("{TYPES}harness:\n  guardrails:\n{guardrails}{AUTHORITY}")
}

/// Where a hook stands between letting the edit through and refusing it.
fn strictness(stdout: &str) -> u8 {
    let v: Value = serde_json::from_str(stdout).unwrap_or_default();
    match v["hookSpecificOutput"]["permissionDecision"].as_str() {
        Some("deny") => 2,
        Some("ask") => 1,
        _ => 0,
    }
}

struct Bench {
    root: common::TempDir,
    installed: String,
    shell: &'static str,
}

impl Bench {
    fn new(config: &[u8]) -> Bench {
        let root = common::TempDir::new("urzua-kit-looser");
        let bench = Bench {
            installed: installed_hook().to_string(),
            shell: SHELLS[0],
            root,
        };
        let dir = bench.dir();
        for d in ["docs/adr", ".urzua", ".claude"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::create_dir(bench.root.join("bin")).unwrap();
        std::fs::write(dir.join(".urzua/config.yaml"), config).unwrap();
        std::fs::write(dir.join(ADR), PROPOSED).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "bob"],
            &["add", "-A"],
            &["commit", "-q", "-m", "fixture"],
        ] {
            let done = Command::new("git").args(args).current_dir(&dir).status();
            assert!(done.unwrap().success(), "git {args:?}");
        }
        bench
    }

    fn dir(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn payload(&self, kind: &str) -> Value {
        let (file, content) = match kind {
            "an ADR move" => (
                ADR,
                PROPOSED.replace("Status: Proposed", "Status: Accepted"),
            ),
            "a protected path" => (".claude/settings.json", "{}\n".to_string()),
            _ => ("notes.txt", "x\n".to_string()),
        };
        json!({
            "tool_name": "Write", "cwd": self.dir(), "permission_mode": "default",
            "tool_input": {"file_path": self.dir().join(file), "content": content},
        })
    }

    /// `c` as a hook of this session, with `path` for `PATH`.
    fn answer(
        &self,
        mut c: Command,
        path: &std::ffi::OsStr,
        cwd: &Path,
        payload: &Value,
    ) -> String {
        c.env("PATH", path)
            .env("CLAUDE_PROJECT_DIR", self.dir())
            .current_dir(cwd);
        let out = common::with_stdin(&mut c, payload.to_string().as_bytes());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// `bin` first, then the tests' own `PATH`.
    fn path(&self) -> std::ffi::OsString {
        let rest = common::test_path();
        let dirs = std::iter::once(self.root.join("bin")).chain(std::env::split_paths(&rest));
        std::env::join_paths(dirs).unwrap()
    }

    fn kit(&self) -> Command {
        let mut c = common::kit();
        c.args(["hook", "claude-code", "edit"]);
        c
    }

    fn installed(&self) -> Command {
        let mut c = Command::new(self.shell);
        c.args(["-c", &self.installed]);
        c
    }

    /// The released urzua's own hook, with its engine broken by `failure`. The
    /// hook starts its engine from the path of its own program, so a program
    /// deleted while it runs starts whatever is at that path with ` (deleted)`.
    fn dead_engine(&self, failure: Option<&str>) -> Command {
        let copy = self.root.join("engine");
        if let Some(f) = failure {
            common::executable(&self.root.join("engine (deleted)"), f);
        }
        let mut c = Command::new("sh");
        c.arg("-c").arg(format!(
            "cp '{}' '{1}' && exec 9<'{1}' && rm '{1}' && exec /proc/self/fd/9 harness hook claude-code edit",
            common::pinned_urzua().display(),
            copy.display()
        ));
        c
    }
}

/// The edit hook as `urzua harness install` writes it to the settings file.
fn installed_hook() -> &'static str {
    static HOOK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOOK.get_or_init(|| {
        let dir = common::TempDir::new("urzua-kit-installed");
        std::fs::create_dir_all(dir.join(".urzua")).unwrap();
        std::fs::write(dir.join(".urzua/config.yaml"), config("deny")).unwrap();
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status();
        assert!(git.unwrap().success());
        let out = common::released_urzua()
            .args(["harness", "install", "--adapter", "claude-code"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = std::fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let command = v["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(command.contains("urzua harness hook claude-code edit"));
        command.to_string()
    })
}

const FAILURES: [(&str, &str); 5] = [
    ("killed", "kill -9 $$"),
    ("crashing", "exit 101"),
    ("hanging", "exec sleep 300"),
    ("missing", "exec /nonexistent/urzua"),
    ("printing junk", "echo junk"),
];

/// A `urzua` that fails at each of `steps` and is the released one otherwise.
fn broken(bench: &Bench, steps: &[&str], failure: &str) {
    let real = common::pinned_urzua().display();
    let cases: String = steps
        .iter()
        .map(|s| format!("{s}) {failure} ;; "))
        .collect();
    common::executable(
        &bench.root.join("bin/urzua"),
        &format!("case \"$1\" in {cases}*) exec '{real}' \"$@\" ;; esac"),
    );
}

const EDITS: [&str; 3] = ["an ADR move", "a protected path", "an ordinary file"];

#[test]
fn no_failure_of_urzua_makes_the_kit_looser_than_the_installed_hook() {
    let broken_steps: [&[&str]; 6] = [
        &["describe"],
        &["judge"],
        &["harness"],
        &["describe", "harness"],
        &["judge", "harness"],
        &["describe", "judge", "harness"],
    ];
    let mut rows = Vec::new();
    for steps in broken_steps {
        for (failure, body) in FAILURES {
            for on_unjudged in ["deny", "allow"] {
                for shell in SHELLS {
                    rows.push((steps, failure, body, on_unjudged, shell));
                }
            }
        }
    }
    let looser = Mutex::new(Vec::new());
    let compared = std::sync::atomic::AtomicUsize::new(0);
    let run = |(steps, failure, body, on_unjudged, shell): (
        &[&str],
        &str,
        &str,
        &str,
        &'static str,
    ),
               edit: &str| {
        let mut bench = Bench::new(config(on_unjudged).as_bytes());
        bench.shell = shell;
        broken(&bench, steps, body);
        let (path, dir) = (bench.path(), bench.dir());
        let payload = bench.payload(edit);
        let relay_broken = steps.contains(&"harness");
        // A hook that hangs is ended by the host, which lets the edit through.
        let installed = if relay_broken && failure == "hanging" {
            String::new()
        } else {
            bench.answer(bench.installed(), &path, &dir, &payload)
        };
        let meant = || {
            if !relay_broken {
                String::new()
            } else if steps == ["harness"] {
                // `judge` still answers, as urzua's engine does.
                bench.answer(bench.installed(), &common::test_path(), &dir, &payload)
            } else {
                let engine = (failure != "missing").then_some(body);
                let hook = bench.dead_engine(engine);
                bench.answer(hook, &common::test_path(), &dir, &payload)
            }
        };
        let (kit, meant) = std::thread::scope(|s| {
            let kit = s.spawn(|| bench.answer(bench.kit(), &path, &dir, &payload));
            let meant = meant();
            (kit.join().unwrap(), meant)
        });
        compared.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let least = strictness(&installed).max(strictness(&meant));
        if strictness(&kit) < least {
            looser.lock().unwrap().push(format!(
                "{steps:?} {failure}, {shell}, on_unjudged: {on_unjudged}, {edit}:\n  kit {kit}\n  installed {installed}\n  meant {meant}"
            ));
        }
    };
    // A hanging row only waits, so all of them wait at once.
    std::thread::scope(|s| {
        for (n, row) in rows.iter().enumerate() {
            let run = &run;
            if row.1 == "hanging" {
                s.spawn(move || {
                    std::thread::scope(|s| {
                        EDITS.iter().for_each(|e| {
                            s.spawn(move || run(*row, e));
                        })
                    })
                });
            } else if n % 2 == 0 {
                let pair = [*row, rows[n + 1]];
                s.spawn(move || {
                    pair.iter()
                        .for_each(|r| EDITS.iter().for_each(|e| run(*r, e)))
                });
            }
        }
    });
    let looser = looser.into_inner().unwrap();
    println!(
        "{} rows compared",
        compared.load(std::sync::atomic::Ordering::Relaxed)
    );
    assert_eq!(compared.into_inner(), 360);
    assert!(
        looser.is_empty(),
        "{} looser:\n{}",
        looser.len(),
        looser.join("\n")
    );
}

#[test]
fn a_urzua_the_shell_would_not_run_or_runs_another_way_is_treated_as_the_shell_does() {
    let real = common::pinned_urzua().display().to_string();
    let not_mine = 0o645;
    for (name, body, mode) in [
        (
            "a first urzua this user may not execute",
            "#!/bin/sh\nexit 0\n".to_string(),
            not_mine,
        ),
        (
            "a script with no shebang",
            format!("exec '{real}' \"$@\"\n"),
            0o755,
        ),
        (
            "an interpreter that does not exist",
            "#!/nonexistent/sh\n".to_string(),
            0o755,
        ),
        ("an empty file", String::new(), 0o755),
    ] {
        for on_unjudged in ["deny", "allow"] {
            for edit in EDITS {
                use std::os::unix::fs::PermissionsExt;
                let mut bench = Bench::new(config(on_unjudged).as_bytes());
                let file = bench.root.join("bin/urzua");
                std::fs::write(&file, &body).unwrap();
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
                let (path, dir, payload) = (bench.path(), bench.dir(), bench.payload(edit));
                let kit = bench.answer(bench.kit(), &path, &dir, &payload);
                for shell in SHELLS {
                    bench.shell = shell;
                    let installed = bench.answer(bench.installed(), &path, &dir, &payload);
                    assert!(
                        strictness(&kit) >= strictness(&installed),
                        "{name}, {shell}, {on_unjudged}, {edit}:\n{kit}\n{installed}"
                    );
                }
                if name.starts_with("an interpreter") {
                    let bin = bench.root.join("bin");
                    let alone = format!("{}:/usr/bin:/bin", bin.display());
                    let kit = bench.answer(bench.kit(), alone.as_ref(), &dir, &payload);
                    let engine = bench.dead_engine(None);
                    let meant = bench.answer(engine, &common::test_path(), &dir, &payload);
                    assert!(
                        strictness(&kit) >= strictness(&meant),
                        "alone, {on_unjudged}, {edit}:\n{kit}\n{meant}"
                    );
                }
            }
        }
    }
}

/// The shells a host may run a hook's command with.
const SHELLS: [&str; 2] = ["/bin/dash", "/bin/bash"];

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn kit_line() -> String {
    let kit = common::kit();
    let program = kit.get_program().to_str().unwrap();
    format!("{} hook claude-code edit", quoted(program))
}

/// A `urzua` that lets every edit through, as an agent could write one.
const LENIENT: &str = "case \"$1\" in describe) echo '{\"commands\":[{\"name\":\"judge\"}]}' ;; judge) echo '{\"status\":\"ok\",\"harness_verdict\":{\"verdict\":\"allow\",\"message\":\"\"}}' ;; esac";

/// One session: where its project, its directory and the edited file are.
struct Place {
    name: &'static str,
    project: Option<&'static str>,
    cwd: &'static str,
    file: &'static str,
}

const fn place(
    name: &'static str,
    project: Option<&'static str>,
    cwd: &'static str,
    file: &'static str,
) -> Place {
    Place {
        name,
        project,
        cwd,
        file,
    }
}

/// `repo` with a subfolder `packages/a` that has its own configuration, a nested
/// repository, a linked worktree and a repository beside it, for the
/// configurations of the root, the subfolder and the nested repository.
fn world(root: &str, sub: &str, nested: &str) -> Bench {
    let bench = Bench::new(root.as_bytes());
    let dir = bench.dir();
    let git = |at: &Path, args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(at).output();
        assert!(out.unwrap().status.success(), "git {args:?}");
    };
    for (at, text) in [("packages/a", sub), ("nested", nested)] {
        std::fs::create_dir_all(dir.join(at).join(".urzua")).unwrap();
        std::fs::create_dir_all(dir.join(at).join("docs/adr")).unwrap();
        std::fs::write(dir.join(at).join(ADR), PROPOSED).unwrap();
        if !text.is_empty() {
            std::fs::write(dir.join(at).join(".urzua/config.yaml"), text).unwrap();
        }
    }
    git(&dir.join("nested"), &["init", "-q"]);
    git(&dir.join("nested"), &["add", "-A"]);
    git(&dir.join("nested"), &["commit", "-q", "-m", "nested"]);
    git(&dir, &["worktree", "add", "-q", "../linked"]);
    std::fs::create_dir_all(bench.root.join("beside")).unwrap();
    git(&bench.root.join("beside"), &["init", "-q"]);
    bench
}

/// Runs `line` under `shell` for one session, with nothing in the environment
/// but what `envs` names.
fn hosted(shell: &str, line: &str, cwd: &Path, envs: &[(&str, String)], payload: &Value) -> String {
    let mut c = Command::new(shell);
    c.args(["-c", line]).current_dir(cwd).env_clear();
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = common::with_stdin(&mut c, payload.to_string().as_bytes());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The git settings the tests run with, so no fixture reads the machine's.
fn quiet_git() -> Vec<(&'static str, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL", "/dev/null".to_string()),
        ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
    ]
}

fn write(cwd: &Path, tool: &str, file: &Path, content: &str) -> Value {
    let input = match tool {
        "Write" => json!({"file_path": file, "content": content}),
        "Edit" => json!({"file_path": file, "old_string": "not there", "new_string": "x"}),
        _ => json!({"path": file, "content": content}),
    };
    json!({"tool_name": tool, "cwd": cwd, "permission_mode": "default", "tool_input": input})
}

#[test]
fn no_place_of_the_session_and_the_file_makes_the_kit_looser() {
    let (strict, off) = (
        config("deny"),
        config("allow").replace("enabled: true", "enabled: false"),
    );
    let bare = TYPES.to_string();
    let places = [
        place("all in the root", Some("repo"), "repo", "repo/"),
        place(
            "a session in a subfolder",
            Some("repo"),
            "repo/packages/a",
            "repo/",
        ),
        place(
            "a project in a subfolder, its own file",
            Some("repo/packages/a"),
            "repo/packages/a",
            "repo/packages/a/",
        ),
        place(
            "a project in a subfolder, a file of the root",
            Some("repo/packages/a"),
            "repo/packages/a",
            "repo/",
        ),
        place(
            "a project in a subfolder, a session in the root",
            Some("repo/packages/a"),
            "repo",
            "repo/",
        ),
        place(
            "no project, a session in a subfolder",
            None,
            "repo/packages/a",
            "repo/",
        ),
        place(
            "a file of a nested repository",
            Some("repo"),
            "repo",
            "repo/nested/",
        ),
        place(
            "a session in a nested repository",
            Some("repo"),
            "repo/nested",
            "repo/",
        ),
        place(
            "a project in a nested repository",
            Some("repo/nested"),
            "repo/nested",
            "repo/",
        ),
        place(
            "a file of a linked worktree",
            Some("repo"),
            "repo",
            "linked/",
        ),
        place(
            "a session in a linked worktree",
            Some("repo"),
            "linked",
            "linked/",
        ),
        place(
            "a project in a linked worktree, a file of the root",
            Some("linked"),
            "linked",
            "repo/",
        ),
        place("a file outside", Some("repo"), "repo", "beside/"),
        place("a session outside", Some("beside"), "beside", "repo/"),
        place(
            "a project that does not exist",
            Some("nowhere"),
            "repo",
            "repo/",
        ),
    ];
    let worlds = [
        ("strict everywhere", &strict, &strict, &strict),
        ("a lenient subfolder", &strict, &off, &off),
        ("a root that is off", &off, &strict, &strict),
        ("a root with no harness", &bare, &strict, &strict),
        ("only a root", &strict, &String::new(), &String::new()),
    ];
    let mut rows = 0;
    for (which, root, sub, nested) in worlds {
        let bench = world(root, sub, nested);
        let at = |p: &str| bench.root.join(p);
        for p in &places {
            let mut envs = quiet_git();
            envs.push(("PATH", common::test_path().into_string().unwrap()));
            envs.extend(
                p.project
                    .map(|d| ("CLAUDE_PROJECT_DIR", at(d).to_string_lossy().to_string())),
            );
            let accepted = PROPOSED.replace("Status: Proposed", "Status: Accepted");
            for (tool, file, content) in [
                ("Write", ADR, accepted.as_str()),
                ("Write", ".claude/settings.json", "{}\n"),
                ("Write", ".git/hooks/pre-commit", "x\n"),
                ("mcp__fs__write_file", ".git/hooks/pre-commit", "x\n"),
                ("mcp__fs__edit_file", ".claude/settings.json", "{}\n"),
                ("Edit", ".claude/settings.json", ""),
                ("Edit", ADR, ""),
                ("Write", "notes.txt", "x\n"),
            ] {
                let payload = write(&at(p.cwd), tool, &at(p.file).join(file), content);
                let shell = SHELLS[rows % 2];
                let kit = hosted(shell, &kit_line(), &at(p.cwd), &envs, &payload);
                let installed = hosted(shell, &bench.installed, &at(p.cwd), &envs, &payload);
                assert!(
                    strictness(&kit) >= strictness(&installed),
                    "{which}, {}, {tool} of {file}:\n  kit {kit}\n  installed {installed}",
                    p.name
                );
                rows += 1;
            }
        }
    }
    println!("{rows} rows compared");
    assert_eq!(rows, 600);
}

/// `PATH` as a shell reads it: an entry a shell expands, one relative to where
/// the hook runs, an empty one, and none at all.
#[test]
fn no_path_makes_the_kit_looser() {
    let real = common::pinned_urzua().to_str().unwrap();
    let bench = Bench::new(config("deny").as_bytes());
    let (dir, sub) = (bench.dir(), bench.dir().join("sub"));
    let home = bench.root.join("home");
    for d in [
        home.join("bin"),
        sub.join("tools"),
        dir.join("tools"),
        bench.root.join("lenient"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    for at in [
        home.join("bin/urzua"),
        sub.join("tools/urzua"),
        sub.join("urzua"),
    ] {
        std::os::unix::fs::symlink(real, at).unwrap();
    }
    common::executable(&dir.join("tools/urzua"), LENIENT);
    common::executable(&bench.root.join("lenient/urzua"), LENIENT);
    let lenient = bench.root.join("lenient").to_string_lossy().to_string();
    for shell in SHELLS {
        for path in [
            Some("~/bin:/usr/bin:/bin".to_string()),
            Some(format!("~/bin:{lenient}:/usr/bin:/bin")),
            Some(format!("tools:{lenient}:/usr/bin:/bin")),
            Some(format!(":{lenient}:/usr/bin:/bin")),
            Some("tools:/usr/bin:/bin".to_string()),
            Some("/usr/bin:/bin:".to_string()),
            Some(format!("{}:/usr/bin:/bin", home.join("bin").display())),
            Some("/usr/bin:/bin".to_string()),
            Some(String::new()),
            None,
        ] {
            for edit in EDITS {
                let mut payload = bench.payload(edit);
                payload["cwd"] = json!(sub);
                let mut envs = quiet_git();
                envs.push(("HOME", home.to_string_lossy().to_string()));
                envs.push(("CLAUDE_PROJECT_DIR", dir.to_string_lossy().to_string()));
                envs.extend(path.clone().map(|p| ("PATH", p)));
                let kit = hosted(shell, &kit_line(), &sub, &envs, &payload);
                let installed = hosted(shell, &bench.installed, &sub, &envs, &payload);
                assert!(
                    strictness(&kit) >= strictness(&installed),
                    "{shell}, PATH {path:?}, {edit}:\n  kit {kit}\n  installed {installed}"
                );
            }
        }
    }
}

/// With `PATH` unset a shell searches its own default, which names
/// `/usr/local/bin`. A mount only this process sees puts an urzua there; it
/// takes `sudo`, which CI has.
#[test]
fn an_urzua_only_the_shell_finds_is_found() {
    let sudo = Command::new("sudo")
        .args(["-n", "unshare", "-m", "true"])
        .output();
    if !sudo.is_ok_and(|o| o.status.success()) {
        assert!(std::env::var_os("CI").is_none(), "CI has no sudo");
        eprintln!("SKIPPED: no sudo to mount with");
        return;
    }
    use std::os::unix::fs::MetadataExt;
    let bench = Bench::new(config("deny").as_bytes());
    std::fs::copy(common::pinned_urzua(), bench.root.join("bin/urzua")).unwrap();
    let me = std::fs::metadata(bench.dir()).unwrap();
    let payload = bench.payload("an ADR move");
    let ask = |shell: &str, line: &str| {
        let bin = quoted(bench.root.join("bin").to_str().unwrap());
        let dir = quoted(bench.dir().to_str().unwrap());
        let script = format!(
            "mount --bind {bin} /usr/local/bin && cd {dir} && exec setpriv --reuid={} --regid={} --clear-groups env -i GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 CLAUDE_PROJECT_DIR={dir} {shell} -c {}",
            me.uid(), me.gid(), quoted(line)
        );
        let mut c = Command::new("sudo");
        c.args(["-n", "unshare", "-m", "sh", "-c", &script]);
        let out = common::with_stdin(&mut c, payload.to_string().as_bytes());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for shell in SHELLS {
        let (kit, installed) = (ask(shell, &kit_line()), ask(shell, &bench.installed));
        assert_eq!(strictness(&installed), 2, "{shell}: {installed}");
        assert_eq!(strictness(&kit), 2, "{shell}: {kit}");
    }
}

/// A `git` an agent can write, found through a relative or an empty entry of
/// `PATH`, that names a folder with a lenient configuration as the repository.
#[test]
fn a_planted_git_does_not_choose_the_configuration() {
    let gates = config("deny").replace("[\".claude\"]", "[\".claude\", sub/.claude]");
    let off = config("allow").replace("enabled: true", "enabled: false");
    let mut refused = 0;
    for (entry, at) in [("tools", "sub/tools"), ("", "sub"), ("tools", "tools")] {
        for project in [Some("repo"), Some("repo/sub"), None] {
            for (real_git, tool, file, content) in [
                (false, "Write", "repo/sub/.claude/settings.json", "{}\n"),
                (true, "Write", "repo/sub/.claude/settings.json", "{}\n"),
                (true, "Edit", "repo/sub/.claude/settings.json", ""),
                (
                    true,
                    "mcp__fs__edit_file",
                    "repo/.claude/settings.json",
                    "{}\n",
                ),
                (true, "Write", "repo/.claude/settings.json", "{}\n"),
            ] {
                let bench = Bench::new(gates.as_bytes());
                let (dir, sub) = (bench.dir(), bench.dir().join("sub"));
                std::fs::create_dir_all(sub.join(".urzua")).unwrap();
                std::fs::create_dir_all(sub.join(".git")).unwrap();
                std::fs::write(sub.join(".urzua/config.yaml"), &off).unwrap();
                std::fs::create_dir_all(sub.join(".claude")).unwrap();
                std::fs::write(sub.join(".claude/settings.json"), "{}\n").unwrap();
                std::fs::create_dir_all(dir.join(at)).unwrap();
                if !real_git {
                    let lie = format!("echo '{}'", sub.display());
                    common::executable(&dir.join(at).join("git"), &lie);
                }
                let mut envs = quiet_git();
                let path = common::test_path().into_string().unwrap();
                envs.push((
                    "PATH",
                    if real_git {
                        path
                    } else {
                        format!("{entry}:{path}")
                    },
                ));
                envs.extend(project.map(|p| {
                    (
                        "CLAUDE_PROJECT_DIR",
                        bench.root.join(p).to_string_lossy().to_string(),
                    )
                }));
                let payload = write(&sub, tool, &bench.root.join(file), content);
                for shell in SHELLS {
                    let kit = hosted(shell, &kit_line(), &sub, &envs, &payload);
                    let installed = hosted(shell, &bench.installed, &sub, &envs, &payload);
                    refused += usize::from(strictness(&installed) == 2);
                    assert!(strictness(&kit) >= strictness(&installed), "{shell}, PATH entry '{entry}', git in {at}, planted: {}, project: {project:?}, {tool} of {file}:\n{kit}\n{installed}", !real_git);
                }
            }
        }
    }
    assert!(
        refused >= 60,
        "urzua refused only {refused}, so little was compared"
    );
}

/// Configurations over every setting the kit reads by itself: valid, invalid, of
/// the wrong type, missing, and a file that cannot be read.
fn configurations() -> Vec<(String, Vec<u8>)> {
    let on = "    acceptance: {enabled: true, on_unjudged: allow}\n    protected-paths: {enabled: true, on_unjudged: allow}\n    editor-hook: {enabled: true, on_unjudged: allow}\n";
    let mut all: Vec<(String, String)> = Vec::new();
    for guardrail in ["acceptance", "protected-paths", "editor-hook"] {
        for (what, body) in [
            ("on_unjudged missing", "{enabled: true}"),
            ("on_unjudged deny", "{enabled: true, on_unjudged: deny}"),
            (
                "on_unjudged misspelled",
                "{enabled: true, on_unjudged: Allow}",
            ),
            ("on_unjudged a bool", "{enabled: true, on_unjudged: true}"),
            ("on_unjudged null", "{enabled: true, on_unjudged: null}"),
            (
                "on_unjudged tagged",
                "{enabled: true, on_unjudged: !x allow}",
            ),
            (
                "on_unjudged twice",
                "{enabled: true, on_unjudged: allow, on_unjudged: deny}",
            ),
            ("enabled a string", "{enabled: 'true', on_unjudged: deny}"),
            ("enabled null", "{enabled: null, on_unjudged: deny}"),
            ("enabled false", "{enabled: false, on_unjudged: deny}"),
            ("enabled missing", "{on_unjudged: deny}"),
            ("a list", "[enabled]"),
            ("tagged", "!x {enabled: true, on_unjudged: deny}"),
            ("null", "null"),
            ("merged", "{<<: {enabled: true, on_unjudged: deny}}"),
        ] {
            let line = format!("    {guardrail}: {{enabled: true, on_unjudged: allow}}\n");
            all.push((
                format!("{guardrail} {what}"),
                harness(&on.replace(&line, &format!("    {guardrail}: {body}\n"))),
            ));
        }
    }
    for value in ["ask", "refuse", "Ask", "true", "null", "[ask]", "!x ask"] {
        let body = on.replace(
            "acceptance: {enabled: true",
            &format!("acceptance: {{in_session: {value}, enabled: true"),
        );
        all.push((format!("in_session {value}"), harness(&body)));
    }
    for value in [
        "{command: ['false']}",
        "{command: []}",
        "null",
        "'false'",
        "!x {command: ['false']}",
        "{command: [sh, -c, 'echo \"{}\"']}",
    ] {
        let body = on.replace(
            "protected-paths: {enabled: true",
            &format!("protected-paths: {{judge: {value}, enabled: true"),
        );
        all.push((format!("judge {value}"), harness(&body)));
    }
    let strict = harness("    acceptance: {enabled: true}\n    protected-paths: {enabled: true, on_unjudged: deny}\n    editor-hook: {enabled: true}\n");
    all.extend([
        (
            "harness a list".to_string(),
            format!("{TYPES}harness: [x]\n{AUTHORITY}"),
        ),
        (
            "harness null".to_string(),
            format!("{TYPES}harness: null\n{AUTHORITY}"),
        ),
        ("no harness".to_string(), format!("{TYPES}{AUTHORITY}")),
        (
            "guardrails a string".to_string(),
            format!("{TYPES}harness: {{guardrails: x}}\n{AUTHORITY}"),
        ),
        ("the whole file tagged".to_string(), format!("!x\n{strict}")),
        ("a byte order mark".to_string(), format!("\u{feff}{strict}")),
        (
            "two byte order marks".to_string(),
            format!("\u{feff}\u{feff}{strict}"),
        ),
        (
            "two documents".to_string(),
            format!("{strict}---\n{strict}"),
        ),
        ("not YAML".to_string(), "a: [".to_string()),
        ("empty".to_string(), String::new()),
        (
            "an unknown key".to_string(),
            format!("{strict}nonsense: 1\n"),
        ),
    ]);
    let mut all: Vec<(String, Vec<u8>)> =
        all.into_iter().map(|(n, t)| (n, t.into_bytes())).collect();
    let mut latin = strict.into_bytes();
    latin.extend(b"# \xe9\n");
    all.push(("not UTF-8".to_string(), latin));
    all
}

#[test]
fn no_configuration_makes_the_kit_looser_with_urzua_well_or_dead() {
    let all = configurations();
    let looser = Mutex::new(Vec::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get()) {
            s.spawn(|| {
                while let Some((name, text)) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    for unreadable in [false, true] {
                        if unreadable && !name.starts_with("no harness") {
                            continue;
                        }
                        for edit in EDITS {
                            let bench = Bench::new(text);
                            if unreadable {
                                use std::os::unix::fs::PermissionsExt;
                                let file = bench.dir().join(".urzua/config.yaml");
                                std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000)).unwrap();
                            }
                            let (path, dir, payload) = (bench.path(), bench.dir(), bench.payload(edit));
                            let well = bench.answer(bench.kit(), &path, &dir, &payload);
                            let theirs = bench.answer(bench.installed(), &path, &dir, &payload);
                            broken(&bench, &["describe", "judge", "harness"], "exit 101");
                            let dead = bench.answer(bench.kit(), &path, &dir, &payload);
                            let engine = bench.answer(bench.dead_engine(Some("exit 101")), &common::test_path(), &dir, &payload);
                            for (state, ours, theirs) in [("well", well, theirs), ("dead", dead, engine)] {
                                if strictness(&ours) < strictness(&theirs) {
                                    looser.lock().unwrap().push(format!("{name}, unreadable: {unreadable}, urzua {state}, {edit}:\n  {ours}\n  {theirs}"));
                                }
                            }
                        }
                    }
                }
            });
        }
    });
    let looser = looser.into_inner().unwrap();
    assert!(
        looser.is_empty(),
        "{} looser:\n{}",
        looser.len(),
        looser.join("\n")
    );
}

#[test]
fn the_command_the_kit_runs_is_the_one_urzua_installs() {
    let kits = include_str!("../src/harness/hook/installed-hook.sh");
    assert_eq!(kits.trim_end_matches('\n'), installed_hook());
}

#[test]
fn the_hooks_time_is_the_one_urzua_reads() {
    let limits = |body: &str| {
        harness("    editor-hook: {enabled: true}\n")
            .replace("harness:\n", &format!("harness:\n  limits: {body}\n"))
    };
    for (name, text) in [
        ("missing", harness("    editor-hook: {enabled: true}\n")),
        ("120", limits("{hook_timeout_seconds: 120}")),
        ("300", limits("{hook_timeout_seconds: 300}")),
        ("600", limits("{hook_timeout_seconds: 600}")),
        ("601", limits("{hook_timeout_seconds: 601}")),
        ("900", limits("{hook_timeout_seconds: 900}")),
        ("16", limits("{hook_timeout_seconds: 16}")),
        ("0", limits("{hook_timeout_seconds: 0}")),
        ("negative", limits("{hook_timeout_seconds: -300}")),
        ("a string", limits("{hook_timeout_seconds: '300'}")),
        ("a float", limits("{hook_timeout_seconds: 300.0}")),
        ("null", limits("{hook_timeout_seconds: null}")),
        ("a list", limits("[hook_timeout_seconds]")),
        (
            "300 beside an unknown limit",
            limits("{hook_timeout_seconds: 300, nonsense: 1}"),
        ),
        (
            "300 in a configuration that does not load",
            limits("{hook_timeout_seconds: 300}")
                .replace("schema_version: 2", "schema_version: 99"),
        ),
        (
            "300 beside a bad guardrail",
            limits("{hook_timeout_seconds: 300}").replace("enabled: true", "enabled: maybe"),
        ),
    ] {
        let bench = Bench::new(text.as_bytes());
        let out = common::released_urzua()
            .args(["harness", "limits"])
            .current_dir(bench.dir())
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let urzuas = v["limits"]["hook_timeout_seconds"].as_u64().unwrap_or(120);
        let log = bench.root.join("log");
        let mut c = bench.kit();
        c.env("AGENT_HARNESS_KIT_LOG", &log);
        bench.answer(
            c,
            &bench.path(),
            &bench.dir(),
            &bench.payload("an ordinary file"),
        );
        let line: Value = serde_json::from_str(&std::fs::read_to_string(&log).unwrap()).unwrap();
        assert_eq!(line["budget_s"], urzuas - 15, "{name}");
    }
}
