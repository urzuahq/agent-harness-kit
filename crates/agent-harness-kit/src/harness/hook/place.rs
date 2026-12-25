//! Where an edit is judged: the session's repository, and the few settings of
//! its `.urzua/config.yaml` that decide which route an edit takes. No rule and
//! no gate is read here; those are urzua's.

use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use yaml_serde::Value;

use super::urzua::{on_path, run};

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

fn git_toplevel(dir: &Path, deadline: Instant) -> Option<PathBuf> {
    let mut git = Command::new(on_path("git")?);
    for v in STEERING {
        git.env_remove(v);
    }
    git.args(["-c", "safe.directory=*", "rev-parse", "--show-toplevel"])
        .current_dir(dir);
    let out = run(&mut git, b"", deadline).ok()?;
    let top = String::from_utf8(out.stdout).ok()?;
    let top = top.trim_end_matches('\n');
    (out.code == 0 && !top.is_empty()).then(|| PathBuf::from(top))
}

/// The session's project, when it holds a configuration: the one the host
/// names, whose word is taken over the payload's, which moves with every `cd`;
/// else the nearest repository with a configuration at or above this process.
pub fn project(deadline: Instant) -> Option<PathBuf> {
    let governed = |d: &Path| d.join(CONFIG).is_file();
    if let Some(named) = std::env::var_os(super::PROJECT_ENV).filter(|v| !v.is_empty()) {
        return std::path::absolute(named).ok().filter(|d| governed(d));
    }
    let here = std::env::current_dir().ok()?;
    let mut dir = here.clone();
    while let Some(top) = git_toplevel(&dir, deadline) {
        if governed(&top) {
            return Some(top);
        }
        match top.parent() {
            Some(p) => dir = p.to_path_buf(),
            None => break,
        }
    }
    governed(&here).then_some(here)
}

