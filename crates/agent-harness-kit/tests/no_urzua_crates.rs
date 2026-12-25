//! The kit knows urzua only as a process. `deny.toml` bans urzua's crates by
//! name; this reads the lock file and the sources, so a crate the list does not
//! name yet, and code copied from urzua with its imports, fail too.

use std::path::{Path, PathBuf};

const FORBIDDEN: [&str; 6] = [
    "urzua_",
    "discovery::",
    "::discovery",
    "mod discovery",
    "session::Workspace",
    "extern crate urzua",
];

fn urzua_crates(lock: &str) -> Vec<&str> {
    lock.lines()
        .filter_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|n| *n == "urzua" || n.starts_with("urzua-") || n.starts_with("urzua_"))
        .collect()
}

fn forbidden_lines(source: &str) -> Vec<&str> {
    source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .filter(|l| FORBIDDEN.iter().any(|f| l.contains(f)))
        .collect()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, found);
        } else if p.extension().is_some_and(|x| x == "rs") {
            found.push(p);
        }
    }
}

#[test]
fn the_kit_links_no_urzua_crate() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lock = std::fs::read_to_string(here.join("../../Cargo.lock")).unwrap();
    assert!(lock.contains("name = \"agent-harness-kit\""));
    assert_eq!(urzua_crates(&lock), Vec::<&str>::new());
    let mut files = Vec::new();
    sources(&here.join("src"), &mut files);
    assert!(files.len() > 5, "{files:?}");
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(
            forbidden_lines(&text),
            Vec::<&str>::new(),
            "{}",
            f.display()
        );
    }
}

#[test]
fn a_planted_crate_or_import_is_found() {
    let lock = "[[package]]\nname = \"urzua-core\"\nversion = \"0.5.2\"\n\n[[package]]\nname = \"serde\"\n";
    assert_eq!(urzua_crates(lock), ["urzua-core"]);
    for line in [
        "use urzua_core::config::Config;",
        "    let r = urzua_io::sha256_hex_of_str(x);",
        "use crate::discovery::find_repo_root;",
        "mod discovery;",
        "use crate::session::Workspace;",
    ] {
        assert_eq!(forbidden_lines(line), [line]);
    }
    assert!(forbidden_lines("// urzua_core is not linked").is_empty());
}
