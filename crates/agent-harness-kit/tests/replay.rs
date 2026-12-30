//! The replay: the same payload through the kit and through urzua's own hook,
//! and a comparison of the two. Two sources: `captured.json` holds the payloads
//! urzua's own edit-hook tests send (release 0.5.2), each with the small
//! repository it was sent in; and the last 500 commits of urzua that touch a
//! record, one edited record of each, at the commit before.
//!
//! Outputs must be equal byte for byte, but for a refusal the kit words itself:
//! it is shorter on purpose, so it is counted apart, the decision must agree, and
//! the short text must hold the cause and what urzua says to do ([`left_out`]).

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

/// What one payload came to.
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Outcome {
    Same,
    WordingOnly,
    Different(String),
}

#[derive(Default)]
struct Tally {
    examined: usize,
    judged: usize,
    on_records: usize,
    same: usize,
    wording: usize,
    decisions: BTreeMap<String, usize>,
    relayed: BTreeMap<String, usize>,
    different: Vec<String>,
}

impl Tally {
    fn add(&mut self, name: &str, log: &Value, outcome: Outcome) {
        self.examined += 1;
        *self
            .decisions
            .entry(log["decision"].as_str().unwrap_or("?").to_string())
            .or_default() += 1;
        if log["route"] == "judge" {
            self.judged += 1;
            self.on_records += usize::from(log["record"] == true);
        } else {
            let why = log["why"].as_str().unwrap_or("?").to_string();
            *self.relayed.entry(why).or_default() += 1;
        }
        match outcome {
            Outcome::Same => self.same += 1,
            Outcome::WordingOnly => self.wording += 1,
            Outcome::Different(d) => self.different.push(format!("{name}: {d}")),
        }
    }

    /// Prints the counts, and fails on a difference or on too few payloads.
    fn close(&self, source: &str, floors: [usize; 3]) {
        println!(
            "replay of {source}: {} payloads examined, {} judged by `urzua judge` ({} on records); {} the same byte for byte, {} refusals that differ in wording only, {} unexplained differences\n  decisions: {:?}\n  answered by urzua's own hook or by the kit alone, by reason: {:#?}",
            self.examined, self.judged, self.on_records, self.same, self.wording,
            self.different.len(), self.decisions, self.relayed
        );
        assert!(
            self.different.is_empty(),
            "unexplained differences:\n{}",
            self.different.join("\n")
        );
        let counts = [self.examined, self.judged, self.on_records];
        assert!(
            counts.iter().zip(floors).all(|(n, floor)| *n >= floor),
            "too few payloads: {counts:?} examined, judged and on records, under the floors {floors:?}"
        );
    }
}

/// How both hooks are run for one payload.
struct Session {
    cwd: PathBuf,
    project: String,
    bin: PathBuf,
    env: Vec<(&'static str, String)>,
}

impl Session {
    fn command(&self, mut c: Command) -> Command {
        let path = common::test_path();
        let dirs = std::iter::once(self.bin.clone()).chain(std::env::split_paths(&path));
        c.current_dir(&self.cwd)
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .env("CLAUDE_PROJECT_DIR", &self.project)
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        c
    }

