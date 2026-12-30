//! `urzua` as a process, run with JSON on stdin until the hook's deadline: asked
//! directly where every shell would run the same file, and through the very
//! command of its installed hook otherwise.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::claude_code::decision;

/// The first release with the `judge` command.
pub const NEEDED: &str = "0.4.28";
const NEEDED_PARTS: [u64; 3] = [0, 4, 28];

pub enum Fail {
    DidNotStart,
    /// The process died without an exit code.
    Killed,
    TimedOut,
}

/// What an urzua is good for.
pub enum Kind {
    Judges,
    /// It ran and reported this version, which is before [`NEEDED`].
    TooOld(String),
    /// It gave no sure answer.
    Unknown,
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
}

pub struct Urzua {
    pub path: PathBuf,
    deadline: Instant,
}

impl Urzua {
    /// The `urzua` every shell runs here, or `None` where it takes a shell to
    /// say which that is: an entry of `PATH` that is not absolute, no `PATH`,
    /// shell functions in the environment, or no such file.
    pub fn plain(deadline: Instant) -> Option<Urzua> {
        let defines = |name: &std::ffi::OsStr| {
            let name = name.as_encoded_bytes();
            name == b"BASH_ENV" || name.starts_with(b"BASH_FUNC_")
        };
        if std::env::vars_os().any(|(name, _)| defines(&name)) {
            return None;
        }
        let dirs = std::env::var_os("PATH")?;
        let dirs: Vec<PathBuf> = std::env::split_paths(&dirs).collect();
        if !dirs.iter().all(|d| d.is_absolute()) {
            return None;
        }
        let path = dirs.iter().map(|d| d.join("urzua")).find(|p| p.is_file())?;
        Some(Urzua { path, deadline })
    }

    pub fn kind(&self) -> Result<Kind, Fail> {
        let out = match self.run(&["describe"], b"", None) {
            Err(Fail::TimedOut) => return Err(Fail::TimedOut),
            Err(_) => return Ok(Kind::Unknown),
            Ok(out) => out,
        };
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        let judges = doc["commands"]
            .as_array()
            .is_some_and(|cs| cs.iter().any(|c| c["name"] == "judge"));
        if out.code == 0 && judges {
            return Ok(Kind::Judges);
        }
        // A release too old for `judge` may be too old for `describe`.
        let out = match self.run(&["--version"], b"", None) {
            Err(Fail::TimedOut) => return Err(Fail::TimedOut),
            Err(_) => return Ok(Kind::Unknown),
            Ok(out) => out,
        };
        let line = String::from_utf8_lossy(&out.stdout);
        let version = line.trim_end().strip_prefix("urzua ").unwrap_or("");
        let parts: Option<Vec<u64>> = version.split('.').map(|n| n.parse().ok()).collect();
        Ok(match parts {
            Some(p) if out.code == 0 && p.len() == 3 && p[..] < NEEDED_PARTS[..] => {
                Kind::TooOld(version.to_string())
            }
            _ => Kind::Unknown,
        })
    }

    /// `harness.limits.hook_timeout_seconds` as urzua reads it for the
    /// repository of `dir`, or `None` where its hook would use its default.
    pub fn hook_timeout(&self, dir: &Path) -> Option<u64> {
        let out = self.run(&["harness", "limits"], b"", Some(dir)).ok()?;
        let doc: Value = serde_json::from_slice(&out.stdout).ok()?;
        let seconds = doc["limits"]["hook_timeout_seconds"].as_u64()?;
        (out.code == 0).then_some(seconds)
    }

    /// The judge report, or `None` when urzua gave no verdict. `judge` exits 0
    /// or 1 with one, so any other end is a failure whatever it printed.
    pub fn judge(&self, query: &Value, root: &Path) -> Result<Option<Value>, Fail> {
        let out = self.run(&["judge"], query.to_string().as_bytes(), Some(root))?;
        let report: Option<Value> = serde_json::from_slice(&out.stdout).ok();
        Ok(report.filter(|r| {
            matches!(out.code, 0 | 1)
                && r["status"] != "not-run"
                && r["harness_verdict"].is_object()
        }))
    }

    fn run(&self, args: &[&str], stdin: &[u8], cwd: Option<&Path>) -> Result<Output, Fail> {
        let mut command = Command::new(&self.path);
        command.args(args);
        if let Some(d) = cwd {
            command.current_dir(d);
        }
        run(&mut command, stdin, self.deadline)
    }
}

