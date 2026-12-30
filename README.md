# agent-harness-kit

Guardrails for a coding agent's edits, on top of
[urzua](https://github.com/urzuahq/urzua). An agent host, such as Claude Code, calls the kit before
each edit. The kit asks `urzua judge` whether the edit may happen and gives the host its answer:
allow it, ask the person, or refuse it.

The kit is a separate binary. It runs `urzua` as a process, with JSON in and out, and links none of
its crates.

One command judges, and one prints the settings that run it:

```text
agent-harness-kit hook claude-code edit [--shadow <file>]
agent-harness-kit settings claude-code
```

The first reads Claude Code's `PreToolUse` payload on stdin and prints Claude Code's answer on
stdout, `{}` when it has nothing to say.
`agent-harness-kit describe` prints every command and input as JSON.

This code moved out of urzua with its history. `COMMIT-MAP.tsv` maps the old commits to the new.

## Install

There is no release yet. You need `git` and an `urzua` of 0.4.28 or later first on `PATH`.

```text
cargo install --locked --git https://github.com/urzuahq/agent-harness-kit agent-harness-kit
```

To let the kit decide, put what `agent-harness-kit settings claude-code` prints into the Claude Code
settings of a repository that uses urzua. The `PreToolUse` entry replaces the one of urzua's own edit
hook. The `SessionStart` entry goes beside urzua's own, which stays:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "hooks": [
          {
            "command": "set +aeu; unset ahk_in ahk_out; unset -f cat printf sleep kill 2>/dev/null; ahk_in=$(\\cat); if ahk_out=$(\\printf '%s' \"$ahk_in\" | { agent-harness-kit hook claude-code edit <&3 & set -- $!; (ahk_n=0; while sleep 1 && kill -0 $1; do ahk_n=$((ahk_n+1)); [ $ahk_n -lt 110 ] || kill -9 $1; done) </dev/null >/dev/null 2>&1 3<&- & wait $1; exit; } 3<&0); then case $ahk_out in '{}'|'{\"hookSpecificOutput\": {\"hookEventName\": \"'*'}}'|'{\"systemMessage\": \"'*'}') \\printf '%s\\n' \"$ahk_out\"; exit 0;; esac; fi; \\printf '%s' \"$ahk_in\" | { if command -v urzua >/dev/null 2>&1 && o=$(urzua harness hook claude-code edit); then [ -z \"$o\" ] || printf '%s\\n' \"$o\"; exit 0; else c=$?; fi; cat >/dev/null 2>&1; if command -v urzua >/dev/null 2>&1; then w=\"urzua exited $c: it may be a release older than urzua harness hook\"; else w=\"urzua is not on PATH\"; fi; found=\"\"; for s in \"${CLAUDE_PROJECT_DIR:-}\" \"$PWD\"; do [ -n \"$s\" ] || continue; d=$(cd \"$s\" 2>/dev/null && pwd -P); [ -n \"$d\" ] || d=$s; while [ -n \"$d\" ]; do if [ -e \"$d/.urzua/config.yaml\" ]; then found=1; break; fi; n=$(dirname \"$d\"); [ \"$n\" = \"$d\" ] && break; d=$n; done; done; [ -n \"$found\" ] || exit 0; printf '%s\\n' '{\"systemMessage\":\"{\\\"error\\\":\\\"urzua harness: the editor hook could NOT run ('\"$w\"'), so this edit was NOT judged and goes ahead; CI will judge the change. Install or upgrade urzua, then run: urzua harness status\\\",\\\"error_kinds\\\":[\\\"environment\\\"],\\\"next_action\\\":null,\\\"next_action_argv\\\":null,\\\"next_action_inputs\\\":[],\\\"next_action_reason\\\":null,\\\"schema_version\\\":1,\\\"status\\\":\\\"not-run\\\"}\"}'; exit 0; }",
            "timeout": 240,
            "type": "command"
          }
        ],
        "matcher": "Write|Edit|MultiEdit|NotebookEdit|mcp__.*"
      }
    ],
    "SessionStart": [
      {
        "hooks": [
          {
            "command": "if ahk_out=$(\\printf '{\"tool_name\":\"none\"}' | AGENT_HARNESS_KIT_LOG= agent-harness-kit hook claude-code edit 2>/dev/null) && [ \"$ahk_out\" = '{}' ]; then :; else \\printf '%s\\n' '{\"systemMessage\":\"agent-harness-kit does not work here, so urzua\\u0027s hook, if it is installed, decides on each edit instead. To see why, run: agent-harness-kit --version\"}'; fi",
            "timeout": 10,
            "type": "command"
          }
        ],
        "matcher": "startup|resume"
      }
    ]
  }
}
```

**Use the whole entry, not the bare command.** Claude Code lets an edit through when its hook fails.
The entry therefore runs the kit in a shell. When the kit is missing, crashes, is killed, exits with
an error or prints something that does not begin and end like its answers, `urzua harness hook
claude-code edit` decides on the same edit. A kit that hangs is stopped after 110 seconds, shortly after
it should have given up by itself, and then urzua's hook decides too. When urzua is missing as well, the
entry says so as urzua's own does. The entry looks at the two ends of the answer and does not parse it
as JSON.

**The second entry tells you when the kit does not work.** At the start of a session it gives the kit a
call that edits nothing, and shows you one line when the kit does not answer. The edits themselves stay
quiet, also when a kit that passed this call fails or hangs on them.

The timeout is twice your `harness.limits.hook_timeout_seconds` (120 unless set), so that urzua's hook
still has its whole time after a kit that failed late. **Run the command in your repository, and again
after you raise that setting.** Where the configuration may set it and no urzua can say to what, the
command prints a `not-run` report and exits 2.

**Claude Code lets the edit through when it stops the hook at the entry's timeout**, as it does with
urzua's hook today. Your pull request check catches such an edit.

**A file can change between the check and the write.** Claude Code then puts the checked edit on top of
the change that nobody checked. No hook before the write can prevent that; your pull request check judges
the result.

**urzua does not know the edit's entry.** Once it is in place of urzua's own, `urzua harness status` reports
`drift` for it, and `urzua harness install` ends `not-run`, because the entry was changed.

## See it in a real session

`scripts/live-session.sh start` makes a throwaway repository with this branch's kit in it, and says
what to run. In about three minutes you approve one status move and refuse another, a file changes
during a check, and a second hook runs beside the kit. `scripts/live-session.sh check <folder>` then says
what passed, and `clean <folder>` removes it all.

## Try it beside urzua's own hook

Leave urzua's entry as it is, and add this to the untracked `.claude/settings.local.json`:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Write|Edit|MultiEdit|NotebookEdit|mcp__.*",
        "hooks": [
          {
            "type": "command",
            "command": "agent-harness-kit hook claude-code edit --shadow \"$HOME/.agent-harness-kit-shadow.jsonl\"",
            "timeout": 240
          }
        ]
      }
    ]
  }
}
```