    fn run(&self, c: Command, stdin: &str) -> String {
        let out = common::with_stdin(&mut self.command(c), stdin.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(common::said(out.stdout)).unwrap()
    }

    /// The kit's log line for `payload`, and how its answer compares.
    fn compare(&self, payload: &str) -> (Value, Outcome) {
        let log = self.bin.join("log");
        let _ = std::fs::remove_file(&log);
        let mut kit = common::kit();
        kit.args(["hook", "claude-code", "edit"])
            .env("AGENT_HARNESS_KIT_LOG", &log);
        let ours = self.run(kit, payload);
        let line: Value = serde_json::from_str(&std::fs::read_to_string(&log).unwrap()).unwrap();
        let mut own = common::released_urzua();
        own.args(["harness", "hook", "claude-code", "edit"]);
        let theirs = self.run(own, payload);
        let outcome = self.outcome(payload, &line, &ours, &theirs);
        (line, outcome)
    }

    fn outcome(&self, payload: &str, line: &Value, ours: &str, theirs: &str) -> Outcome {
        let judged = line["route"] == "judge";
        if judged {
            let neutral = self.neutral_verdict(payload);
            if neutral.as_ref().is_some_and(|n| *n != line["verdict"]) {
                return Outcome::Different(format!(
                    "the kit's verdict is {}, urzua's is {neutral:?}",
                    line["verdict"]
                ));
            }
        }
        if ours == theirs || (!judged && without_nonces(ours) == without_nonces(theirs)) {
            Outcome::Same
        } else if judged && [ours, theirs].iter().all(|o| decision(o) == "deny") {
            match left_out(&reason(theirs), &reason(ours)) {
                None => Outcome::WordingOnly,
                Some(lost) => {
                    Outcome::Different(format!("the refusal leaves out {lost:?}: {}", reason(ours)))
                }
            }
        } else {
            Outcome::Different(format!("the kit ({line}) says {ours} and urzua {theirs}"))
        }
    }

    /// The verdict of `urzua harness run edit` for a Write or an Edit, built as
    /// urzua's own adapter builds it; `None` for the other tools.
    fn neutral_verdict(&self, payload: &str) -> Option<Value> {
        let p: Value = serde_json::from_str(payload).unwrap();
        let input = &p["tool_input"];
        let path = input["file_path"].as_str()?;
        let content = match p["tool_name"].as_str()? {
            "Write" => input["content"].as_str().unwrap_or("").to_string(),
            "Edit" if input["replace_all"] != true => {
                let (old, new) = (input["old_string"].as_str()?, input["new_string"].as_str()?);
                std::fs::read_to_string(path).ok()?.replacen(old, new, 1)
            }
            _ => return None,
        };
        let subagent = p["agent_id"].as_str().is_some_and(|a| !a.is_empty());
        let request = json!({
            "event": "edit", "tool": p["tool_name"], "paths": [path], "content": content,
            "actor": "agent", "cwd": p["cwd"], "project_dir": self.project,
            "ask": {"available": p["permission_mode"] == "default" && !subagent, "why_not": "", "question": false},
        });
        let mut run = common::released_urzua();
        run.args(["harness", "run", "edit"]);
        let out = common::with_stdin(&mut self.command(run), request.to_string().as_bytes());
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        Some(v["verdict"].clone())
    }
}

fn decision(stdout: &str) -> String {
    let v: Value = serde_json::from_str(stdout).unwrap_or_default();
    let d = &v["hookSpecificOutput"]["permissionDecision"];
    d.as_str().unwrap_or("none").to_string()
}

fn reason(stdout: &str) -> String {
    let v: Value = serde_json::from_str(stdout).unwrap_or_default();
    let d = &v["hookSpecificOutput"]["permissionDecisionReason"];
    d.as_str().unwrap_or("").to_string()
}

/// What the kit's `short` refusal lost of urzua's `full` one, or `None`. It must
/// hold the cause and the next step of one finding, and one with a command where
/// urzua names any; a refusal by a gate or a protected path, which lists no
/// finding, must name the file and the group, and say who can make the change.
fn left_out(full: &str, short: &str) -> Option<String> {
    let listed = full.split("\nFix the record").next().unwrap_or("");
    let findings: Vec<&str> = listed
        .lines()
        .filter(|l| l.starts_with("  "))
        .filter_map(|l| l.split_once(": [")?.1.split_once("] "))
        .map(|(_, message)| message)
        .collect();
    let lost = |parts: Vec<String>| {
        let short = short.to_lowercase();
        parts
            .into_iter()
            .find(|p| !short.contains(&p.trim().to_lowercase()))
    };
    if findings.is_empty() {
        if !["a person", "both groups approve"]
            .iter()
            .any(|w| short.contains(w))
        {
            return Some("who can make the change".to_string());
        }
        let mut parts = Vec::new();
        let words = || full.split_whitespace();
        let after = |mark: &str| words().skip_while(|w| *w != mark).nth(1);
        parts.extend(
            after("refused.")
                .filter(|w| w.contains('/'))
                .map(str::to_string),
        );
        if full.starts_with("urzua harness (acceptance)") {
            let group = full.split("by '").nth(1).and_then(|g| g.split('\'').next());
            parts.extend(group.map(|g| format!("'{g}'")));
        }
        return lost(parts);
    }
    let named: Vec<&&str> = findings.iter().filter(|m| command(m).is_some()).collect();
    let must = if named.is_empty() {
        findings.iter().collect()
    } else {
        named
    };
    let mut losses = must.into_iter().map(|m| lost(cause_and_step(m)));
    let first = losses.next()?;
    if first.is_none() || losses.any(|l| l.is_none()) {
        None
    } else {
        first
    }
}

/// The first command urzua names in a finding's message, outside a record's text.
fn command(message: &str) -> Option<&str> {
    let (from, _) = message
        .match_indices("`urzua ")
        .find(|(at, _)| message[..*at].matches('"').count() % 2 == 0)?;
    let len = message[from + 1..].find('`')?;
    Some(&message[from..from + len + 2])
}

/// The words of a finding that its short text must hold: what the message says
/// around each quoted text up to its first clause's end, and then its command or,
/// where it names none, its last clause. A clause that begins as the message does
/// is another cause, not a step.
fn cause_and_step(message: &str) -> Vec<String> {
    let message = message.trim_end_matches('.');
    let mut around = Vec::new();
    for piece in message.split('"').step_by(2) {
        let ends = [piece.find("; "), piece.find(". ")];
        let end = ends.into_iter().flatten().min();
        // A long name in backticks is shortened too.
        around.extend(piece[..end.unwrap_or(piece.len())].split('`').step_by(2));
        if end.is_some() {
            break;
        }
    }
    let first_word = |t: &str| t.split(' ').next().map(str::to_string);
    let last = message.rsplit_once("; ").map(|(_, last)| last);
    let last = last.filter(|l| !l.contains('"') && first_word(l) != first_word(message));
    around.extend(command(message).or(last));
    around.into_iter().map(str::to_string).collect()
}

/// `text` without the random ids of urzua's in-session question.
fn without_nonces(text: &str) -> String {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !(w.len() == 12 && w.chars().all(|c| c.is_ascii_hexdigit())))
        .collect::<Vec<_>>()
        .join(" ")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// Runs `work` on every item, on every core.
fn on_all_cores<T: Sync>(items: &[T], work: impl Fn(usize, &T) + Sync) {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|s| {
        for worker in 0..workers {
            let (next, work) = (&next, &work);
            s.spawn(move || {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    work(worker, item);
                }
            });
        }
    });
}

