//! What an agent reads when an edit is refused: one sentence with the reason
//! and one with what to do next. The rest is in the judge report, and in the
//! log line's `detail`.

use serde_json::Value;

use super::claude_code::Edit;

/// The refusal for a judge report that blocks, or `None` for one whose cause
/// the kit has no words for, which urzua's own hook then answers.
pub fn text(report: &Value, rel: &str, edit: &Edit, asks: bool) -> Option<String> {
    let verdict = &report["harness_verdict"];
    if let Some(first) = verdict["findings"].get(0) {
        return finding(rel, first, verdict["findings"].as_array()?.len());
    }
    if verdict["message"].as_str()?.contains("did NOT judge") {
        return None;
    }
    match report["verdict"]["reasons"][0]["rule"].as_str()? {
        "harness.acceptance" => Some(acceptance(report, rel, edit, asks)),
        "harness.protected-paths" => Some(format!(
            "urzua refused this edit: {rel} is a protected path. Leave it as it is and ask a person to make this change outside this session."
        )),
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

fn acceptance(report: &Value, rel: &str, edit: &Edit, asks: bool) -> String {
    let group = report["findings"]
        .as_array()
        .and_then(|fs| fs.iter().find_map(|f| f["needs"]["group"].as_str()));
    let who = group.map_or("a person".to_string(), |g| {
        format!("a person in the group '{g}'")
    });
    let next = match &edit.ask {
        Some(a) if asks && a.subagent => {
            "Hand back to the main session and make the edit there, where the person can be asked."
                .to_string()
        }
        Some(a) if asks && !a.question => {
            "Make the move with Write or Edit, so the person can be asked.".to_string()
        }
        _ => format!("Leave the status as it is and ask {who} to change it outside this session."),
    };
    format!("urzua refused this edit: only {who} may make this status change in {rel}. {next}")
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
