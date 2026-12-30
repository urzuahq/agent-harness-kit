//! Where an edit is judged: the session's repository, and the few settings of
//! its `.urzua/config.yaml` that decide which route an edit takes. No rule and
//! no gate is read here; those are urzua's.

use std::path::{Component, Path, PathBuf};

use yaml_serde::Value;

const CONFIG: &str = ".urzua/config.yaml";

/// Whether the environment may point git, and so urzua, at another repository or
/// configuration: any `GIT_` variable but those that name a person, a program to
/// show or ask with, or the machine's own configuration files.
pub fn git_is_steered() -> bool {
    const HARMLESS: [&str; 8] = [
        "GIT_ASKPASS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_EDITOR",
        "GIT_PAGER",
        "GIT_SEQUENCE_EDITOR",
        "GIT_SSH_COMMAND",
        "GIT_TERMINAL_PROMPT",
    ];
    std::env::vars_os().any(|(name, _)| {
        let name = name.to_string_lossy();
        name.starts_with("GIT_")
            && !name.starts_with("GIT_AUTHOR_")
            && !name.starts_with("GIT_COMMITTER_")
            && !HARMLESS.contains(&&*name)
    })
}

/// The project the host names for the session.
pub enum Project {
    Named(PathBuf),
    /// None, or a directory with no configuration, which urzua ignores.
    None,
    /// A name urzua may read another way: with `..`, or not UTF-8.
    Unclear(PathBuf),
}

pub fn project() -> Project {
    let Some(named) = std::env::var_os(super::PROJECT_ENV).filter(|v| !v.is_empty()) else {
        return Project::None;
    };
    let dir = std::path::absolute(&named).unwrap_or_default();
    let dots = dir.components().any(|c| c == Component::ParentDir);
    if dots || named.to_str().is_none() {
        Project::Unclear(dir)
    } else if dir.join(CONFIG).is_file() {
        Project::Named(dir)
    } else {
        Project::None
    }
}

/// Whether a variable names a directory or file of configuration by a relative
/// path, which is another file in each directory a program runs in.
pub fn homes_are_relative() -> bool {
    ["HOME", "XDG_CONFIG_HOME", "GIT_CONFIG_GLOBAL"]
        .iter()
        .filter_map(std::env::var_os)
        .any(|v| !v.is_empty() && !Path::new(&v).is_absolute())
}

/// The one repository of the session and of the file, when there is one: the
/// nearest `.git` at or above each of `dirs` and the file, as written and with
/// links followed, is the same, and its configuration is the only one at or above
/// any of them. urzua looks for a repository in more ways than one, and only then
/// do they all find this one.
pub fn one_repository(dirs: &[PathBuf], file: &Path) -> Option<PathBuf> {
    let mut starts = vec![file.to_path_buf(), follow(file)?];
    for d in dirs {
        starts.push(d.canonicalize().ok()?);
    }
    let nearest = |p: &PathBuf| {
        p.ancestors()
            .find(|a| is_there(&a.join(".git")))
            .map(Path::to_path_buf)
    };
    let root = nearest(&starts[0])?;
    let one = starts.iter().all(|s| nearest(s).as_ref() == Some(&root));
    let only = configurations(dirs, &root, &[file.to_str()?])? == [root.join(CONFIG)];
    (one && only).then_some(root)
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

/// Every configuration that may govern an edit of `paths`: each one at or above
/// one of the session's directories or a file, as written and with its links
/// followed. urzua reads fewer of them, the nearest for each directory, which
/// takes git to know; one more can only refuse more. `None` when a path leads
/// nowhere.
pub fn configurations(dirs: &[PathBuf], base: &Path, paths: &[&str]) -> Option<Vec<PathBuf>> {
    let mut starts: Vec<PathBuf> = dirs.to_vec();
    for p in paths {
        let written = base.join(p);
        starts.push(follow(&written)?);
        starts.push(written);
    }
    for d in dirs {
        starts.push(follow(d)?);
    }
    let mut found: Vec<PathBuf> = starts
        .iter()
        .flat_map(|s| s.ancestors())
        .map(|d| d.join(CONFIG))
        .filter(|c| is_there(c))
        .collect();
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// Whether anything has this name, one the user may not look at included.
fn is_there(name: &Path) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match name.symlink_metadata() {
        Ok(_) => true,
        Err(e) => !matches!(e.kind(), NotFound | NotADirectory),
    }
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

pub fn unjudged(dirs: &[PathBuf], base: &Path, paths: &[&str]) -> Unjudged {
    match configurations(dirs, base, paths) {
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

/// The configuration as plain YAML, read with the library urzua reads it with.
/// `None` when it cannot be read, does not parse, or uses a tag or a merge key
/// (`<<`), which can give a key another meaning than the one it is read with
/// here.
fn parsed(config: &Path) -> Option<Value> {
    let text = super::file::read(config)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    yaml_serde::from_str(text).ok().filter(plain)
}

fn plain(v: &Value) -> bool {
    match v {
        Value::Tagged(_) => false,
        Value::Mapping(m) => m
            .iter()
            .all(|(k, v)| k.as_str() != Some("<<") && plain(k) && plain(v)),
        Value::Sequence(s) => s.iter().all(plain),
        _ => true,
    }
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

/// Whether a configuration that governs the edit sets a protected-paths judge,
/// or may, being one the kit cannot read.
pub fn path_judge(dirs: &[PathBuf], base: &Path, paths: &[&str]) -> bool {
    configurations(dirs, base, paths).is_none_or(|found| {
        found
            .iter()
            .any(|c| parsed(c).is_none_or(|doc| sets_judge(&doc)))
    })
}

fn at<'a>(doc: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(doc, |v, k| v.get(*k))
}

fn sets_judge(doc: &Value) -> bool {
    at(doc, &["harness", "guardrails", "protected-paths", "judge"]).is_some()
}

/// Whether the configuration may set the hook another time than the default.
/// urzua is asked what it makes of it.
pub fn names_a_timeout(root: &Path) -> bool {
    super::file::read(&root.join(CONFIG)).is_some_and(|t| t.contains("hook_timeout_seconds"))
}

/// Whether `text` is a key or a value of the configuration.
pub fn declares(root: &Path, text: &str) -> bool {
    fn holds(v: &Value, text: &str) -> bool {
        match v {
            Value::String(s) => s == text,
            Value::Sequence(s) => s.iter().any(|v| holds(v, text)),
            Value::Mapping(m) => m.iter().any(|(k, v)| holds(k, text) || holds(v, text)),
            _ => false,
        }
    }
    parsed(&root.join(CONFIG)).is_some_and(|doc| holds(&doc, text))
}

/// Whether a configuration at or above `dir` sets the hook's time, or may, being one
/// that cannot be read.
pub fn may_set_the_timeout(dir: &Path) -> bool {
    dir.ancestors().any(|d| {
        names_a_timeout(d) || is_there(&d.join(CONFIG)) && parsed(&d.join(CONFIG)).is_none()
    })
}

/// What the configuration says that decides how an edit is judged.
pub struct Settings {
    /// `harness.guardrails.protected-paths.judge` is set.
    pub path_judge: bool,
    /// `harness.guardrails.acceptance.in_session` is `ask`.
    pub asks: bool,
}

/// `None` when the configuration is not plain YAML that can be read.
pub fn settings(root: &Path) -> Option<Settings> {
    let doc = parsed(&root.join(CONFIG))?;
    let in_session = at(&doc, &["harness", "guardrails", "acceptance", "in_session"]);
    Some(Settings {
        path_judge: sets_judge(&doc),
        asks: in_session.and_then(Value::as_str) == Some("ask"),
    })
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
