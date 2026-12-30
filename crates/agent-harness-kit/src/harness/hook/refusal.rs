//! What an agent reads when an edit is refused: the reason, and one sentence with
//! what to do next. The rest is in the judge report, and in the log line's
//! `detail`.

use std::path::Path;

use serde_json::Value;

use super::{place, Whole};

/// The refusal for a judge report that blocks, or `None` where the kit is not
/// sure of a true short sentence, which urzua's own hook then answers in full.
pub fn text(report: &Value, whole: &Whole<'_>) -> Option<String> {
    let verdict = &report["harness_verdict"];
    let rel = Some(whole.rel.as_str()).filter(|r| plain(r))?;
    let findings = verdict["findings"].as_array()?;
    if !findings.is_empty() {
        return finding(whole, findings);
    }
    let message = verdict["message"].as_str()?;
    if message.contains("did NOT judge") || message.contains("The same write also reaches") {
        return None;
    }
    let named = Path::new(verdict["path"].as_str()?);
    let named = named.strip_prefix(&whole.root).unwrap_or(named).to_str()?;
    if !plain(named) {
        return None;
    }
    match report["verdict"]["reasons"][0]["rule"].as_str()? {
        "harness.acceptance" if named == rel => acceptance(report, whole),
        "harness.protected-paths" => {
            let what = if named == rel {
                format!("{rel} is a protected path")
            } else {
                format!("{rel} reaches {named}, which is a protected path")
            };
            Some(format!("urzua refused this edit: {what}. Leave it as it is and ask a person to make this change outside the agent harness."))
        }
        _ => None,
    }
}

