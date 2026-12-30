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
        let urzua = Urzua::plain(Instant::now() + Duration::from_secs(TIMEOUT));
        urzua.and_then(|u| u.hook_timeout(&here)).ok_or("the configuration here may set harness.limits.hook_timeout_seconds, and no urzua on PATH says what it makes of it, so the timeout the entry needs is not known; run this where `urzua harness limits` works")?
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
/// The first commands undo what the environment can set: a name it exports, or
/// `allexport`, would put the payload into the environment of every child, where a
/// large one stops them from starting; the functions and aliases of the user's stand
/// in for the two commands that carry the payload.
fn command() -> String {
    format!(
        r#"set +aeu; unset p o; unset -f cat printf 2>/dev/null; p=$(\cat); if o=$(\printf '%s' "$p" | agent-harness-kit hook {} edit); then case $o in '{{}}'|'{{"hookSpecificOutput": {{"hookEventName": "'*'}}}}'|'{{"systemMessage": "'*'}}') \printf '%s\n' "$o"; exit 0;; esac; fi; \printf '%s' "$p" | {{ {}; }}"#,
        claude_code::NAME,
        urzua::INSTALLED.trim_end()
    )
}
