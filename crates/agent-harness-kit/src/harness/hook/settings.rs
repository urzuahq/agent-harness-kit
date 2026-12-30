//! The entry for the host's settings that runs the kit's hook.

use std::time::{Duration, Instant};

use serde_json::json;

use super::urzua::{self, Urzua};
use super::{claude_code, place, MARGIN, TIMEOUT};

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
    let edit = json!({"type": "command", "command": command(hook - LATE), "timeout": 2 * hook});
    let start = json!({"type": "command", "command": NOTICE, "timeout": 10});
    let settings = json!({"hooks": {
        "PreToolUse": [{"matcher": "Write|Edit|MultiEdit|NotebookEdit|mcp__.*", "hooks": [edit]}],
        "SessionStart": [{"matcher": "startup|resume", "hooks": [start]}],
    }});
    Ok(format!("{settings:#}\n"))
}

/// How long before the end of the hook's time the entry stops a kit that hangs. The
/// kit gives up by itself a little earlier.
const LATE: u64 = 10;
const _: () = assert!(LATE < MARGIN);

/// Gives the kit a call that edits nothing when a session starts, and tells the
/// person when it does not answer: the edit's entry falls back without a word.
const NOTICE: &str = r#"if ahk_out=$(\printf '{"tool_name":"none"}' | AGENT_HARNESS_KIT_LOG= agent-harness-kit hook claude-code edit 2>/dev/null) && [ "$ahk_out" = '{}' ]; then :; else \printf '%s\n' '{"systemMessage":"agent-harness-kit does not work here, so urzua\u0027s hook, if it is installed, decides on each edit instead. To see why, run: agent-harness-kit --version"}'; fi"#;

/// The kit's hook in a shell. The host lets an edit through when a hook fails, so
/// anything but an answer of the kit's hands the same payload to the command of
/// urzua's installed hook.
///
/// The first commands undo what the environment can set: an exported name of the
/// entry's, or `allexport`, would put the payload into the environment of every
/// child, where a large one stops them from starting; and the user's functions and
/// aliases stand in for the commands that carry the payload and stop a kit that hangs.
///
/// The kit runs in the background, `$1` being its process, and the shell waits for
/// it. A watcher beside it looks once a second whether it still runs, and kills it
/// after `seconds`; it ends by itself, since a shell that is killed can leave its
/// `sleep` behind. It must hold none of the pipes the shell and the host read to
/// their end.
fn command(seconds: u64) -> String {
    format!(
        r#"set +aeu; unset ahk_in ahk_out; unset -f cat printf sleep kill 2>/dev/null; ahk_in=$(\cat); if ahk_out=$(\printf '%s' "$ahk_in" | {{ agent-harness-kit hook {} edit <&3 & set -- $!; (ahk_n=0; while sleep 1 && kill -0 $1; do ahk_n=$((ahk_n+1)); [ $ahk_n -lt {seconds} ] || kill -9 $1; done) </dev/null >/dev/null 2>&1 3<&- & wait $1; exit; }} 3<&0); then case $ahk_out in '{{}}'|'{{"hookSpecificOutput": {{"hookEventName": "'*'}}}}'|'{{"systemMessage": "'*'}}') \printf '%s\n' "$ahk_out"; exit 0;; esac; fi; \printf '%s' "$ahk_in" | {{ {}; }}"#,
        claude_code::NAME,
        urzua::INSTALLED.trim_end()
    )
}