/// The one repository the session works in: the project's and the current
/// directory's, when they are the same and hold a configuration.
pub fn session_root(
    project: Option<&Path>,
    cwd: Option<&str>,
    deadline: Instant,
) -> Option<PathBuf> {
    let dirs: Vec<&Path> = project.into_iter().chain(cwd.map(Path::new)).collect();
    let root = git_toplevel(dirs.first()?, deadline)?;
    let same = dirs[1..]
        .iter()
        .all(|d| d == &dirs[0] || git_toplevel(d, deadline).as_ref() == Some(&root));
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

/// `abs` with every symbolic link followed, one whose target does not exist yet
/// included, since a write through it creates the target. `None` for a loop.
fn follow(abs: &Path) -> Option<PathBuf> {
    let mut left: Vec<PathBuf> = vec![abs.to_path_buf()];
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(path) = left.pop() {
        let mut steps = path.components();
        let Some(step) = steps.next() else { continue };
        left.push(steps.as_path().to_path_buf());
        match step {
            Component::RootDir | Component::Prefix(_) => at = PathBuf::from(step.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                at.pop();
            }
            Component::Normal(name) => {
                let next = at.join(name);
                match std::fs::read_link(&next) {
                    Ok(_) if links == LINKS => return None,
                    Ok(target) => {
                        links += 1;
                        left.push(target);
                    }
                    Err(_) => at = next,
                }
            }
        }
    }
    Some(at)
}

/// As many links as a kernel follows before it calls the path a loop.
const LINKS: usize = 40;

/// Every configuration that governs an edit of `paths`: the nearest one at or
/// above each of the session's directories, and each one at or above a file, as
/// written and with its links followed. `None` when a path leads nowhere.
pub fn configurations(
    project: Option<&Path>,
    cwd: Option<&str>,
    paths: &[&str],
) -> Option<Vec<PathBuf>> {
    let here = std::env::current_dir().unwrap_or_default();
    let base = cwd.map_or(here, PathBuf::from);
    let above = |dir: &Path| -> Vec<PathBuf> {
        dir.ancestors()
            .map(|d| d.join(CONFIG))
            .filter(|c| c.exists())
            .collect()
    };
    let mut found: Vec<PathBuf> = [Some(base.as_path()), project]
        .into_iter()
        .flatten()
        .filter_map(|d| above(d).into_iter().next())
        .collect();
    for p in paths {
        let written = base.join(p);
        found.extend(above(&follow(&written)?));
        found.extend(above(&written));
    }
    Some(found)
}

/// What becomes of an edit nothing judged.
#[derive(Debug, PartialEq, Eq)]
pub enum Unjudged {
    /// No configuration governs it.
    NotGoverned,
    /// Every configuration surely lets an unjudged edit through.
    Open,
    Closed,
}

pub fn unjudged(project: Option<&Path>, cwd: Option<&str>, paths: &[&str]) -> Unjudged {
    match configurations(project, cwd, paths) {
        Some(found) if found.is_empty() => Unjudged::NotGoverned,
        Some(found)
            if found
                .iter()
                .all(|c| parsed(c).is_some_and(|doc| open(&doc))) =>
        {
            Unjudged::Open
        }
        _ => Unjudged::Closed,
    }
}

fn parsed(config: &Path) -> Option<Value> {
    let text = super::file::read(config)?;
    yaml_serde::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// A configuration lets an unjudged edit through only when `acceptance` is not
/// enabled without `on_unjudged: allow` (its default being deny), and neither
/// `protected-paths` nor `editor-hook` is enabled with an `on_unjudged` other
/// than `allow` (their default). A guardrail is off only when
/// `enabled` is absent, null or `false`; `on_unjudged` allows only as exactly
/// the string `allow`.
fn open(doc: &Value) -> bool {
    use Value as V;
    let guardrails = match doc.get("harness") {
        None | Some(V::Null) => return true,
        Some(h @ V::Mapping(_)) => match h.get("guardrails") {
            None | Some(V::Null) => return true,
            Some(g @ V::Mapping(_)) => g,
            Some(_) => return false,
        },
        Some(_) => return false,
    };
    let rule = |name: &str, allow_when_unset: bool| {
        let g = match guardrails.get(name) {
            None | Some(V::Null) => return true,
            Some(g @ V::Mapping(_)) => g,
            Some(_) => return false,
        };
        let off = matches!(
            g.get("enabled"),
            None | Some(V::Null) | Some(V::Bool(false))
        );
        let allows = match g.get("on_unjudged") {
            None | Some(V::Null) => allow_when_unset,
            Some(V::String(s)) => s == "allow",
            Some(_) => false,
        };
        off || allows
    };
    rule("acceptance", false) && rule("protected-paths", true) && rule("editor-hook", true)
}

/// Whether a configuration that governs the edit sets a protected-paths judge.
pub fn path_judge(project: Option<&Path>, cwd: Option<&str>, paths: &[&str]) -> bool {
    configurations(project, cwd, paths)
        .unwrap_or_default()
        .iter()
        .any(|c| parsed(c).is_some_and(|doc| sets_judge(&doc)))
}

fn sets_judge(doc: &Value) -> bool {
    doc.get("harness")
        .is_some_and(|h| has_key(h, &["judge", "<<"]))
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
    let doc = parsed(&root.join(CONFIG))?;
    let at = |keys: &[&str]| keys.iter().try_fold(&doc, |v, k| v.get(*k));
    Some(Settings {
        timeout: at(&["harness", "limits", "hook_timeout_seconds"]).and_then(Value::as_u64),
        path_judge: sets_judge(&doc),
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

    #[test]
    fn a_configuration_is_open_only_when_it_parses_and_says_so() {
        let doc = |t: &str| yaml_serde::from_str::<Value>(t).unwrap();
        for (text, want) in [
            (
                "harness:\n  guardrails:\n    acceptance:\n      enabled: true\n",
                false,
            ),
            (
                "harness:\n  guardrails:\n    acceptance: {enabled: true, on_unjudged: 'allow'}\n",
                true,
            ),
            (
                "harness:\n  guardrails:\n    protected-paths:\n      enabled: false\n",
                true,
            ),
            (
                "harness:\n  guardrails:\n    protected-paths: {enabled: 'yes', on_unjudged: deny}\n",
                false,
            ),
            (
                "harness:\n  guardrails:\n    protected-paths: {enabled: true}\n",
                true,
            ),
            (
                "harness:\n  guardrails:\n    protected-paths: {enabled: true, on_unjudged: deny}\n",
                false,
            ),
            (
                "harness:\n  guardrails:\n    protected-paths: {enabled: true, on_unjudged: Allow}\n",
                false,
            ),
            (
                "harness:\n  guardrails:\n    editor-hook: {enabled: true}\n",
                true,
            ),
            (
                "harness:\n  guardrails:\n    editor-hook: {enabled: true, on_unjudged: deny}\n",
                false,
            ),
            ("schema_version: 2\n", true),
        ] {
            assert_eq!(open(&doc(text)), want, "{text}");
        }
    }

    #[test]
    fn a_link_is_followed_to_a_file_that_does_not_exist_yet_and_a_loop_is_not() {
        let dir = std::env::temp_dir().join(format!("urzua-kit-follow-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::os::unix::fs::symlink("in/../new", dir.join("a")).unwrap();
        std::os::unix::fs::symlink("loop", dir.join("loop")).unwrap();
        let (to, lost) = (follow(&dir.join("a")), follow(&dir.join("loop/x")));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((to, lost), (Some(dir.join("new")), None));
    }
}
