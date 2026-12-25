//! `agent-harness-kit hook <adapter> <event>`: the host's hook event on stdin,
//! its answer on stdout. An edit that is one whole file inside the session's
//! repository is judged by `urzua judge`; any other goes unchanged to urzua's
//! own hook, whose answer is relayed byte for byte.

mod claude_code;
mod file;
mod hook_json;
mod log;
mod place;
mod refusal;
mod shadow;
mod urzua;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};

use claude_code::{Call, Edit, Payload};
use urzua::{Fail, Kind, Urzua};

pub use claude_code::PROJECT_ENV;
pub const LOG_ENV: &str = "AGENT_HARNESS_KIT_LOG";
pub const OVERRIDE_ENV: &str = "URZUA_HOOK_OVERRIDE";

/// `harness.limits.hook_timeout_seconds` when the configuration sets none.
const TIMEOUT: u64 = 120;
/// What is left of the host's own timeout to print a refusal in: past it the
/// host lets the edit through.
const MARGIN: u64 = 15;

pub fn handles(adapter: &str, event: &str) -> bool {
    adapter == claude_code::NAME && claude_code::EVENTS.contains(&event)
}

/// Judges the edit on stdin and prints the host's answer, then logs it: the
/// answer never waits for the log.
pub fn run() {
    let payload = stdin();
    let started = Instant::now();
    let answered = guarded(|| {
        let hook = Hook::new(&payload);
        let answer = hook.answer(&payload);
        (hook, answer)
    });
    let (hook, answer) = match answered {
        Some((hook, answer)) => (Some(hook), answer),
        None => (None, panicked()),
    };
    let mut stdout = std::io::stdout();
    let _ = stdout
        .write_all(&answer.stdout)
        .and_then(|()| stdout.flush());
    let log = std::env::var_os(LOG_ENV).filter(|f| !f.is_empty());
    guarded(|| {
        if let Some(file) = log {
            let hook = hook.as_ref();
            let line = json!({
                "tool": hook.and_then(Hook::tool),
                "path": hook.and_then(Hook::path).map(log::path_hash),
                "route": answer.route, "why": answer.why, "failed": answer.failed,
                "verdict": answer.verdict,
                "decision": claude_code::decision(&answer.stdout), "record": answer.record,
                "detail": answer.detail,
                "budget_s": hook.map(|h| h.budget.as_secs()), "ms": started.elapsed().as_millis() as u64,
            });
            log::append(Path::new(&file), "edit answered", line);
        }
    });
}

fn panicked() -> Answer {
    failed("the kit panicked", claude_code::deny("agent-harness-kit failed, so nobody judged this edit and it is refused. Try the edit again, and report it if it fails twice."))
}

/// Compares the kit with urzua's own hook on the edit on stdin; says nothing.
pub fn shadow(file: &Path) {
    let payload = stdin();
    guarded(|| shadow::compare(file, &payload));
}

fn stdin() -> Vec<u8> {
    let mut payload = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut payload);
    payload
}

/// `f`'s result, or `None` when it panicked, with nothing on stderr.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::set_hook(Box::new(|_| {}));
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

fn overridden() -> bool {
    std::env::var(OVERRIDE_ENV).is_ok_and(|n| !n.trim().is_empty())
}

struct Answer {
    /// `judge`, `urzua-harness`, or `kit` for an answer the kit gave by itself.
    route: &'static str,
    why: &'static str,
    /// Whether that answer stands in for a verdict that never came.
    failed: bool,
    stdout: Vec<u8>,
    /// urzua's own word for the verdict, on the `judge` route.
    verdict: Option<String>,
    record: Option<bool>,
    detail: Option<String>,
}

/// An answer the kit gives by itself.
fn own(why: &'static str, stdout: String) -> Answer {
    Answer {
        route: "kit",
        why,
        failed: false,
        stdout: stdout.into_bytes(),
        verdict: None,
        record: None,
        detail: None,
    }
}

