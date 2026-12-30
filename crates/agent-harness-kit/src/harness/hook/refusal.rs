//! What an agent reads when an edit is refused: one sentence with the reason
//! and one with what to do next. The rest is in the judge report, and in the
//! log line's `detail`.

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

/// The first finding's message as urzua wrote it, the rules the others break, and
/// the edit the report's action names. A message can quote a record, so nothing is
/// read out of it: a second one is shown, whole too, where it may hold a command
/// that an agent must not replace by hand.
fn finding(whole: &Whole<'_>, findings: &[Value]) -> Option<String> {
    let message = |f: &Value| {
        let line = f["message"]
            .as_str()
            .filter(|m| !m.contains(['\n', '\r']))?;
        Some(line.trim_end_matches('.').to_string())
    };
    let commands = |f: &&Value| f["message"].as_str().is_some_and(|m| m.contains("`urzua "));
    let (first, others) = findings.split_first()?;
    let shown = others
        .iter()
        .find(|f| commands(f) && !commands(&first))
        .map(message);
    let mut broken: Vec<(&str, usize)> = Vec::new();
    for f in others {
        let rule = f["rule"].as_str().filter(|r| plain(r))?;
        match broken.iter_mut().find(|(r, _)| *r == rule) {
            Some((_, n)) => *n += 1,
            None => broken.push((rule, 1)),
        }
    }
    let broken: Vec<String> = broken
        .iter()
        .map(|(rule, n)| match n {
            1 => rule.to_string(),
            n => format!("{rule} ({n} times)"),
        })
        .collect();
    let mut text = format!("urzua refused this edit: {}.", message(first)?);
    if !others.is_empty() {
        text += &format!(" It also breaks {}.", broken.join(", "));
    }
    if let Some(also) = shown {
        text += &format!(" One of those: {}.", also?);
    }
    let step = action(&first["suggested_action"], whole);
    text += &format!(
        " {}{}, then try again.",
        step.as_deref().unwrap_or("Change your edit accordingly"),
        if others.is_empty() {
            ""
        } else {
            " and fix the rest"
        }
    );
    Some(text)
}

/// The edit a finding's `suggested_action` names, in words the configuration holds:
/// a name or a value that is not there may be a record's own text, and is not shown.
/// A `run-command` is left out: it repairs the record on disk, which the refused
/// edit never reached.
fn action(action: &Value, whole: &Whole<'_>) -> Option<String> {
    let declared = |v: &Value| {
        let text = v.as_str().filter(|t| place::declares(&whole.root, t))?;
        Some(text.to_string())
    };
    let target = &action["target"];
    let field = declared(&target["field"]).map(|f| format!("'{f}'"));
    let what = field
        .clone()
        .or_else(|| declared(&target["section"]).map(|s| format!("the section '{s}'")))?;
    let place = match target["file"].as_str() {
        Some(file) if file != whole.rel => Some(file).filter(|f| plain(f))?,
        _ => "your edit",
    };
    Some(match (action["op"].as_str()?, declared(&action["value"])) {
        ("set", Some(value)) if field.is_some() => format!("Set {what} to '{value}' in {place}"),
        ("set", _) if field.is_some() => format!("Give {what} a valid value in {place}"),
        ("set", _) => format!("Correct {what} in {place}"),
        ("add", _) => format!("Add {what} in {place}"),
        ("remove", _) => format!("Remove {what} in {place}"),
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
