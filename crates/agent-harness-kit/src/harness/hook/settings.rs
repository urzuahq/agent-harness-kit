//! The entry for the host's settings that runs the kit's hook.

use std::time::Instant;

use serde_json::json;

use super::{budget, claude_code, urzua, MARGIN};

/// The settings to add to Claude Code's, for the current directory's repository.
/// The timeout holds the hook's time twice: once for a kit that fails at the very
/// end of it, and once for urzua's hook after it.
pub fn text() -> String {
    let here = std::env::current_dir().unwrap_or_default();
    let hook = budget(&here, Instant::now()).as_secs() + MARGIN;
    let entry = json!({"type": "command", "command": command(), "timeout": 2 * hook});
    let settings = json!({"hooks": {"PreToolUse": [{
        "matcher": "Write|Edit|MultiEdit|NotebookEdit|mcp__.*", "hooks": [entry],
    }]}});
    format!("{settings:#}\n")
}

/// The kit's hook in a shell. The host lets an edit through when a hook fails, so
/// anything but an answer of the kit's hands the same payload to the command of
/// urzua's installed hook.
fn command() -> String {
    format!(
        r#"p=$(cat); if o=$(printf '%s' "$p" | agent-harness-kit hook {} edit); then case $o in '{{}}'|'{{"hookSpecificOutput":'*'}}'|'{{"systemMessage":'*'}}') printf '%s\n' "$o"; exit 0;; esac; fi; printf '%s' "$p" | {{ {}; }}"#,
        claude_code::NAME,
        urzua::INSTALLED.trim_end()
    )
}