fn failed(why: &'static str, stdout: String) -> Answer {
    Answer {
        failed: true,
        ..own(why, stdout)
    }
}

struct Hook {
    payload: Payload,
    /// The session's directories: its project, or the hook's own where the host
    /// names none, and the payload's.
    dirs: Vec<PathBuf>,
    /// How long the host lets the hook take, less the margin.
    budget: Duration,
    deadline: Instant,
}

impl Hook {
    fn new(payload: &[u8]) -> Hook {
        let started = Instant::now();
        let payload = claude_code::read(payload);
        let here = std::env::current_dir().unwrap_or_default();
        let mut dirs = match place::project() {
            place::Project::Named(d) => vec![d],
            place::Project::Unnamed => vec![here.clone()],
            place::Project::Ungoverned => Vec::new(),
        };
        let budget = budget(dirs.first().unwrap_or(&here), started);
        dirs.extend(payload.cwd.iter().map(PathBuf::from));
        Hook {
            payload,
            dirs,
            budget,
            deadline: started + budget,
        }
    }

    /// The directory a relative path is read from.
    fn base(&self) -> PathBuf {
        let last = self.dirs.last().cloned();
        last.or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    fn tool(&self) -> Option<&str> {
        self.payload.tool.as_deref()
    }

    fn paths(&self) -> Vec<&str> {
        match &self.payload.call {
            Call::Nothing => Vec::new(),
            Call::Unplaced { paths, .. } => paths.iter().map(String::as_str).collect(),
            Call::Whole(edit) => vec![&edit.path],
        }
    }

    fn path(&self) -> Option<&str> {
        self.paths().first().copied()
    }

    fn writes_nothing(&self) -> bool {
        matches!(self.payload.call, Call::Nothing)
    }

    /// Whether the kit finds no file in the call, so there is no edit to log.
    fn names_no_file(&self) -> bool {
        match &self.payload.call {
            Call::Nothing => true,
            Call::Unplaced { paths, loud, .. } => paths.is_empty() && !loud,
            Call::Whole(_) => false,
        }
    }

    fn path_judge(&self) -> bool {
        place::path_judge(&self.dirs, &self.base(), &self.paths())
    }

    fn unjudged(&self) -> place::Unjudged {
        let mut dirs = self.dirs.clone();
        dirs.extend(std::env::current_dir());
        place::unjudged(&dirs, &self.base(), &self.paths())
    }

    fn governed(&self) -> bool {
        self.unjudged() != place::Unjudged::NotGoverned
    }

    fn answer(&self, payload: &[u8]) -> Answer {
        if self.writes_nothing() {
            return own("the tool is not one that edits", String::new());
        }
        let Some(urzua) = Urzua::find(self.deadline) else {
            return self.absent();
        };
        self.ask_urzua(&urzua, payload).unwrap_or_else(|_| {
            failed(
                "the deadline passed",
                claude_code::deny("urzua did not answer in time, so nobody judged this edit and it is refused. Try the edit again."),
            )
        })
    }

    /// There is no urzua to run: the edit goes ahead with a report (urzua
    /// ADR-114), and says nothing where no configuration governs it.
    fn absent(&self) -> Answer {
        if !self.governed() {
            return own("no configuration governs the edit", String::new());
        }
        let report = crate::cli::not_run("environment", "urzua harness: the editor hook could NOT run (urzua is not on PATH), so this edit was NOT judged and goes ahead; CI will judge the change. Install or upgrade urzua, then run: urzua harness status");
        failed(
            "urzua is not on PATH",
            claude_code::system_message(&report.to_string()),
        )
    }

    /// The answer of `judge` or of urzua's own hook. Whatever fails before that
    /// hook, the hook is asked; the one error is a deadline that passed.
    fn ask_urzua(&self, urzua: &Urzua, payload: &[u8]) -> Result<Answer, PastDeadline> {
        let why = match self.whole_file() {
            Err(why) if self.names_no_file() => why,
            whole => match urzua.kind() {
                Err(_) => return Err(PastDeadline),
                Ok(Kind::TooOld(version)) => return Ok(self.too_old(urzua.path(), &version)),
                Ok(Kind::Unknown) => "urzua describe did not say what it can do",
                Ok(Kind::Judges) => match whole.map(|w| self.judged(urzua, w)) {
                    Ok(Ok(answer)) => return Ok(answer),
                    Ok(Err(NoAnswer::PastDeadline)) => return Err(PastDeadline),
                    Ok(Err(NoAnswer::Because(why))) | Err(why) => why,
                },
            },
        };
        match urzua.own_hook(payload) {
            Ok(out) if out.code == 0 && answers(&out.stdout) => Ok(Answer {
                route: "urzua-harness",
                stdout: out.stdout,
                ..own(why, String::new())
            }),
            Err(Fail::TimedOut) => Err(PastDeadline),
            _ => Ok(self.no_verdict()),
        }
    }

    /// There is an urzua, and neither `judge` nor its own hook gave a verdict: the
    /// configuration decides, as in urzua's hook when its engine is dead. A call
    /// that names no file is then silent there, and here.
    fn no_verdict(&self) -> Answer {
        if self.names_no_file() {
            return failed("urzua gave no verdict", String::new());
        }
        let loud = !matches!(self.payload.call, Call::Unplaced { loud: false, .. });
        let stdout = match self.unjudged() {
            place::Unjudged::Closed => claude_code::deny("urzua did NOT judge this edit, and the configuration does not surely let an unjudged edit through. Try the edit again, and ask a person to make it outside the agent harness if it fails twice."),
            place::Unjudged::Open if loud => claude_code::note("urzua harness: urzua did NOT judge this edit (it gave no verdict). The configuration lets it through; run 'urzua check' before committing, and `urzua harness status`."),
            _ => String::new(),
        };
        failed("urzua gave no verdict", stdout)
    }

    fn too_old(&self, path: &Path, version: &str) -> Answer {
        if !self.governed() {
            return own("no configuration governs the edit", String::new());
        }
        own(
            "urzua is too old",
            claude_code::deny(&format!(
                "The urzua found first on PATH, {} (version {version}), cannot judge an edit for agent-harness-kit, which needs {} or later. Ask a person to update it or put a newer urzua first on PATH.",
                path.display(),
                urzua::NEEDED
            )),
        )
    }

    /// The edit as `urzua judge` can take it, or why it cannot.
    fn whole_file(&self) -> Result<Whole<'_>, &'static str> {
        let edit = match &self.payload.call {
            Call::Whole(edit) => edit,
            Call::Unplaced { why, .. } => return Err(why),
            Call::Nothing => return Err("the call writes no file"),
        };
        if overridden() {
            return Err("an override is set");
        }
        if place::git_is_steered() {
            return Err("the environment points git at a repository");
        }
        if !urzua::path_is_absolute() {
            return Err("PATH has an entry that is not absolute");
        }
        let root = place::session_root(&self.dirs, self.deadline)
            .ok_or("the session is not in one governed repository")?;
        let rel = place::inside(&root, &edit.path)
            .ok_or("the file is not written plainly inside the session's repository")?;
        let settings = place::settings(&root).ok_or("the configuration cannot be read")?;
        if settings.path_judge {
            return Err("a protected-paths judge is configured");
        }
        Ok(Whole {
            edit,
            root,
            rel,
            asks: settings.asks,
        })
    }

    /// The host's answer from `urzua judge`, or why there is none.
    fn judged(&self, urzua: &Urzua, whole: Whole<'_>) -> Result<Answer, NoAnswer> {
        let report = match urzua.judge(&whole.query(), &whole.root) {
            Ok(Some(report)) => report,
            Ok(None) => return Err(NoAnswer::Because("urzua judge did not judge it")),
            Err(Fail::TimedOut) => return Err(NoAnswer::PastDeadline),
            Err(_) => return Err(NoAnswer::Because("urzua judge did not finish")),
        };
        let stdout = whole.answer(&report).map_err(NoAnswer::Because)?;
        let verdict = &report["harness_verdict"];
        let text = |key: &str| verdict[key].as_str().map(str::to_string);
        Ok(Answer {
            route: "judge",
            verdict: text("verdict"),
            record: report["examined"]["records"].as_u64().map(|n| n > 0),
            detail: text("message").filter(|m| !m.is_empty()),
            ..own("one whole file in the session's repository", stdout)
        })
    }
}

struct PastDeadline;

/// Why `judge` gave the host no answer.
enum NoAnswer {
    PastDeadline,
    Because(&'static str),
}

/// The hook's time for the session of `dir`: urzua's own reading of
/// `harness.limits.hook_timeout_seconds`, less the margin. It uses its default
/// for a value or a configuration it does not accept, so it is asked, and only
/// where the configuration names the setting.
fn budget(dir: &Path, started: Instant) -> Duration {
    let default = Duration::from_secs(TIMEOUT - MARGIN);
    let named = dir.ancestors().any(place::names_a_timeout);
    let urzua = Urzua::find(started + default).filter(|_| named);
    let read = urzua.and_then(|u| u.hook_timeout(dir));
    read.map_or(default, |s| Duration::from_secs(s.saturating_sub(MARGIN)))
}

/// Whether a hook's stdout is one: nothing, or one JSON object.
fn answers(stdout: &[u8]) -> bool {
    stdout.is_empty() || serde_json::from_slice::<Value>(stdout).is_ok_and(|v| v.is_object())
}

/// One edit `urzua judge` can take.
struct Whole<'a> {
    edit: &'a Edit,
    root: PathBuf,
    rel: String,
    asks: bool,
}

impl Whole<'_> {
    fn query(&self) -> Value {
        let content = base64::engine::general_purpose::STANDARD.encode(&self.edit.content);
        let mut query = json!({
            "schema": 1, "query": "judge", "base": null, "person": null, "actor": "agent",
            "paths": [{"path": self.rel, "content": content}],
        });
        if let Some(ask) = &self.edit.ask {
            query["ask"] = json!({
                "available": ask.why_not.is_none(),
                "why_not": ask.why_not.unwrap_or_default(),
            });
        }
        query
    }