With `--shadow` the kit decides nothing. urzua's installed hook still decides, and each edit adds
one line to the file: the kit's answer, urzua's answer, whether they are equal, and how long each
took. Without `--shadow` the kit's answer counts.

Each side has the whole time of the hook to itself, so the host's timeout is twice the hook's: 240
seconds, or twice your `harness.limits.hook_timeout_seconds`. An edit of a record waits longer while
the shadow runs.

A kit that runs out of time, crashes or panics is logged with `kit.failed` and `equal: false`, and
counts against the comparison. `skipped` is only for an edit that is not compared: one with an
override, with a configured path judge, or with no urzua on `PATH`.

## What still goes through urzua's own hook

The kit hands these edits, unchanged, to the command `urzua harness install` writes for the hook, and
passes its answer on byte for byte:

- an edit with an override set (`URZUA_HOOK_OVERRIDE`);
- a gated status move where the host shows no prompt and the person is asked through the agent's
  question tool instead;
- an MCP call that is not one whole-file write, or is too large;
- a file outside the session's repository, or a path with `..`;
- any edit while it takes a shell to say which urzua runs, as with a `PATH` entry that is not absolute;
- a session or a file in a subfolder with its own configuration, a nested repository or a linked worktree;
- a call the kit finds no file in, such as an MCP tool that reads;
- an edit the kit cannot work out, such as one whose old text is not in the file;
- a payload, or a configuration, that cannot be read;
- a repository with its own `harness.guardrails.protected-paths.judge`;
- any edit `urzua judge` says it did not judge.

The other hooks (after a command, at session start, around a question) and `urzua harness install`
are still urzua's.

## When urzua cannot answer

| Case | What happens |
|---|---|
| No urzua is found | What urzua's installed hook does: the edit goes ahead with a `not-run` report. CI still judges the change. |
| The urzua found says it is older than 0.4.28 | The edit is refused, naming that urzua, its version and the version needed. |
| `urzua describe` or `urzua judge` fails in any way | urzua's own hook decides. |
| That hook gives no answer either | The configuration decides: refused unless every configuration that governs the edit surely lets an unjudged edit through (`on_unjudged`), else let through with a message. |
| No answer before the deadline | The edit is refused. |

The deadline is urzua's `harness.limits.hook_timeout_seconds` (120 seconds unless set) less 15. SPEC-1
lists every way an edit can go through without a verdict from urzua.

## Which route answered

Set `AGENT_HARNESS_KIT_LOG` to a file, and each edit adds one JSON line: the `route` (`judge`,
`urzua-harness`, or `kit` when the kit answered alone), why, the verdict, and urzua's full text for a
refusal in `detail`. No line for an edit means that the kit failed and urzua's hook decided. The log is off by default, and the hook never writes to stderr. The file must be
a regular one.

**The log can hold text from your files.** Paths are hashed, but `detail` is urzua's own message, which
can name the file and quote values from the edit, such as a status or a title. The shadow file holds
neither.

## Work on it

`scripts/replay/replay.py <folder with clones>` replays the history of urzuahq's repositories through the
kit and urzua's hook. [The evidence of 2026-12-30](docs/evidence/replay-2026-12-30.md) says what it gave.

`cargo test` needs a released urzua on `PATH`, or named in `KIT_TEST_URZUA`. CI uses the one in
`ci/urzua.pin`. The behaviour is specified in
[SPEC-1](docs/specs/SPEC-1-the-edit-hook-and-its-routes.md).

## License

[MIT](LICENSE)