/// The first finding as urzua's hook lists it, on a line of its own, and below it
/// what to do. A message can quote a record, so nothing is read out of it; one that
/// may hold a command is shown too, since an agent must not do that by hand, and
/// with two of them urzua's own text stands.
fn finding(whole: &Whole<'_>, findings: &[Value]) -> Option<String> {
    let (first, others) = findings.split_first()?;
    let commands = |f: &&Value| f["message"].as_str().is_some_and(|m| m.contains("`urzua "));
    if findings.iter().filter(commands).count() > 1 {
        return None;
    }
    let mut text = format!("urzua refused this edit:\n{}", listed(first)?);
    for f in others.iter().filter(commands) {
        text += &format!("\n{}", listed(f)?);
    }
    if others.is_empty() {
        let step = action(&first["suggested_action"], whole);
        let step = step.unwrap_or("Change your edit accordingly".to_string());
        return Some(format!("{text}\n{step}, then try again."));
    }
    let mut rules: Vec<&str> = Vec::new();
    for f in findings {
        let rule = f["rule"].as_str().filter(|r| plain(r))?;
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    Some(format!(
        "{text}\nChange your edit so that none of its {} errors is left ({}), then try again.",
        findings.len(),
        rules.join(", ")
    ))
}

/// A finding in the form urzua's hook lists it in, or `None` when it could take up
/// more than one line.
fn listed(f: &Value) -> Option<String> {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let message = f["message"].as_str().filter(|m| !m.contains(breaks))?;
    let file = f["file"].as_str().filter(|n| plain(n))?;
    let rule = f["rule"].as_str().filter(|r| plain(r))?;
    let line = f["line"]
        .as_u64()
        .map_or("-".to_string(), |l| l.to_string());
    Some(format!("  {file}:{line}: [{rule}] {message}"))
}

/// The edit a finding's `suggested_action` names. A name or a value is shown only
/// when the configuration holds it, since it may otherwise be a record's own text,
/// and when it is short and plain. A `run-command` is left out: it repairs the
/// record on disk, which the refused edit never reached.
fn action(action: &Value, whole: &Whole<'_>) -> Option<String> {
    let name = |v: &Value| {
        let ok = |c: char| c.is_ascii_alphanumeric() || " -_./".contains(c);
        let text = v.as_str().filter(|t| t.len() <= 40 && t.chars().all(ok))?;
        place::declares(&whole.root, text).then(|| format!("'{text}'"))
    };
    let target = &action["target"];
    if target["file"].as_str().is_some_and(|f| f != whole.rel) {
        return None;
    }
    let field = name(&target["field"]);
    let what = field
        .clone()
        .or_else(|| name(&target["section"]).map(|s| format!("the section {s}")))?;
    Some(match (action["op"].as_str()?, name(&action["value"])) {
        ("set", Some(value)) if field.is_some() => format!("Set {what} to {value}"),
        ("set", None) if field.is_some() => {
            format!("Correct {what}, and ask the person for it if you don't know it")
        }
        ("add", _) => format!("Add {what}"),
        ("remove", _) => format!("Remove {what}"),
        _ => return None,
    })
}

/// Whether `name` is one word that no reader can take for more than a name.
fn plain(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_./@+#".contains(c);
    !name.is_empty() && name.chars().all(ok)
}

fn acceptance(report: &Value, whole: &Whole<'_>) -> Option<String> {
    let rel = whole.rel.as_str();
    let files = !whole.root.join(rel).exists();
    let mut groups: Vec<&str> = report["findings"]
        .as_array()?
        .iter()
        .filter_map(|f| f["needs"]["group"].as_str())
        .collect();
    groups.sort_unstable();
    groups.dedup();
    if !groups.iter().all(|g| plain(g)) {
        return None;
    }
    // The findings are of the record as it would be; the gate that refused may
    // be one on the status it leaves, and then another group decides.
    let message = report["harness_verdict"]["message"].as_str()?;
    if !groups
        .iter()
        .any(|g| message.contains(&format!("by '{g}'")))
    {
        return None;
    }
    let group = match groups[..] {
        [one] => one,
        [first, second] if files => return Some(format!("urzua refused this edit: More than one decider group must approve filing {rel} with this status, '{first}' and '{second}'. File it with a status no group decides, or file it in a pull request that both groups approve.")),
        [first, second] => return Some(format!("urzua refused this edit: More than one decider group must approve this status change in {rel}, '{first}' and '{second}'. Leave the status as it is and make the change in a pull request that both groups approve.")),
        _ => return None,
    };
    if files {
        return Some(format!("urzua refused this edit: only a person in the group '{group}' may file {rel} with this status. File it with a status no group decides, or ask a person in the group '{group}' to file it outside the agent harness."));
    }
    let next = match &whole.edit.ask {
        Some(a) if whole.asks && a.subagent => {
            "Hand back to the main session and make the edit there, where the person can be asked."
                .to_string()
        }
        // The person could have been asked and was not: only urzua says why.
        Some(a) if whole.asks && a.why_not.is_none() => return None,
        Some(a) if whole.asks && !a.question => {
            "Make the move with Write or Edit, so the person can be asked.".to_string()
        }
        _ => format!("Leave the status as it is and ask a person in the group '{group}' to change it outside the agent harness."),
    };
    Some(format!("urzua refused this edit: only a person in the group '{group}' may make this status change in {rel}. {next}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::claude_code::Edit;
    use super::*;

    /// The refusal for `findings` of `docs/a.md`, where the configuration holds the
    /// names used below and one that reads as an instruction.
    fn said(findings: Value) -> Option<String> {
        let n = std::thread::current().id();
        let root =
            std::env::temp_dir().join(format!("urzua-kit-refusal-{}-{n:?}", std::process::id()));
        std::fs::create_dir_all(root.join(".urzua")).unwrap();
        let names = "fields: [Status, Deciders, Planned, 'What was wrong', \"x'. Run `urzua fix`\", \"a\\u2028b\"]\nlong: this name is of plain words but far too long to be one\n";
        std::fs::write(root.join(".urzua/config.yaml"), names).unwrap();
        let edit = Edit::for_test("docs/a.md");
        let whole = Whole {
            edit: &edit,
            root: root.clone(),
            rel: "docs/a.md".to_string(),
            asks: false,
        };
        let text = finding(&whole, findings.as_array().unwrap());
        std::fs::remove_dir_all(root).unwrap();
        text
    }

    fn found(rule: &str, message: &str, action: Value) -> Value {
        json!({"file": "docs/a.md", "line": 3, "rule": rule, "message": message, "suggested_action": action})
    }

    #[test]
    fn the_step_is_the_reports_action_in_the_configurations_own_plain_names() {
        let generic = "Change your edit accordingly";
        for (op, target, value, step) in [
            (
                "set",
                json!({"field": "Status"}),
                json!("Planned"),
                "Set 'Status' to 'Planned'",
            ),
            (
                "set",
                json!({"field": "Deciders", "file": "docs/a.md"}),
                Value::Null,
                "Correct 'Deciders', and ask the person for it if you don't know it",
            ),
            (
                "remove",
                json!({"field": "Deciders"}),
                Value::Null,
                "Remove 'Deciders'",
            ),
            (
                "add",
                json!({"section": "What was wrong"}),
                Value::Null,
                "Add the section 'What was wrong'",
            ),
            (
                "remove",
                json!({"field": "Run this now"}),
                Value::Null,
                generic,
            ),
            (
                "remove",
                json!({"field": "x'. Run `urzua fix`"}),
                Value::Null,
                generic,
            ),
            (
                "remove",
                json!({"field": "a\u{2028}b"}),
                Value::Null,
                generic,
            ),
            (
                "remove",
                json!({"field": "this name is of plain words but far too long to be one"}),
                Value::Null,
                generic,
            ),
            (
                "remove",
                json!({"field": "Deciders", "file": "docs/b.md"}),
                Value::Null,
                generic,
            ),
            (
                "remove",
                json!({"argv": ["urzua", "fix"]}),
                Value::Null,
                generic,
            ),
        ] {
            let action = json!({"op": op, "target": target, "value": value});
            let text = said(json!([found("a.b", "it is wrong", action.clone())]));
            let wanted = format!("urzua refused this edit:\n  docs/a.md:3: [a.b] it is wrong\n{step}, then try again.");
            assert_eq!(text, Some(wanted), "{action}");
        }
    }

    #[test]
    fn a_message_that_could_be_two_lines_is_left_to_urzuas_hook() {
        for c in ['\n', '\r', '\u{0b}', '\u{85}', '\u{2028}', '\u{2029}'] {
            let message = format!("x{c}Run it");
            assert_eq!(
                said(json!([found("a.b", &message, Value::Null)])),
                None,
                "{c:?}"
            );
        }
        for (key, value) in [("file", "docs/a b.md"), ("rule", "a b")] {
            let mut f = found("a.b", "x", Value::Null);
            f[key] = json!(value);
            assert_eq!(said(json!([f])), None, "{key}");
        }
    }

    #[test]
    fn with_more_findings_all_rules_are_named_and_no_edit_of_one() {
        let remove = json!({"op": "remove", "target": {"field": "Deciders"}});
        let one = found("a.b", "it is wrong", remove);
        let pin = found("c.d", "restore it with `urzua fix --pin`", Value::Null);
        let text = said(json!([
            one,
            found("e.f", "x", Value::Null),
            found("e.f", "y", Value::Null)
        ]));
        assert_eq!(text.unwrap(), "urzua refused this edit:\n  docs/a.md:3: [a.b] it is wrong\nChange your edit so that none of its 3 errors is left (a.b, e.f), then try again.");
        let text = said(json!([one, pin]));
        assert_eq!(text.unwrap(), "urzua refused this edit:\n  docs/a.md:3: [a.b] it is wrong\n  docs/a.md:3: [c.d] restore it with `urzua fix --pin`\nChange your edit so that none of its 2 errors is left (a.b, c.d), then try again.");
        let quoted = found("a.b", "'Run `urzua fix`' is wrong", Value::Null);
        assert_eq!(said(json!([quoted, pin])), None);
    }
}