/// The repository a captured payload was sent in, rebuilt at `at`.
fn build(at: &Path, tree: &Value, filled: &dyn Fn(&str) -> String) {
    std::fs::create_dir_all(at).unwrap();
    let place = |rel: &str| {
        let p = at.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    };
    for (rel, text) in tree["files"].as_object().unwrap() {
        std::fs::write(place(rel), filled(text.as_str().unwrap())).unwrap();
    }
    for (rel, to) in tree["links"].as_object().unwrap() {
        std::os::unix::fs::symlink(filled(to.as_str().unwrap()), place(rel)).unwrap();
    }
    let repos = tree["repos"].as_array().unwrap();
    for repo in repos {
        let dir = at.join(repo[0].as_str().unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.name", repo[1].as_str().unwrap()]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
    }
}

#[test]
fn the_payloads_of_urzuas_own_tests_get_the_same_answer() {
    let corpus: Value = serde_json::from_str(include_str!("replay/captured.json")).unwrap();
    let cases = corpus["cases"].as_array().unwrap();
    let tally = Mutex::new(Tally::default());
    on_all_cores(cases, |_, case| {
        let root = common::TempDir::new("urzua-kit-replay");
        let trees = case["trees"].as_array().unwrap();
        let filled = |text: &str| {
            (0..trees.len()).fold(text.to_string(), |t, i| {
                t.replace(
                    &format!("$ROOT{i}"),
                    &root.join(i.to_string()).to_string_lossy(),
                )
            })
        };
        for (i, tree) in trees.iter().enumerate() {
            let tree = &corpus["trees"][tree.as_u64().unwrap() as usize];
            build(&root.join(i.to_string()), tree, &filled);
        }
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        if let Some(login) = case["gh"].as_str() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(bin.join("gh"), format!("#!/bin/sh\necho '{login}'\n")).unwrap();
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join("gh"), mode).unwrap();
        }
        let field = |key: &str| filled(case[key].as_str().unwrap_or(""));
        let env = [
            ("URZUA_HOOK_OVERRIDE", "override"),
            ("GIT_DIR", "git_dir"),
            ("HOME", "home"),
        ]
        .into_iter()
        .filter(|(_, key)| case[*key].is_string())
        .map(|(name, key)| (name, field(key)))
        .collect();
        let session = Session {
            cwd: PathBuf::from(field("cwd")),
            project: field("project"),
            bin,
            env,
        };
        // The capture holds files, so a directory that held none is made here.
        std::fs::create_dir_all(&session.cwd).unwrap();
        let payload = field("payload");
        let (line, outcome) = session.compare(&payload);
        tally.lock().unwrap().add(&payload, &line, outcome);
    });
    tally
        .into_inner()
        .unwrap()
        .close("the captured payloads", CAPTURED_FLOORS);
}

