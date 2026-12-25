//! Shared helpers for the integration tests.
//!
//! The tests moved from urzua call [`run_hook`] and [`urzua`] as they did there.
//! Here `run_hook` starts the kit for an edit, and `urzua` is a released urzua.

// Each test crate compiles this module and uses only part of it.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The directory holding a `gh` that always fails, as a `gh` that is not logged
/// in does. urzua asks `gh` who is at the keyboard, so every test puts this
/// directory first on `PATH` and none depends on the machine's `gh` or network.
///
/// It lives under `CARGO_TARGET_TMPDIR`, not the system temp dir, so the leak
/// check never sees it.
pub fn stub_gh_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stub-gh");
        std::fs::create_dir_all(&dir).expect("create the stub gh directory");
        // Written under a per-process name and renamed into place, so test
        // binaries running at once never see a half-written script.
        let tmp = dir.join(format!("gh.{}", std::process::id()));
        std::fs::write(&tmp, "#!/bin/sh\nexit 1\n").expect("write the stub gh");
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .expect("make the stub gh executable");
        std::fs::rename(&tmp, dir.join("gh")).expect("install the stub gh");
        dir
    })
}

/// The released urzua the tests run against: the file `KIT_TEST_URZUA` names,
/// else the first `urzua` on `PATH`.
pub fn pinned_urzua() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        std::env::var_os("KIT_TEST_URZUA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::split_paths(&std::env::var_os("PATH")?)
                    .map(|d| d.join("urzua"))
                    .find(|p| p.is_file())
            })
            .expect("no urzua: put a release on PATH, or name it in KIT_TEST_URZUA")
    })
}

/// `PATH` with the failing `gh` first, then the pinned urzua, then the rest.
pub fn test_path() -> std::ffi::OsString {
    let mut dirs = vec![
        stub_gh_dir().to_path_buf(),
        pinned_urzua().parent().unwrap().to_path_buf(),
    ];
    dirs.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(dirs).unwrap()
}

/// The pinned urzua, with no reachable `gh`.
pub fn urzua() -> Command {
    let mut c = Command::new(pinned_urzua());
    c.env("PATH", test_path());
    c
}

/// The kit, with the pinned urzua first on `PATH` and no reachable `gh`.
pub fn kit() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_agent-harness-kit"));
    c.env("PATH", test_path());
    for v in ["AGENT_HARNESS_KIT_LOG", "URZUA_HOOK_OVERRIDE"] {
        c.env_remove(v);
    }
    c
}

/// The hook of `event` run from `dir` with `payload` on stdin, as the agent's
/// hook command runs it: the kit for an edit, the pinned urzua for any other
/// event. `project` is the session's project (`CLAUDE_PROJECT_DIR`), `None` for
/// a session whose project holds no configuration. A stand-in `engine` exists
/// only inside urzua's own test build.
pub fn run_hook(
    dir: &Path,
    event: &str,
    payload: &str,
    engine: Option<&[&str]>,
    project: Option<&Path>,
    envs: &[(&str, &std::ffi::OsStr)],
) -> Output {
    assert!(engine.is_none(), "the kit has no stand-in engine");
    let mut c = if event == "edit" {
        let mut c = kit();
        c.args(["hook", "claude-code", event]);
        c
    } else {
        let mut c = urzua();
        c.args(["harness", "hook", "claude-code", event]);
        c
    };
    c.current_dir(dir).env(
        "CLAUDE_PROJECT_DIR",
        project.map_or_else(
            || "/nonexistent-project".into(),
            |p| p.as_os_str().to_owned(),
        ),
    );
    for (k, v) in envs {
        c.env(k, v);
    }
    with_stdin(&mut c, payload.as_bytes())
}

pub fn with_stdin(c: &mut Command, stdin: &[u8]) -> Output {
    use std::io::Write;
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

/// `None` (the binary's own engine) for an argv that names `urzua`, else the
/// argv as a stand-in engine.
pub fn engine_or_own<'a>(engine: &'a [&'a str]) -> Option<&'a [&'a str]> {
    (engine.first() != Some(&"urzua")).then_some(engine)
}

/// A fresh, empty directory under the system temp dir, removed when dropped.
///
/// The name is `<label>-<pid>-<n>`: unique per process and per call, so two
/// tests of one run never share a directory and a crashed earlier run's
/// directory is never reused.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Creates `<temp dir>/<label>-<pid>-<n>`. The leak check sees only
    /// `urzua-*` entries.
    pub fn new(label: &str) -> TempDir {
        assert!(
            label.starts_with("urzua-"),
            "TempDir label `{label}` must start with `urzua-` or the leak check cannot see it"
        );
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Canonical, so a test that compares paths the binary prints sees the
        // same spelling (a symlinked temp dir otherwise differs).
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let path = base.join(format!("{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the fixture directory");
        TempDir { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// A prelude for a `sh -c` script that makes `sed -i EXPR FILE` mean the same under GNU and
/// BSD `sed` (BSD reads the expression as the backup suffix).
pub const PORTABLE_SED: &str = "sed() { if [ \"$1\" = -i ]; then _e=$2; shift 2; for _f in \"$@\"; do command sed \"$_e\" \"$_f\" > \"$_f.sedtmp\" && cat \"$_f.sedtmp\" > \"$_f\"; _r=$?; rm -f \"$_f.sedtmp\"; [ $_r = 0 ] || return $_r; done; else command sed \"$@\"; fi; }\n";

/// Runs `script` under `sh` in `dir` the way the agent's Bash tool does, with a portable
/// `sed -i`, and asserts it succeeded.
pub fn sh_in(dir: &Path, script: &str) {
    let status = std::process::Command::new("sh")
        .args(["-c", &format!("{PORTABLE_SED}{script}")])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{script}");
}

/// `PATH` with the pinned urzua first.
pub fn path_with_urzua() -> std::ffi::OsString {
    test_path()
}
