//! Where an edit is judged: the session's repository, and the few settings of
//! its `.urzua/config.yaml` that decide which route an edit takes. No rule and
//! no gate is read here; those are urzua's.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use yaml_serde::Value;

const CONFIG: &str = ".urzua/config.yaml";

/// Variables that point git, and so urzua, at another repository.
const STEERING: [&str; 10] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

pub fn git_is_steered() -> bool {
    STEERING.iter().any(|v| std::env::var_os(v).is_some())
}

fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    let mut git = Command::new("git");
    for v in STEERING {
        git.env_remove(v);
    }
    let out = git
        .args(["-c", "safe.directory=*", "rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let top = String::from_utf8(out.stdout).ok()?;
    let top = top.trim_end_matches('\n');
    (out.status.success() && !top.is_empty()).then(|| PathBuf::from(top))
}

/// The project the host names for the session, when it holds a configuration.
/// The host's word is taken over the payload's, which moves with every `cd`.
pub fn project() -> Option<PathBuf> {
    let named = std::env::var_os(super::PROJECT_ENV).filter(|v| !v.is_empty())?;
    let dir = std::path::absolute(named).ok()?;
    dir.join(CONFIG).is_file().then_some(dir)
}

/// The one repository the session works in: the project's and the current
/// directory's, when they are the same and hold a configuration.
pub fn session_root(project: Option<&Path>, cwd: Option<&str>) -> Option<PathBuf> {
    let dirs: Vec<&Path> = project.into_iter().chain(cwd.map(Path::new)).collect();
    let root = git_toplevel(dirs.first()?)?;
    let same = dirs[1..]
        .iter()
        .all(|d| d == &dirs[0] || git_toplevel(d).as_ref() == Some(&root));
    (same && root.join(CONFIG).is_file()).then_some(root)
}

/// `path` relative to `root`, when it is written plainly inside it.
pub fn inside(root: &Path, path: &str) -> Option<String> {
    if path.ends_with('/') {
        return None;
    }
    let rel = Path::new(path).strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel
        .components()
        .map(|c| match c {
            Component::Normal(n) => n.to_str(),
            _ => None,
        })
        .collect();
    parts.filter(|p| !p.is_empty()).map(|p| p.join("/"))
}

/// Whether a configuration governs the session or any of `paths`.
pub fn governed(project: Option<&Path>, cwd: Option<&str>, paths: &[&str]) -> bool {
    let here = cwd
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let mut starts: Vec<PathBuf> = project.map(Path::to_path_buf).into_iter().collect();
    starts.extend(std::env::current_dir().ok());
    for p in paths {
        let written = here.join(p);
        let real = written.ancestors().find_map(|a| a.canonicalize().ok());
        starts.extend(real);
        starts.push(written);
    }
    starts.push(here);
    starts
        .iter()
        .flat_map(|s| s.ancestors())
        .any(|d| d.join(CONFIG).exists())
}

/// What the configuration says that the kit has to know.
pub struct Settings {
    /// `harness.limits.hook_timeout_seconds`.
    pub timeout: Option<u64>,
    /// `harness.guardrails.protected-paths.judge` is set.
    pub path_judge: bool,
    /// `harness.guardrails.acceptance.in_session` is `ask`.
    pub asks: bool,
}

/// `None` when the file cannot be read or is not YAML.
pub fn settings(root: &Path) -> Option<Settings> {
    let text = std::fs::read_to_string(root.join(CONFIG)).ok()?;
    let doc: Value = yaml_serde::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let at = |keys: &[&str]| keys.iter().try_fold(&doc, |v, k| v.get(*k));
    Some(Settings {
        timeout: at(&["harness", "limits", "hook_timeout_seconds"]).and_then(Value::as_u64),
        path_judge: at(&["harness"]).is_some_and(|h| has_key(h, &["judge", "<<"])),
        asks: at(&["harness", "guardrails", "acceptance", "in_session"]).and_then(Value::as_str)
            == Some("ask"),
    })
}

/// Whether any mapping under `v` has one of `keys`. A merge key (`<<`) can
/// bring in a judge under another name, so it counts as one.
fn has_key(v: &Value, keys: &[&str]) -> bool {
    match v {
        Value::Mapping(m) => m
            .iter()
            .any(|(k, v)| k.as_str().is_some_and(|k| keys.contains(&k)) || has_key(v, keys)),
        Value::Sequence(s) => s.iter().any(|v| has_key(v, keys)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_path_inside_the_root_is_inside() {
        let root = Path::new("/r");
        assert_eq!(inside(root, "/r/a/./b.md").as_deref(), Some("a/b.md"));
        for path in ["/r", "/r/", "/r/a/", "/r/a/../b", "/r/../x", "/rx/a", "a"] {
            assert_eq!(inside(root, path), None, "{path}");
        }
    }
}
