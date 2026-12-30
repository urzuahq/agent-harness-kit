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
    let findings = verdict["findings"].as_array()?;
    if !findings.is_empty() {
        return finding(rel, findings);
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

/// The first finding, and the command of another where urzua names one: a command
/// left out invites an agent to write by hand what the command writes.
fn finding(rel: &str, findings: &[Value]) -> Option<String> {
    let mut all = findings.iter().map(|f| {
        let message = f["message"].as_str().unwrap_or("");
        clauses(message)
            .into_iter()
            .map(|c| (squeezed(c), names_a_command(c)))
            .collect::<Vec<_>>()
    });
    let first = all.next()?;
    let commands = |clauses: &[(String, bool)]| clauses.iter().any(|(_, named)| *named);
    let other = if commands(&first) {
        None
    } else {
        all.find(|clauses| commands(clauses))
    };
    let joined = |clauses: &[(String, bool)]| {
        let texts: Vec<&str> = clauses.iter().map(|(c, _)| c.as_str()).collect();
        texts.join("; ")
    };
    let (cause, _) = first.first()?;
    let steps: Vec<String> = Some(joined(&first[1..]))
        .filter(|s| !s.is_empty())
        .map(|s| sentence(&s))
        .into_iter()
        .chain(action(&findings[0]["suggested_action"], rel))
        .collect();
    let step = if steps.is_empty() {
        "Fix that in your edit".to_string()
    } else {
        steps.join(". ")
    };
    let one = other.map_or(String::new(), |clauses| {
        format!(" (for one of them: {})", joined(&clauses[1..]))
    });
    let rest = match findings.len() - 1 {
        0 => String::new(),
        more => format!(
            " fix the {more} more that `urzua check --stdin-path {rel}` lists for your text{one},"
        ),
    };
    Some(format!(
        "urzua refused this edit: {cause}. {step},{rest} then try again."
    ))
}

/// `clause` as the start of a sentence, unless it starts with a name.
fn sentence(clause: &str) -> String {
    let word = clause.split(' ').next().unwrap_or("");
    if word.is_empty() || !word.chars().all(|c| c.is_ascii_lowercase()) {
        return clause.to_string();
    }
    let (first, rest) = clause.split_at(1);
    first.to_uppercase() + rest
}

/// The edit a finding's `suggested_action` names. A `run-command` is left out: it
/// repairs the record on disk, which the refused edit never reached.
fn action(action: &Value, rel: &str) -> Option<String> {
    let target = &action["target"];
    let field = target["field"].as_str();
    let what = match field {
        Some(field) => format!("'{field}'"),
        None => format!("the section '{}'", target["section"].as_str()?),
    };
    let place = match target["file"].as_str() {
        Some(file) if file != rel => file,
        _ => "your edit",
    };
    Some(match (action["op"].as_str()?, action["value"].as_str()) {
        ("set", Some(value)) if field.is_some() => format!("Set {what} to '{value}' in {place}"),
        ("set", _) if field.is_some() => format!("Give {what} a valid value in {place}"),
        ("set", _) => format!("Correct {what} in {place}"),
        ("add", _) => format!("Add {what} in {place}"),
        ("remove", _) => format!("Remove {what} in {place}"),
        _ => return None,
    })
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

/// Whether urzua names a command of its own in `clause`, a record's text apart.
fn names_a_command(clause: &str) -> bool {
    let quotes = spans(clause).unwrap_or_default();
    let mut quotes = quotes.into_iter().map(|q| &clause[q.start - 1..]);
    quotes.any(|q| q.starts_with("`urzua "))
}

/// The clauses of a finding's message: the cause, then what to do about it, up to
/// the first command. One that begins with a word of the cause (`item 2 ...`) is one
/// more cause of the same kind and is left out.
fn clauses(message: &str) -> Vec<&str> {
    let line = message.lines().next().unwrap_or("").trim_end_matches('.');
    let mut all = Vec::new();
    let mut from = 0;
    for (at, _) in line.match_indices([';', '.']) {
        let Some(rest) = line[at + 1..].strip_prefix(' ') else {
            continue;
        };
        if at > from && (spans(&line[from..at]).is_some() || spans(rest).is_some()) {
            all.push(&line[from..at]);
            from = at + 2;
        }
    }
    all.push(&line[from..]);
    let cause = all.remove(0);
    let own = words(cause);
    all.retain(|c| {
        let first = c.split(' ').next().unwrap_or("");
        !first.is_empty() && (names_a_command(c) || !own.contains(&first))
    });
    let command = all.iter().position(|c| names_a_command(c));
    all.truncate(command.map_or(all.len(), |at| at + 1));
    all.insert(0, cause);
    all
}

/// The words of `clause` that are not in a quote, or the first where a quote is left
/// open.
fn words(clause: &str) -> Vec<&str> {
    let Some(quotes) = spans(clause) else {
        return clause.split(' ').take(1).collect();
    };
    let mut from = 0;
    let mut out = Vec::new();
    for quote in quotes {
        out.extend(clause[from..quote.start].split(' '));
        from = quote.end;
    }
    out.extend(clause[from..].split(' '));
    out
}

/// Where the outermost quotes of `text` are, in `"` or backticks, or `None` when a
/// quote or a bracket is left open. A `"` quote is a record's own text: it may hold
/// quotes of its own, and nothing else in it is read.
fn spans(text: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut found = Vec::new();
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let after = text[at + c.len_utf8()..].chars().next().unwrap_or(' ');
        let within = open.last().map_or(' ', |(mark, _)| *mark);
        let closes = match (within, c) {
            ('`', '`') | ('(', ')') => true,
            ('"', '"') => !after.is_alphanumeric(),
            _ => false,
        };
        if closes {
            let (_, from) = open.pop()?;
            if c != ')' && !open.iter().any(|(mark, _)| *mark != '(') {
                found.push(from + 1..at);
            }
        } else if within != '`' && c == '"' && !before.is_alphanumeric()
            || !matches!(within, '`' | '"') && matches!(c, '`' | '(')
        {
            open.push((c, at));
        } else if within != '`' && c == '"' || !matches!(within, '`' | '"') && c == ')' {
            return None;
        }
        before = c;
    }
    open.is_empty().then_some(found)
}

/// The longest quote shown whole, and how much of a longer one's two ends is.
const QUOTE: usize = 90;
const ENDS: (usize, usize) = (55, 25);

/// `text` with the middle of each long quote left out; a command stays whole, and
/// so does every word of urzua's own.
fn squeezed(text: &str) -> String {
    let mut out = text.to_string();
    for span in spans(text).unwrap_or_default().into_iter().rev() {
        let quote: Vec<char> = text[span.clone()].chars().collect();
        let command = ["urzua ", "--"]
            .iter()
            .any(|c| text[span.clone()].starts_with(c));
        if quote.len() > QUOTE && !command {
            let head: String = quote[..ENDS.0].iter().collect();
            let tail: String = quote[quote.len() - ENDS.1..].iter().collect();
            out.replace_range(
                span,
                &format!("{}...{}", head.trim_end(), tail.trim_start()),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn said(findings: Value) -> String {
        let text = finding("docs/a.md", findings.as_array().unwrap()).unwrap();
        text.strip_prefix("urzua refused this edit: ")
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_long_quote_is_cut_in_the_middle_and_the_cause_after_it_stays() {
        let item = format!(
            "The first; `urzua check` words {}the last words.",
            "x ".repeat(90)
        );
        let message = format!("MILE-1 is Done but item 1 \"{item}\" is unresolved: no evidence clause; MILE-1 is Done but item 2 \"y\" is unresolved: no evidence clause");
        let action = json!({"kind": "edit-field", "op": "set", "target": {"file": "docs/a.md", "field": "Status"}, "value": "Planned"});
        assert_eq!(
            said(json!([{"message": message, "suggested_action": action}])),
            "MILE-1 is Done but item 1 \"The first; `urzua check` words x x x x x x x x x x x x...x x x x x the last words.\" is unresolved: no evidence clause. Set 'Status' to 'Planned' in your edit, then try again."
        );
    }

    #[test]
    fn the_same_cause_of_another_item_is_no_step() {
        let message = "Status is 'S', but not every item is waived: item 1 \"x\": it resolves; item 2 \"add y\": it resolves; add the waiver";
        assert_eq!(
            said(json!([{"message": message}])),
            "Status is 'S', but not every item is waived: item 1 \"x\": it resolves. Add the waiver, then try again."
        );
    }

    #[test]
    fn the_clause_that_says_what_to_do_is_the_next_step_even_after_a_quote_cut_open() {
        let message = "the section `## A` changed: \"He said \"Keep; the\" became \"It\"; add an amendment section instead of editing what was decided";
        assert_eq!(
            said(json!([{"message": message}])),
            "the section `## A` changed: \"He said \"Keep; the\" became \"It\". Add an amendment section instead of editing what was decided, then try again."
        );
    }

    #[test]
    fn a_command_is_whole_and_shown_when_a_later_finding_names_it() {
        let long = "docs/".to_string() + &"long-".repeat(30) + "name.md";
        let command = format!("`urzua fix --pin --ids {long} --reason \"<why; how>\"`");
        let pin = format!("the pin on 'x' was removed; restore the pin; else run {command}; to move it, do another thing");
        assert_eq!(
            said(json!([{"message": pin}])),
            format!(
                "the pin on 'x' was removed. Restore the pin; else run {command}, then try again."
            )
        );
        assert_eq!(
            said(json!([{"message": "field 'A' is empty"}, {"message": pin}])),
            format!("field 'A' is empty. Fix that in your edit, fix the 1 more that `urzua check --stdin-path docs/a.md` lists for your text (for one of them: restore the pin; else run {command}), then try again.")
        );
    }

    #[test]
    fn a_message_of_one_clause_gets_the_step_of_its_action_or_a_plain_one() {
        assert_eq!(
            said(json!([{"message": "see docs/a.md (e.g. \"A-1\"; not B)."}])),
            "see docs/a.md (e.g. \"A-1\"; not B). Fix that in your edit, then try again."
        );
        for (op, target, step) in [
            ("remove", json!({"field": "F"}), "Remove 'F' in your edit"),
            (
                "set",
                json!({"field": "F", "file": "docs/b.md"}),
                "Give 'F' a valid value in docs/b.md",
            ),
            (
                "add",
                json!({"section": "What"}),
                "Add the section 'What' in your edit",
            ),
        ] {
            let action = json!({"op": op, "target": target});
            assert_eq!(
                said(json!([{"message": "it is wrong; ", "suggested_action": action}])),
                format!("it is wrong. {step}, then try again.")
            );
        }
    }
}