    /// Read from `harness_verdict`, never from `verdict.kind`: the query names
    /// no person, and `kind` turns every `ask` without one into a refusal.
    fn answer(&self, report: &Value) -> Result<String, &'static str> {
        let verdict = &report["harness_verdict"];
        let text = |key: &str| verdict[key].as_str().unwrap_or("");
        let said = |message: &str, show: fn(&str) -> String| {
            Ok(if message.is_empty() {
                String::new()
            } else {
                show(message)
            })
        };
        match text("verdict") {
            "ask" => claude_code::ask(self.edit, text("message"), text("content"))
                .map_err(|_| "the edit cannot carry its receipt"),
            "block" => {
                if self.goes_to_the_question(report) {
                    return Err("the person is asked through the question tool");
                }
                refusal::text(report, self)
                    .map(|t| claude_code::deny(&t))
                    .ok_or("the refusal is one the kit has no words for")
            }
            "allow" | "allow-with-warnings" if verdict["agent"].is_string() => {
                if text("person").is_empty() {
                    said(text("agent"), claude_code::context)
                } else {
                    said(text("agent"), claude_code::note)
                }
            }
            "allow" | "not-governed" => Ok(String::new()),
            "allow-unjudged" | "allow-with-warnings" => said(text("message"), claude_code::note),
            _ => Err("the verdict is one the kit does not know"),
        }
    }

    /// Whether urzua's own hook would answer this refusal with a question for
    /// the person, which it stores and `judge` does not.
    fn goes_to_the_question(&self, report: &Value) -> bool {
        self.asks
            && report["verdict"]["reasons"][0]["rule"] == "harness.acceptance"
            && self
                .edit
                .ask
                .as_ref()
                .is_some_and(|a| a.why_not.is_some() && a.question)
    }
}
