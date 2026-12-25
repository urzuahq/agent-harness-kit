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
use urzua::{Fail, Urzua};

pub use claude_code::PROJECT_ENV;
pub const LOG_ENV: &str = "AGENT_HARNESS_KIT_LOG";
pub const OVERRIDE_ENV: &str = "URZUA_HOOK_OVERRIDE";

/// `harness.limits.hook_timeout_seconds` when the configuration sets none, and
/// the most it may set.
const TIMEOUT: u64 = 120;
const LONGEST_TIMEOUT: u64 = 600;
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
                "detail": answer.detail, "ms": started.elapsed().as_millis() as u64,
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
    project: Option<PathBuf>,
    /// The payload's directory, else the project.
    cwd: Option<String>,
    /// How long the host lets the hook take, less the margin.
    budget: Duration,
    deadline: Instant,
}

impl Hook {
    fn new(payload: &[u8]) -> Hook {
        let started = Instant::now();
        let payload = claude_code::read(payload);
        let project = place::project(started + Duration::from_secs(TIMEOUT - MARGIN));
        let of_project = project.as_ref().map(|p| p.to_string_lossy().to_string());
        let timeout = project
            .as_deref()
            .and_then(place::settings)
            .and_then(|s| s.timeout)
            .unwrap_or(TIMEOUT);
        let budget = Duration::from_secs(timeout.min(LONGEST_TIMEOUT).saturating_sub(MARGIN));
        Hook {
            cwd: payload.cwd.clone().or(of_project),
            payload,
            project,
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

    fn path_judge(&self) -> bool {
        place::path_judge(self.project.as_deref(), self.cwd.as_deref(), &self.paths())
    }

    fn unjudged(&self) -> place::Unjudged {
        place::unjudged(self.project.as_deref(), self.cwd.as_deref(), &self.paths())
    }

    fn governed(&self) -> bool {
        self.unjudged() != place::Unjudged::NotGoverned
    }

    fn answer(&self, payload: &[u8]) -> Answer {
        if self.writes_nothing() {
            return own("the call writes no file", String::new());
        }
        self.ask_urzua(payload).unwrap_or_else(|fail| match fail {
            Fail::TimedOut => failed(
                "the deadline passed",
                claude_code::deny("urzua did not answer in time, so nobody judged this edit and it is refused. Try the edit again."),
            ),
            Fail::DidNotStart(why) => self.not_run(&why),
            Fail::Killed => self.not_run("urzua was killed"),
        })
    }

    /// Nothing could judge the edit: it goes ahead with a report (urzua
    /// ADR-114), and says nothing where no configuration governs it.
    fn not_run(&self, why: &str) -> Answer {
        if !self.governed() {
            return own("no configuration governs the edit", String::new());
        }
        let report = crate::cli::not_run("environment", &format!("urzua harness: the editor hook could NOT run ({why}), so this edit was NOT judged and goes ahead; CI will judge the change. Install or upgrade urzua, then run: urzua harness status"));
        failed(
            "urzua could not run",
            claude_code::system_message(&report.to_string()),
        )
    }

    fn ask_urzua(&self, payload: &[u8]) -> Result<Answer, Fail> {
        let path = urzua::on_path("urzua")
            .ok_or_else(|| Fail::DidNotStart("urzua is not on PATH".to_string()))?;
        let urzua = Urzua {
            path,
            deadline: self.deadline,
        };
        if let Some(version) = urzua.too_old()? {
            return Ok(self.too_old(&urzua.path, &version));
        }
        let why = match self.whole_file() {
            Ok(whole) => match self.judged(&urzua, whole)? {
                Ok(answer) => return Ok(answer),
                Err(why) => why,
            },
            Err(why) => why,
        };
        match urzua.own_hook(payload) {
            Ok(out) if out.code == 0 && answers(&out.stdout) => Ok(Answer {
                route: "urzua-harness",
                stdout: out.stdout,
                ..own(why, String::new())
            }),
            Err(Fail::TimedOut) => Err(Fail::TimedOut),
            _ => Ok(self.no_verdict()),
        }
    }

    /// urzua started, and neither `judge` nor its own hook gave a verdict: the
    /// configuration decides, as in urzua's hook when its engine is dead.
    fn no_verdict(&self) -> Answer {
        let loud = !matches!(self.payload.call, Call::Unplaced { loud: false, .. });
        let stdout = match self.unjudged() {
            place::Unjudged::Closed => claude_code::deny("urzua did NOT judge this edit, and the configuration does not surely let an unjudged edit through. Try the edit again, and ask a person to make it outside the agent harness if it fails twice."),
            place::Unjudged::Open if loud => claude_code::note("urzua harness: urzua did NOT judge this edit (it started and gave no verdict). The configuration lets it through; run 'urzua check' before committing, and `urzua harness status`."),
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
        let root = place::session_root(self.project.as_deref(), self.cwd.as_deref(), self.deadline)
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

    /// The host's answer from `urzua judge`, or why there is none. Only the
    /// deadline ends the hook here: any other failure is urzua's hook's to answer.
    fn judged(
        &self,
        urzua: &Urzua,
        whole: Whole<'_>,
    ) -> Result<Result<Answer, &'static str>, Fail> {
        let report = match urzua.judge(&whole.query(), &whole.root) {
            Ok(Some(report)) => report,
            Ok(None) => return Ok(Err("urzua judge did not judge it")),
            Err(Fail::DidNotStart(_) | Fail::Killed) => {
                return Ok(Err("urzua judge did not finish"))
            }
            Err(Fail::TimedOut) => return Err(Fail::TimedOut),
        };
        Ok(whole.answer(&report).map(|stdout| {
            let verdict = &report["harness_verdict"];
            let text = |key: &str| verdict[key].as_str().map(str::to_string);
            Answer {
                route: "judge",
                verdict: text("verdict"),
                record: report["examined"]["records"].as_u64().map(|n| n > 0),
                detail: text("message").filter(|m| !m.is_empty()),
                ..own("one whole file in the session's repository", stdout)
            }
        }))
    }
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
