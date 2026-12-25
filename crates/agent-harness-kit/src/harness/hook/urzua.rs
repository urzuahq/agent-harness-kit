//! `urzua` as a process: found on `PATH`, asked what it can do, and run with
//! JSON on stdin until the hook's deadline.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The first release with the `judge` command.
pub const NEEDED: &str = "0.4.28";

pub enum Fail {
    DidNotStart(String),
    /// The process died without an exit code.
    Killed,
    TimedOut,
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
}

/// The `program` a shell would run here, as an absolute path: an entry of `PATH`
/// may be relative, and the kit runs programs in more than one directory.
pub fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter_map(|dir| std::path::absolute(dir.join(program)).ok())
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

pub struct Urzua {
    pub path: PathBuf,
    pub deadline: Instant,
}

impl Urzua {
    /// `None` when this urzua has the `judge` command, else its version.
    pub fn too_old(&self) -> Result<Option<String>, Fail> {
        let out = self.run(&["describe"], b"", None)?;
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        let has_judge = doc["commands"]
            .as_array()
            .is_some_and(|cs| cs.iter().any(|c| c["name"] == "judge"));
        if has_judge {
            return Ok(None);
        }
        if let Some(v) = doc["version"].as_str() {
            return Ok(Some(v.to_string()));
        }
        let out = self.run(&["--version"], b"", None)?;
        let line = String::from_utf8_lossy(&out.stdout);
        let version = line.split_whitespace().nth(1).unwrap_or("unknown");
        Ok(Some(version.to_string()))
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

    fn run(&self, args: &[&str], stdin: &[u8], cwd: Option<&Path>) -> Result<Output, Fail> {
        let mut command = Command::new(&self.path);
        command.args(args);
        if let Some(d) = cwd {
            command.current_dir(d);
        }
        run(&mut command, stdin, self.deadline)
    }
}

/// Runs `command` with `stdin` until it ends or `deadline` passes.
pub fn run(command: &mut Command, stdin: &[u8], deadline: Instant) -> Result<Output, Fail> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let failed = |e: std::io::Error| Fail::DidNotStart(e.to_string());
    let mut child = command.spawn().map_err(failed)?;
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
        if let Some(status) = child.try_wait().map_err(failed)? {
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