/// The least the captured payloads must come to: examined, judged, on records.
const CAPTURED_FLOORS: [usize; 3] = [380, 160, 65];

/// The directories of urzua's record types.
const RECORDS: [&str; 7] = [
    "docs/adr",
    "docs/rfc",
    "docs/specs",
    "docs/milestones",
    "docs/bugs",
    "docs/waiver",
    "docs/conditions",
];
const COMMITS: usize = 500;

/// Needs `KIT_REPLAY_REPO`, a full clone of urzuahq/urzua. `KIT_REPLAY_SHARD`,
/// `i/n`, takes every n-th commit from the i-th.
#[test]
#[ignore = "needs a clone of urzuahq/urzua in KIT_REPLAY_REPO"]
fn the_record_edits_of_urzuas_history_get_the_same_answer() {
    let source = std::env::var("KIT_REPLAY_REPO").expect("KIT_REPLAY_REPO names no clone");
    let shard = std::env::var("KIT_REPLAY_SHARD").unwrap_or("1/1".to_string());
    let (i, n) = shard.split_once('/').expect("KIT_REPLAY_SHARD is i/n");
    let (i, n): (usize, usize) = (i.parse().unwrap(), n.parse().unwrap());
    let count = COMMITS.to_string();
    let mut log = vec!["log", "--no-merges", "--format=%H", "-n", &count, "--"];
    log.extend(RECORDS);
    let commits = git(Path::new(&source), &log);
    let commits: Vec<&str> = commits.lines().collect();
    assert_eq!(commits.len(), COMMITS, "the clone is not a full one");
    let mine: Vec<(usize, &str)> = commits
        .into_iter()
        .enumerate()
        .skip(i - 1)
        .step_by(n)
        .collect();
    let root = common::TempDir::new("urzua-kit-history");
    let tally = Mutex::new(Tally::default());
    on_all_cores(&mine, |worker, (at, commit)| {
        let repo = root.join(worker.to_string());
        if !repo.exists() {
            let to = repo.to_string_lossy().to_string();
            git(&root, &["clone", "-q", "--shared", "-n", &source, &to]);
        }
        let Some((file, payload)) = edit_of(&repo, commit, *at) else {
            return;
        };
        let bin = root.join(format!("bin-{worker}"));
        std::fs::create_dir_all(&bin).unwrap();
        let session = Session {
            cwd: repo.clone(),
            project: repo.to_string_lossy().to_string(),
            bin,
            env: Vec::new(),
        };
        let (line, outcome) = session.compare(&payload);
        let name = format!("{commit} {file}");
        tally.lock().unwrap().add(&name, &line, outcome);
    });
    let floor = mine.len() * 9 / 10;
    let source = format!("urzua's history, shard {shard}");
    tally
        .into_inner()
        .unwrap()
        .close(&source, [floor, mine.len() / 2, mine.len() / 2]);
}

/// One record `commit` writes, as an agent's edit of the tree before it: a
/// Write of a record it adds, an Edit of the lines it changes in another.
fn edit_of(repo: &Path, commit: &str, at: usize) -> Option<(String, String)> {
    let parent = format!("{commit}^");
    let mut diff = vec![
        "diff",
        "--name-only",
        "--no-renames",
        "--diff-filter=AM",
        &parent,
        commit,
        "--",
    ];
    diff.extend(RECORDS);
    let files = git(repo, &diff);
    let files: Vec<&str> = files.lines().filter(|f| f.ends_with(".md")).collect();
    let file = *files.get(at % files.len().max(1))?;
    git(repo, &["checkout", "-q", "-f", "--detach", &parent]);
    let after = git(repo, &["show", &format!("{commit}:{file}")]);
    let path = repo.join(file);
    let (tool, input) = match std::fs::read_to_string(&path) {
        Err(_) => ("Write", json!({"file_path": path, "content": after})),
        Ok(before) => {
            let (old, new) = changed_lines(&before, &after);
            (
                "Edit",
                json!({"file_path": path, "old_string": old, "new_string": new}),
            )
        }
    };
    let payload = json!({
        "tool_name": tool, "tool_input": input, "cwd": repo, "permission_mode": "default",
    });
    Some((file.to_string(), payload.to_string()))
}

