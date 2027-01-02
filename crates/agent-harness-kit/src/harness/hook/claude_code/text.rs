//! Text helpers of the adapter: how it reads whitespace, lines, words, URLs
//! and paths in a payload.

/// Whitespace as the adapter reads it: Unicode whitespace and the four
/// separator controls (U+001C to U+001F).
fn is_blank(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// A control character, or one a reader cannot see, as urzua's hook lists them.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FFA0}'
            | '\u{E0100}'..='\u{E01EF}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// `[A-Z]?[a-z]+|[A-Z]+(?![a-z])|[0-9]+`, lowercased.
pub fn words_of(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let (up, low, dig) = (
        |x: char| x.is_ascii_uppercase(),
        |x: char| x.is_ascii_lowercase(),
        |x: char| x.is_ascii_digit(),
    );
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let run =
            |from: usize, f: &dyn Fn(char) -> bool| c[from..].iter().take_while(|x| f(**x)).count();
        let len = if low(c[i]) {
            run(i, &low)
        } else if up(c[i]) && c.get(i + 1).is_some_and(|x| low(*x)) {
            1 + run(i + 1, &low)
        } else if up(c[i]) {
            let n = run(i, &up);
            if c.get(i + n).is_some_and(|x| low(*x)) {
                n - 1
            } else {
                n
            }
        } else if dig(c[i]) {
            run(i, &dig)
        } else {
            0
        };
        if len == 0 {
            i += 1;
            continue;
        }
        out.push(c[i..i + len].iter().collect::<String>().to_lowercase());
        i += len;
    }
    out
}

/// A leading `~`, `$HOME` or `${HOME}` replaced by the home directory.
fn home_expanded(value: &str) -> Option<String> {
    let head = ["~", "$HOME", "${HOME}"].into_iter().find(|h| {
        value
            .strip_prefix(h)
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
    })?;
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty() && h != "~")?;
    Some(format!("{home}{}", &value[head.len()..]))
}

/// Percent-decoding: `%XX` becomes the byte, an invalid sequence is kept, and
/// the result is read as UTF-8 with replacement.
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// The path of a `file:` URL: after the host, before `?` and `#`, without the
/// `;parameters` of its last segment.
fn url_path(value: &str) -> String {
    let mut rest: String = value[5..]
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        rest = after[end..].to_string();
    }
    if let Some(at) = rest.find('#') {
        rest.truncate(at);
    }
    if let Some(at) = rest.find('?') {
        rest.truncate(at);
    }
    let last = rest.rfind('/').unwrap_or(0);
    if let Some(at) = rest[last..].find(';') {
        rest.truncate(last + at);
    }
    rest
}

fn starts_with_url_scheme(value: &str) -> bool {
    let mut chars = value.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let rest = &value[1..];
    let scheme_len = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        .count();
    rest[scheme_len..].starts_with("://")
}

/// A path normalised lexically: `.` and repeated slashes dropped, `..` taken
/// back where it can be (never above an absolute root), exactly two leading
/// slashes kept.
fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let lead = path.chars().take_while(|c| *c == '/').count();
    let prefix = match lead {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if prefix.is_empty() {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let joined = format!("{prefix}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// What a string names as a file, as (path, extras): `path` is the value a
/// server would use once it trims surrounding whitespace and cuts a C string
/// at a NUL, or `None`; `extras` are the other readings, looked at only for a
/// refusal. See the module notes of `mcp`.
pub fn as_paths(value: &str, max_path: usize) -> (Option<String>, Vec<String>) {
    let mut extras = Vec::new();
    let mut value = value.to_string();
    if value.contains('\0') {
        extras.push(value.replace('\0', ""));
        value = value.split('\0').next().unwrap_or("").to_string();
    }
    let mut value = value.trim_matches(is_blank).to_string();
    if value.is_empty() {
        return (None, Vec::new());
    }
    // A string with a line break inside is no path a server would use as
    // written, but each of its lines may be one: they are looked at for a
    // refusal.
    if value.contains('\n') {
        let mut lines = Vec::new();
        for line in value.split('\n') {
            let (p, more) = as_paths(line, max_path);
            lines.extend(p);
            lines.extend(more);
        }
        return (None, lines);
    }
    if value
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
    {
        extras.push(normpath(&value));
        value = unquote(&url_path(&value));
        if value.is_empty() {
            return (None, Vec::new());
        }
    } else if starts_with_url_scheme(&value) {
        return (None, Vec::new());
    }
    if let Some(home) = home_expanded(&value) {
        extras.push(normpath(&value));
        value = home;
    }
    let normal = normpath(&value);
    if value.chars().count() > max_path {
        extras.push(value);
        let keep = (normal.chars().count() <= max_path).then_some(normal);
        return (keep, extras);
    }
    if normal != value {
        extras.push(normal);
    }
    (Some(value), extras)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_normalised_lexically() {
        for (i, o) in [
            ("", "."),
            ("/", "/"),
            ("//", "//"),
            ("///a", "/a"),
            ("a/./b/../c", "a/c"),
            ("../a", "../a"),
            ("/../a", "/a"),
            ("a/..", "."),
            ("//a//b/", "//a/b"),
        ] {
            assert_eq!(normpath(i), o, "{i}");
        }
    }

    #[test]
    fn words_split_at_case_changes_and_digits() {
        assert_eq!(words_of("filePath"), ["file", "path"]);
        assert_eq!(words_of("ABCdef_x2"), ["ab", "cdef", "x", "2"]);
        assert_eq!(words_of("write_FILE"), ["write", "file"]);
    }

    #[test]
    fn a_file_url_is_the_path_it_carries() {
        assert_eq!(as_paths("FILE:///a/b%20c?x#y", 4096).0.unwrap(), "/a/b c");
        assert_eq!(as_paths("file:/a;p", 4096).0.unwrap(), "/a");
        assert_eq!(as_paths("https://x/y", 4096).0, None);
        assert_eq!(as_paths(" a\0b ", 4096).0.unwrap(), "a");
    }

    #[test]
    fn a_value_whose_fifth_byte_is_inside_a_character_is_read_not_a_panic() {
        let line = "▪▪▪ urzua            blog/  start/  github↗";
        assert_eq!(as_paths(line, 4096).0.as_deref(), Some(line));
        let (whole, lines) = as_paths(&format!("{line}\n▪▪▪ docs/"), 4096);
        assert_eq!(whole, None);
        assert_eq!(lines[..2], [line, "▪▪▪ docs/"]);
    }
}
