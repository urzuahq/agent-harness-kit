//! `urzua` as a process: found on `PATH`, asked what it can do, and run with
//! JSON on stdin until the hook's deadline.

use std::cell::Cell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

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

/// Every `urzua` a shell might run here: each file of that name on `PATH` this
/// user may execute, in order. Absolute paths, since an entry of `PATH` may be
/// relative and the kit runs urzua in more than one directory.
fn on_path() -> Vec<PathBuf> {
    entries()
        .filter_map(|dir| std::path::absolute(dir.join("urzua")).ok())
        .filter(|p| p.is_file() && executable(p))
        .collect()
}

/// Whether every entry of `PATH` names one directory wherever a program runs.
/// urzua finds `git` and `gh` on it from more than one directory.
pub fn path_is_absolute() -> bool {
    entries().all(|dir| dir.is_absolute())
}

fn entries() -> impl Iterator<Item = PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).collect::<Vec<_>>().into_iter()
}

fn executable(file: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(file.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `name` is a NUL-terminated string that outlives the call.
    unsafe { libc::faccessat(libc::AT_FDCWD, name.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

pub struct Urzua {
    candidates: Vec<PathBuf>,
    /// Which of them ran last.
    ran: Cell<usize>,
    deadline: Instant,
}

impl Urzua {
    /// `None` when there is no urzua on `PATH`.
    pub fn find(deadline: Instant) -> Option<Urzua> {
        let candidates = on_path();
        (!candidates.is_empty()).then_some(Urzua {
            candidates,
            ran: Cell::new(0),
            deadline,
        })
    }

    /// The urzua that answered.
    pub fn path(&self) -> &Path {
        &self.candidates[self.ran.get()]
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

    /// urzua's own hook on the same payload.
    pub fn own_hook(&self, payload: &[u8]) -> Result<Output, Fail> {
        self.run(&["harness", "hook", "claude-code", "edit"], payload, None)
    }

    /// Runs the first urzua that starts: a shell goes on to the next one too when
    /// a file it found cannot be started.
    fn run(&self, args: &[&str], stdin: &[u8], cwd: Option<&Path>) -> Result<Output, Fail> {
        for (n, path) in self.candidates.iter().enumerate() {
            let mut command = Command::new(path);
            command.args(args);
            if let Some(d) = cwd {
                command.current_dir(d);
            }
            match run(&mut command, stdin, self.deadline) {
                Err(Fail::DidNotStart) => {}
                other => {
                    self.ran.set(n);
                    return other;
                }
            }
        }
        Err(Fail::DidNotStart)
    }
}

/// Runs `command` with `stdin` until it ends or `deadline` passes.
pub fn run(command: &mut Command, stdin: &[u8], deadline: Instant) -> Result<Output, Fail> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn(command).map_err(|_| Fail::DidNotStart)?;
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
    let _ = child.kill();
    let _ = child.wait();
    Err(Fail::TimedOut)
}

/// Starts `command`; a program with no `#!` line is a shell script, as it is to
/// a shell.
fn spawn(command: &mut Command) -> std::io::Result<Child> {
    match command.spawn() {
        Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) => {
            let mut sh = Command::new("/bin/sh");
            sh.arg(command.get_program()).args(command.get_args());
            if let Some(dir) = command.get_current_dir() {
                sh.current_dir(dir);
            }
            sh.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        }
        other => other,
    }
}