/// The smallest run of whole lines that turns `before` into `after` and occurs
/// once in `before`, else both texts whole.
fn changed_lines<'a>(before: &'a str, after: &'a str) -> (&'a str, &'a str) {
    let same = |a: &mut dyn Iterator<Item = &'a str>, b: &mut dyn Iterator<Item = &'a str>| {
        a.zip(b)
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len())
            .sum::<usize>()
    };
    let head = same(
        &mut before.split_inclusive('\n'),
        &mut after.split_inclusive('\n'),
    );
    let (b, a) = (&before[head..], &after[head..]);
    let tail = same(
        &mut b.split_inclusive('\n').rev(),
        &mut a.split_inclusive('\n').rev(),
    );
    let (old, new) = (&b[..b.len() - tail], &a[..a.len() - tail]);
    if !old.is_empty() && before.matches(old).count() == 1 {
        (old, new)
    } else {
        (before, after)
    }
}

#[test]
fn a_planted_difference_is_told_from_a_difference_in_wording() {
    let session = Session {
        cwd: PathBuf::from("/"),
        project: String::new(),
        bin: PathBuf::from("/"),
        env: Vec::new(),
    };
    let deny = |why: &str| {
        json!({"hookSpecificOutput": {"permissionDecision": "deny", "permissionDecisionReason": why}})
            .to_string()
    };
    let mcp = json!({"tool_name": "mcp__x__write", "tool_input": {}}).to_string();
    let judged = json!({"route": "judge"});
    let of = |line: &Value, ours: &str, theirs: &str| session.outcome(&mcp, line, ours, theirs);
    assert_eq!(of(&judged, "", ""), Outcome::Same);
    assert_eq!(
        of(&judged, &deny("a person"), &deny("b")),
        Outcome::WordingOnly
    );
    for (line, ours, theirs) in [
        (&judged, String::new(), deny("b")),
        (&judged, deny("a"), String::new()),
        (&json!({"route": "urzua-harness"}), deny("a"), deny("b")),
    ] {
        assert!(matches!(of(line, &ours, &theirs), Outcome::Different(_)));
    }
}

#[test]
fn a_short_refusal_that_loses_the_cause_or_the_step_is_a_difference() {
    let finding = |message: &str| {
        format!("urzua harness (editor-hook): blocked. urzua reports errors this edit introduced:\n  docs/a.md:3: [a.rule] {message}\nFix the record as the findings say.")
    };
    let item = "a text ".repeat(40);
    let cases = [
        // What version 0.1 said, and what this one does, of the same finding.
        (
            finding(&format!("MILE-1 is Done but Done means item 1 \"{item}\" is unresolved: no evidence clause; MILE-1 is Done but Done means item 2 \"x\" is unresolved: no evidence clause")),
            format!("urzua refused this edit to docs/a.md: MILE-1 is Done but Done means item 1 \"{}.... Fix that in your edit and try again.", &item[..150]),
            "urzua refused this edit: MILE-1 is Done but Done means item 1 \"a text...a text\" is unresolved: no evidence clause. Set 'Status' to 'Planned' in your edit, then try again.",
        ),
        (
            finding("the body differs at line 3: the section `## A` changed: \"asked \"Keep the\" became \"It\"; add an amendment section or a revision-log row instead of editing what was decided"),
            "urzua refused this edit to docs/a.md: the body differs at line 3: the section `## A` changed: \"asked \"Keep the\" became \"It\". Fix that in your edit and try again.".to_string(),
            "urzua refused this edit: the body differs at line 3: the section `## A` changed: \"asked \"Keep the\" became \"It\". Add an amendment section or a revision-log row instead of editing what was decided, then try again.",
        ),
        (
            finding("the pin on 'a' changed from 1 to 2 with no row the pinning tools write for that change; put the merge base's pin back, then re-pin with `urzua fix --rebaseline --apply`"),
            "urzua refused this edit to docs/a.md: the pin on 'a' changed from 1 to 2 with no row the pinning tools write for that change. Fix that in your edit and try again.".to_string(),
            "urzua refused this edit: the pin on 'a' changed from 1 to 2 with no row the pinning tools write for that change. Put the merge base's pin back, then re-pin with `urzua fix --rebaseline --apply`, then try again.",
        ),
    ];
    for (full, before, after) in cases {
        assert!(left_out(&full, &before).is_some(), "{before}");
        assert_eq!(left_out(&full, after), None, "{full}");
    }
}
