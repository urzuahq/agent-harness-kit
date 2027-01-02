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
pub mod settings;
mod shadow;
mod urzua;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};

use claude_code::{Call, Edit, Payload};
use urzua::{Fail, Kind, Relayed, Urzua};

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

/// What the hook prints when it has nothing to say: an answer the host reads as
/// none, which an empty stdout cannot be told from a kit that failed.
const SILENT: &[u8] = b"{}\n";

/// Judges the edit on stdin and prints the host's answer, then logs it: the
/// answer never waits for the log. False when the answer could not be printed.
pub fn run() -> bool {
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
    let said = match &answer.stdout[..] {
        b"" => SILENT,
        said => said,
    };
    let printed = stdout.write_all(said).and_then(|()| stdout.flush()).is_ok();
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
    printed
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
    /// The session's directories: its project where the host names one with a
    /// configuration, the hook's own, and the payload's.
    dirs: Vec<PathBuf>,
    /// Whether urzua surely reads the project the same way.
    clear: bool,
    /// The directory a relative path is read from.
    base: PathBuf,
    /// How long the host lets the hook take, less the margin.
    budget: Duration,
    deadline: Instant,
}

impl Hook {
    fn new(payload: &[u8]) -> Hook {
        let started = Instant::now();
        let payload = claude_code::read(payload);
        let here = std::env::current_dir().unwrap_or_default();
        let (project, clear) = match place::project() {
            place::Project::Named(d) => (d, true),
            place::Project::None => (here.clone(), true),
            place::Project::Unclear(d) => (d, false),
        };
        let budget = match payload.call {
            Call::Nothing => Duration::from_secs(TIMEOUT - MARGIN),
            _ => budget(&project, started),
        };
        let cwd = payload.cwd.as_ref().map(PathBuf::from);
        let base = cwd.unwrap_or_else(|| project.clone());
        Hook {
            payload,
            dirs: vec![project, here, base.clone()],
            clear,
            base,
            budget,
            deadline: started + budget,
        }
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
        place::path_judge(&self.dirs, &self.base, &self.paths())
    }

    fn unjudged(&self) -> place::Unjudged {
        place::unjudged(&self.dirs, &self.base, &self.paths())
    }

    fn answer(&self, payload: &[u8]) -> Answer {
        if self.writes_nothing() {
            return own("the tool is not one that edits", String::new());
        }
        self.ask_urzua(payload).unwrap_or_else(|_| {
            failed(
                "the deadline passed",
                claude_code::deny("urzua did not answer in time, so nobody judged this edit and it is refused. Try the edit again."),
            )
        })
    }

    /// The answer of `judge`, or of the command urzua's installed hook runs, which
    /// is asked whenever `judge` cannot be or gives none; the one error is a
    /// deadline that passed.
    fn ask_urzua(&self, payload: &[u8]) -> Result<Answer, PastDeadline> {
        let why = match (self.whole_file(), Urzua::plain(self.deadline)) {
            (Err(why), _) if self.names_no_file() => why,
            (_, None) => "it takes a shell to say which urzua runs",
            (whole, Some(urzua)) => match urzua.kind() {
                Err(_) => return Err(PastDeadline),
                Ok(Kind::TooOld(version)) if self.unjudged() != place::Unjudged::NotGoverned => {
                    return Ok(too_old(&urzua.path, &version))
                }
                Ok(Kind::TooOld(_)) => "no configuration governs the edit",
                Ok(Kind::Unknown) => "urzua describe did not say what it can do",
                Ok(Kind::Judges) => match whole.map(|w| self.judged(&urzua, w)) {
                    Ok(Ok(answer)) => return Ok(answer),
                    Ok(Err(NoAnswer::PastDeadline)) => return Err(PastDeadline),
                    Ok(Err(NoAnswer::Because(why))) | Err(why) => why,
                },
            },
        };
        let relayed = urzua::relay(payload, self.deadline).map_err(|_| PastDeadline)?;
        Ok(match relayed {
            Relayed::Answered(stdout) => Answer {
                route: "urzua-harness",
                stdout,
                ..own(why, String::new())
            },
            Relayed::Missing(stdout) => Answer {
                route: "urzua-harness",
                stdout,
                ..failed("urzua is not on PATH", String::new())
            },
            Relayed::Failed => self.no_verdict(),
        })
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
        if !self.clear || place::homes_are_relative() {
            return Err("the environment names a directory urzua may read another way");
        }
        let root = place::one_repository(&self.dirs, Path::new(&edit.path))
            .ok_or("the session and the file are not in one repository with one configuration")?;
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

fn too_old(path: &Path, version: &str) -> Answer {
    own(
        "urzua is too old",
        claude_code::deny(&format!(
            "The urzua found first on PATH, {} (version {version}), cannot judge an edit for agent-harness-kit, which needs {} or later. Ask a person to update it or put a newer urzua first on PATH.",
            path.display(),
            urzua::NEEDED
        )),
    )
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
    let urzua = Urzua::plain(started + default).filter(|_| named);
    let read = urzua.and_then(|u| u.hook_timeout(dir));
    read.map_or(default, |s| Duration::from_secs(s.saturating_sub(MARGIN)))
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
        if quotes_hidden(verdict) {
            return Err("a finding quotes a line break or an invisible character");
        }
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
                let (agent, person) = (text("agent"), !text("person").is_empty());
                if self.is_pass_line(agent, text("path")) {
                    return Ok(claude_code::pass(agent, person));
                }
                match person {
                    true => said(agent, claude_code::note),
                    false => said(agent, claude_code::context),
                }
            }
            "allow" | "not-governed" => Ok(String::new()),
            "allow-unjudged" | "allow-with-warnings" => said(text("message"), claude_code::note),
            _ => Err("the verdict is one the kit does not know"),
        }
    }

    /// Whether `said` is urzua's pass line alone and `path`, which it names, is the
    /// one the agent sent, not one a link led to.
    fn is_pass_line(&self, said: &str, path: &str) -> bool {
        let rest = said.strip_prefix(&format!("urzua: {path}"));
        !path.is_empty()
            && Path::new(&self.edit.path).ends_with(path)
            && !said.contains('\n')
            && rest.is_some_and(|r| r.starts_with([' ', ':']))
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

/// Whether a finding repeats a character that could pass for the report's own line
/// break, or that nobody sees. `judge` gives it as it is; urzua's hook marks it.
fn quotes_hidden(verdict: &Value) -> bool {
    let found = verdict["findings"].as_array().into_iter().flatten();
    found
        .flat_map(|f| [&f["message"], &f["file"]])
        .filter_map(Value::as_str)
        .any(|t| t.contains(claude_code::hidden))
}
