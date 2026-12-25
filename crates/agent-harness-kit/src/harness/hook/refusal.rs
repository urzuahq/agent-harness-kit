//! What an agent reads when an edit is refused: one sentence with the reason
//! and one with what to do next. The rest is in the judge report, and in the
//! log line's `detail`.

use std::path::Path;

use serde_json::Value;

use super::Whole;

/// The refusal for a judge report that blocks, or `None` where the kit is not
/// sure of a true short sentence, which urzua's own hook then answers in full.
pub fn text(report: &Value, whole: &Whole<'_>) -> Option<String> {
    let verdict = &report["harness_verdict"];
    let rel = whole.rel.as_str();
    if let Some(first) = verdict["findings"].get(0) {
        return finding(rel, first, verdict["findings"].as_array()?.len());
    }
    let message = verdict["message"].as_str()?;
    if message.contains("did NOT judge") || message.contains("The same write also reaches") {
        return None;
    }
    let named = Path::new(verdict["path"].as_str()?);
    let named = named.strip_prefix(&whole.root).unwrap_or(named).to_str()?;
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

fn finding(rel: &str, first: &Value, count: usize) -> Option<String> {
    let reason = first_sentence(first["message"].as_str()?);
    let next = match count {
        1 => "Fix that in your edit and try again.".to_string(),
        n => format!(
            "Fix that and the {} more that `urzua check --stdin-path {rel}` lists for your text, then try again.",
            n - 1
        ),
    };
    Some(format!(
        "urzua refused this edit to {rel}: {reason}. {next}"
    ))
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

const LONGEST: usize = 200;

/// The first sentence or clause of `message`, without its closing mark.
fn first_sentence(message: &str) -> String {
    let line = message.lines().next().unwrap_or("");
    let end = [". ", "; "]
        .iter()
        .filter_map(|m| line.find(m))
        .min()
        .unwrap_or(line.len());
    let sentence = line[..end].trim_end_matches('.');
    if sentence.chars().count() <= LONGEST {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(LONGEST).collect();
    format!("{cut}...")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_is_cut_to_its_first_sentence() {
        assert_eq!(
            first_sentence("the field 'Status' is blank; name one. Then stop.\n  more"),
            "the field 'Status' is blank"
        );
        assert_eq!(first_sentence("see docs/a.md."), "see docs/a.md");
        assert_eq!(first_sentence(&"é".repeat(300)).chars().count(), 203);
    }
}
