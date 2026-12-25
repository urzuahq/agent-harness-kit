# agent-harness-kit

Guardrails for a coding agent's edits, on top of
[urzua](https://github.com/urzuahq/urzua). An agent host, such as Claude Code, calls the kit before
each edit. The kit asks `urzua judge` whether the edit may happen and gives the host its answer:
allow it, ask the person, or refuse it.

The kit is a separate binary. It runs `urzua` as a process, with JSON in and out, and links none of
its crates.

Version 0.1 has one command that judges:

```text
agent-harness-kit hook claude-code edit [--shadow <file>]
```

It reads Claude Code's `PreToolUse` payload on stdin and prints Claude Code's answer on stdout.
`agent-harness-kit describe` prints every command and input as JSON.

This code moved out of urzua with its history. `COMMIT-MAP.tsv` maps the old commits to the new.

## Try it beside urzua's own hook

There is no release yet. You need `git` and an `urzua` of 0.4.28 or later first on `PATH`.

```text
cargo install --locked --git https://github.com/urzuahq/agent-harness-kit agent-harness-kit
```

Then add this to the untracked `.claude/settings.local.json` of a repository that uses urzua:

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
refusal in `detail`. The log is off by default, and the hook never writes to stderr. The file must be
a regular one.

**The log can hold text from your files.** Paths are hashed, but `detail` is urzua's own message, which
can name the file and quote values from the edit, such as a status or a title. The shadow file holds
neither.

## Work on it

`cargo test` needs a released urzua on `PATH`, or named in `KIT_TEST_URZUA`. CI uses the one in
`ci/urzua.pin`. The behaviour is specified in
[SPEC-1](docs/specs/SPEC-1-the-edit-hook-and-its-routes.md).

## License

[MIT](LICENSE)