/// The command `urzua harness install` writes for the edit hook. A test holds it
/// to what the installed urzua writes.
pub const INSTALLED: &str = include_str!("installed-hook.sh");

/// The shells a host runs a hook's command with. Which of them this host uses
/// cannot be seen from here.
const SHELLS: [&str; 2] = ["/bin/bash", "/bin/sh"];

/// What the installed hook says when its shell finds no urzua.
const NOT_FOUND: &str = "urzua is not on PATH";

/// What urzua's installed hook does with an edit.
pub enum Relayed {
    Answered(Vec<u8>),
    /// Its shell found no urzua, and this is what it says then.
    Missing(Vec<u8>),
    /// urzua is there and gave no answer.
    Failed,
}

/// Gives the payload to the command urzua's installed hook runs, in a shell and
/// in this environment. The next shell is asked only when one gave no answer, or
/// may read `PATH` another way; of two answers the stricter one stands.
pub fn relay(payload: &[u8], deadline: Instant) -> Result<Relayed, Fail> {
    let plain = Urzua::plain(deadline).is_some();
    let mut answers: Vec<Vec<u8>> = Vec::new();
    let mut missing = None;
    let mut failed = false;
    for shell in SHELLS {
        match installed_hook(shell, payload, deadline) {
            Ok(Relayed::Answered(out)) if plain => return Ok(Relayed::Answered(out)),
            Ok(Relayed::Answered(out)) => answers.push(out),
            Ok(Relayed::Missing(out)) => missing = Some(out),
            Ok(Relayed::Failed) | Err(Fail::Killed) => failed = true,
            Err(Fail::DidNotStart) => {}
            Err(Fail::TimedOut) => return Err(Fail::TimedOut),
        }
    }
    let rank = |out: &Vec<u8>| match decision(out) {
        "refuse" => 0,
        "ask" => 1,
        _ => 2,
    };
    Ok(match (answers.into_iter().min_by_key(rank), missing) {
        (Some(out), _) => Relayed::Answered(out),
        (None, Some(out)) if !failed => Relayed::Missing(out),
        _ => Relayed::Failed,
    })
}

fn installed_hook(shell: &str, payload: &[u8], deadline: Instant) -> Result<Relayed, Fail> {
    // The command sets `w` to the reason when urzua did not answer, and always
    // exits 0. The trap adds it to the output, after a separator.
    let script = format!("unset w; trap 'printf \"\\036%s\" \"${{w-}}\"' EXIT\n{INSTALLED}");
    let out = run(Command::new(shell).args(["-c", &script]), payload, deadline)?;
    let Some(at) = out.stdout.iter().rposition(|b| *b == 0x1e) else {
        return Ok(Relayed::Failed);
    };
    let said = out.stdout[..at].to_vec();
    Ok(match &out.stdout[at + 1..] {
        b"" if answers(&said) => Relayed::Answered(said),
        why if why == NOT_FOUND.as_bytes() => Relayed::Missing(said),
        _ => Relayed::Failed,
    })
}

/// Whether a hook's stdout is one: nothing, or one JSON object.
pub fn answers(stdout: &[u8]) -> bool {
    stdout.is_empty() || serde_json::from_slice::<Value>(stdout).is_ok_and(|v| v.is_object())
}

/// Runs `command` with `stdin` until it ends or `deadline` passes.
pub fn run(command: &mut Command, stdin: &[u8], deadline: Instant) -> Result<Output, Fail> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().map_err(|_| Fail::DidNotStart)?;
    let (mut to, mut from) = (child.stdin.take(), child.stdout.take());
    let input = stdin.to_vec();
    std::thread::spawn(move || {
        if let Some(to) = to.as_mut() {
            let _ = to.write_all(&input);
        }
    });
    let (send, done) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(from) = from.as_mut() {
            let _ = from.read_to_end(&mut bytes);
        }
        let _ = send.send(bytes);
    });
    let left = deadline.saturating_duration_since(Instant::now());
    let read = done.recv_timeout(left).ok();
    while read.is_some() && Instant::now() < deadline {
        if let Some(status) = child.try_wait().map_err(|_| Fail::Killed)? {
            let code = status.code().ok_or(Fail::Killed)?;
            return Ok(Output {
                code,
                stdout: read.unwrap_or_default(),
            });
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    // The whole group: a shell's own children outlive it.
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `kill` reads no memory of this process, and the child is not
        // reaped yet, so its group is still its own.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.wait();
    Err(Fail::TimedOut)
}
