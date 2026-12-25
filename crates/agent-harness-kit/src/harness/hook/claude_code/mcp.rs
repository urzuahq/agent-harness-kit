//! An MCP tool call as file writes. Every path-like field is read, at any depth
//! and in any list (`path`, `file`, `from`, `source`, `destination`, `uri` and
//! the like, a `file:` URI included, whatever the case of its scheme and with
//! one slash or three; a `~` or `$HOME` at its start is the home directory),
//! and a key that is itself a path (`{"files": {"<path>": "<text>"}}`). An
//! object with one path field and a content field is a write of that content to
//! that path. A path of a call that looks like an edit, a move or a delete, or
//! that sits where it cannot be placed, cannot be turned into the file's new
//! text, so it is an edit that was not judged: refused only where the target is
//! a gated record or a protected path and the configuration says deny. A tool
//! named for reading is left alone unless the call names an output or carries
//! content.
//!
//! The kit judges a call that is one whole-file write and nothing else. Any
//! other call that writes, and one beyond a cap, goes to urzua's own hook.

use super::super::super::json::J;
use super::text::{as_paths, words_of};

const CONTENT_KEYS: [&str; 10] = [
    "content",
    "contents",
    "file_text",
    "fileText",
    "text",
    "new_source",
    "body",
    "data",
    "payload",
    "value",
];
const EDIT_KEYS: [&str; 16] = [
    "edits",
    "old_string",
    "new_string",
    "old_str",
    "new_str",
    "old_text",
    "new_text",
    "oldText",
    "newText",
    "patch",
    "diff",
    "changes",
    "operations",
    "insert_text",
    "replacement",
    "append",
];
const PATH_WORDS: [&str; 20] = [
    "path",
    "paths",
    "file",
    "files",
    "filepath",
    "filename",
    "source",
    "src",
    "dest",
    "destination",
    "target",
    "from",
    "to",
    "uri",
    "url",
    "dir",
    "directory",
    "folder",
    "old",
    "new",
];
const PARTIAL_WORDS: [&str; 12] = [
    "append", "insert", "patch", "edit", "replace", "modify", "update", "move", "rename", "delete",
    "remove", "copy",
];
const WRITE_EXTRA: [&str; 11] = [
    "write",
    "create",
    "save",
    "put",
    "overwrite",
    "mv",
    "rm",
    "touch",
    "mkdir",
    "set",
    "upload",
];
const READ_WORDS: [&str; 27] = [
    "read", "get", "list", "search", "find", "stat", "view", "show", "cat", "head", "tail",
    "fetch", "query", "describe", "info", "tree", "grep", "glob", "exists", "diff", "status",
    "log", "count", "check", "lookup", "browse", "inspect",
];
const DEST_WORDS: [&str; 11] = [
    "output",
    "out",
    "outfile",
    "outpath",
    "dest",
    "destination",
    "target",
    "save",
    "saveas",
    "into",
    "sink",
];

fn has(list: &[&str], w: &str) -> bool {
    !w.is_empty() && list.contains(&w)
}

/// The most of one call the kit reads: urzua's own floors for `harness.limits`.
/// A repository may raise its caps, never lower them, so a call past one of
/// these is urzua's to read.
const MAX_DEPTH: usize = 24;
const MAX_PATH: usize = 4096;
const MAX_STRING: usize = 65536;
const MAX_LOOSE: usize = 512;

/// One object of the input: its path fields, its content text, whether it
/// carries an edit-shaped field, and which path fields name an output.
struct Rec {
    paths: Vec<String>,
    content: Option<String>,
    partial: bool,
    dest: Vec<String>,
}

#[derive(Default)]
struct Scan {
    records: Vec<Rec>,
    loose: Vec<String>,
    deep: bool,
}

impl Scan {
    /// Adds what `value` names to `target` (`None`: the loose strings), and its
    /// other readings to the loose strings.
    fn add(&mut self, target: Option<&mut Vec<String>>, value: &str) {
        let (p, extras) = as_paths(value, MAX_PATH);
        let into_loose = target.is_none();
        let mut target = target;
        if let Some(p) = p {
            match target.as_deref_mut() {
                Some(t) => {
                    if !t.contains(&p) {
                        t.push(p);
                    }
                }
                None if !self.loose.contains(&p) => {
                    if self.loose.len() >= MAX_LOOSE {
                        self.deep = true;
                    } else {
                        self.loose.push(p);
                    }
                }
                None => {}
            }
        }
        for e in extras {
            let in_target = !into_loose && target.as_deref().is_some_and(|t| t.contains(&e));
            if !self.loose.contains(&e) && !in_target && e.chars().count() <= MAX_STRING {
                if self.loose.len() >= MAX_LOOSE {
                    self.deep = true;
                } else {
                    self.loose.push(e);
                }
            }
        }
    }

    fn walk_list(&mut self, items: &[J], depth: usize) {
        for item in items {
            match item {
                J::Str(t) => self.add(None, t),
                other => self.walk(other, depth + 1),
            }
        }
    }

    fn walk(&mut self, node: &J, depth: usize) {
        if depth > MAX_DEPTH {
            self.deep = true;
            return;
        }
        match node {
            J::Obj(members) => self.walk_obj(members, depth),
            J::Arr(items) => self.walk_list(items, depth),
            _ => {}
        }
    }

