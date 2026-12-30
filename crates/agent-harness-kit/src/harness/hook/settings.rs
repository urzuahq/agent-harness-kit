//! The entry for the host's settings that runs the kit's hook.

use std::time::{Duration, Instant};

use serde_json::json;

use super::urzua::{self, Urzua};
use super::{claude_code, place, TIMEOUT};

/// The settings to add to Claude Code's, for the current directory's repository, or
/// why the timeout they need is not known. It holds the hook's time twice: once for
/// a kit that fails at the very end of it, and once for urzua's hook after it.
pub fn text() -> Result<String, &'static str> {
    let here = std::env::current_dir().map_err(|_| "the current directory cannot be read")?;
    let hook = if place::may_set_the_timeout(&here) {
        let limit = Duration::from_secs(TIMEOUT);
        let urzua = Urzua::plain(Instant::now() + limit).ok_or("the configuration here may set harness.limits.hook_timeout_seconds, and no urzua to ask was found on PATH, so the timeout the entry needs is not known")?;
        urzua.hook_timeout(&here).ok_or("the configuration here may set harness.limits.hook_timeout_seconds, and urzua did not say to what, so the timeout the entry needs is not known; `urzua harness limits` says why")?
    } else {
        TIMEOUT
    };
    let entry = json!({"type": "command", "command": command(), "timeout": 2 * hook});
    let settings = json!({"hooks": {"PreToolUse": [{
        "matcher": "Write|Edit|MultiEdit|NotebookEdit|mcp__.*", "hooks": [entry],
    }]}});
    Ok(format!("{settings:#}\n"))
}

/// The kit's hook in a shell. The host lets an edit through when a hook fails, so
/// anything but an answer of the kit's hands the same payload to the command of
/// urzua's installed hook.
///
/// The first commands undo what the environment can set: an exported name of the
/// entry's, or `allexport`, would put the payload into the environment of every
/// child, where a large one stops them from starting; and the user's functions and
/// aliases stand in for the two commands that carry the payload.
fn command() -> String {
    format!(
        r#"set +aeu; unset ahk_in ahk_out; unset -f cat printf 2>/dev/null; ahk_in=$(\cat); if ahk_out=$(\printf '%s' "$ahk_in" | agent-harness-kit hook {} edit); then case $ahk_out in '{{}}'|'{{"hookSpecificOutput": {{"hookEventName": "'*'}}}}'|'{{"systemMessage": "'*'}}') \printf '%s\n' "$ahk_out"; exit 0;; esac; fi; \printf '%s' "$ahk_in" | {{ {}; }}"#,
        claude_code::NAME,
        urzua::INSTALLED.trim_end()
    )
}