    fn walk_obj(&mut self, members: &[(String, J)], depth: usize) {
        let mut rec = Rec {
            paths: Vec::new(),
            content: None,
            partial: false,
            dest: Vec::new(),
        };
        for (k, v) in members {
            if k.contains(['/', '.', '\\']) {
                let mut keyed = Vec::new();
                self.add(Some(&mut keyed), k);
                if let (Some(first), J::Str(text)) = (keyed.first(), v) {
                    self.records.push(Rec {
                        paths: vec![first.clone()],
                        content: Some(text.clone()),
                        partial: false,
                        dest: Vec::new(),
                    });
                    continue;
                }
                for p in keyed {
                    if !rec.paths.contains(&p) {
                        rec.paths.push(p);
                    }
                }
            }
            if CONTENT_KEYS.contains(&k.as_str()) {
                match v {
                    J::Str(t) => match &rec.content {
                        None => rec.content = Some(t.clone()),
                        Some(c) if c != t => rec.partial = true,
                        Some(_) => {}
                    },
                    J::Obj(_) | J::Arr(_) => self.walk(v, depth + 1),
                    _ => {}
                }
                continue;
            }
            if EDIT_KEYS.contains(&k.as_str()) {
                rec.partial = true;
                if matches!(v, J::Obj(_) | J::Arr(_)) {
                    self.walk(v, depth + 1);
                }
                continue;
            }
            let kw = words_of(k);
            let is_dest = kw.iter().any(|w| has(&DEST_WORDS, w));
            if is_dest || kw.iter().any(|w| has(&PATH_WORDS, w)) {
                self.keyed_value(&mut rec, v, is_dest, depth);
            } else if let J::Str(t) = v {
                self.add(None, t);
            } else {
                self.walk(v, depth + 1);
            }
        }
        self.records.push(rec);
    }

    fn keyed_value(&mut self, rec: &mut Rec, v: &J, is_dest: bool, depth: usize) {
        let mut put = |scan: &mut Self, t: &str| {
            scan.add(Some(&mut rec.paths), t);
            if is_dest {
                scan.add(Some(&mut rec.dest), t);
            }
        };
        match v {
            J::Str(t) => put(self, t),
            J::Arr(items) => {
                for item in items {
                    match item {
                        J::Str(t) => put(self, t),
                        other => self.walk(other, depth + 1),
                    }
                }
            }
            other => self.walk(other, depth + 1),
        }
    }
}

/// What an MCP call writes, when it writes files.
pub struct Target {
    /// Whole-file writes urzua can judge as they are.
    pub items: Vec<(String, String)>,
    /// Every other string that may name a file: paths that cannot be turned
    /// into a file's new text, and strings under keys that name no path.
    pub rest: Vec<String>,
    /// Whether the call names a file under a key for one, and writes.
    pub writes: bool,
    /// Whether the call holds more than the caps let the scan read.
    pub deep: bool,
}

pub fn write(tool: &str, inp: &J) -> Option<Target> {
    let name = tool.rsplit("__").next().unwrap_or(tool);
    let words = words_of(name);
    let any = |list: &[&str]| words.iter().any(|w| has(list, w));
    let tool_partial = any(&PARTIAL_WORDS);
    let mut scan = Scan::default();
    scan.walk(inp, 0);
    let (mut records, mut loose, mut deep) = (scan.records, scan.loose, scan.deep);
    if any(&READ_WORDS) && !tool_partial && !any(&WRITE_EXTRA) {
        // The name is the server's, the arguments are the call's.
        records.retain(|r| r.content.is_some() || !r.dest.is_empty());
        for r in records.iter_mut().filter(|r| r.content.is_none()) {
            r.paths = r.dest.clone();
        }
        if records.is_empty() {
            return None;
        }
        (loose, deep) = (Vec::new(), false);
    }
    let writes = tool_partial
        || any(&WRITE_EXTRA)
        || records
            .iter()
            .any(|r| r.content.is_some() || r.partial || !r.dest.is_empty());
    let (mut items, mut rest) = (Vec::new(), Vec::<String>::new());
    for r in records {
        match (&r.paths[..], &r.content) {
            ([one], Some(c)) if !r.partial && !tool_partial => items.push((one.clone(), c.clone())),
            _ => rest.extend(r.paths),
        }
    }
    let keyed = !items.is_empty() || !rest.is_empty();
    rest.extend(loose);
    if items.is_empty() && rest.is_empty() && !deep {
        return None;
    }
    Some(Target {
        items,
        rest,
        writes: writes && keyed,
        deep,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::json::parse;

    fn target(tool: &str, input: &str) -> Option<Target> {
        write(tool, &parse(input).unwrap())
    }

    #[test]
    fn a_whole_file_write_is_one_item_and_nothing_else() {
        let t = target("mcp__fs__write_file", r#"{"path":"/a","content":"x"}"#).unwrap();
        assert_eq!(t.items, [("/a".to_string(), "x".to_string())]);
        assert!(t.rest.is_empty() && !t.deep);
    }

    #[test]
    fn a_partial_edit_a_stray_string_and_a_deep_input_are_not_whole_writes() {
        for (tool, input) in [
            ("mcp__fs__edit_file", r#"{"path":"/a","content":"x"}"#),
            (
                "mcp__fs__write_file",
                r#"{"path":"/a","old_text":"x","new_text":"y"}"#,
            ),
            (
                "mcp__fs__write_file",
                r#"{"path":"/a","content":"x","mode":"w"}"#,
            ),
        ] {
            assert!(!target(tool, input).unwrap().rest.is_empty(), "{input}");
        }
        let deep = format!(
            "{}{{\"path\":\"/a\",\"content\":\"x\"}}{}",
            "{\"w\":".repeat(30),
            "}".repeat(30)
        );
        assert!(target("mcp__fs__write_file", &deep).unwrap().deep);
    }

    #[test]
    fn a_reading_tool_is_left_alone_unless_it_names_an_output() {
        assert!(target("mcp__fs__read_file", r#"{"path":"/a"}"#).is_none());
        assert!(target(
            "mcp__fs__get_page",
            r#"{"url":"https://x/y","output":"/a"}"#
        )
        .is_some());
    }
}
