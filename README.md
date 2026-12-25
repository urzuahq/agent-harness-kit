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
            "timeout": 120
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

Both answers are taken for each line, so an edit of a record waits longer while the shadow runs.

## What still goes through urzua's own hook

The kit hands these edits, unchanged, to `urzua harness hook claude-code edit` and passes its answer
on byte for byte:

- an edit with an override set (`URZUA_HOOK_OVERRIDE`);
- a gated status move where the host shows no prompt and the person is asked through the agent's
  question tool instead;
- an MCP call that is not one whole-file write, or is too large;
- a file outside the session's repository, or a path with `..`;
- an edit the kit cannot work out, such as one whose old text is not in the file;
- a payload, or a configuration, that cannot be read;
- a repository with its own `harness.guardrails.protected-paths.judge`;
- any edit `urzua judge` says it did not judge.

The other hooks (after a command, at session start, around a question) and `urzua harness install`
are still urzua's.

## When urzua cannot answer

| Case | What happens |
|---|---|
| No urzua on `PATH`, or it does not start | The edit goes ahead with a `not-run` report. CI still judges the change. |
| The urzua found first has no `judge` command | The edit is refused, naming that urzua, its version and the version needed. |
| No answer before the deadline | The edit is refused. |

The deadline is urzua's `harness.limits.hook_timeout_seconds` (120 seconds unless set) less 15.

## Which route answered

Set `AGENT_HARNESS_KIT_LOG` to a file, and each edit adds one JSON line: the `route` (`judge`,
`urzua-harness`, or `kit` when the kit answered alone), why, the verdict, and urzua's full text for a
refusal in `detail`. The log is off by default, and the hook never writes to stderr.

## Work on it

`cargo test` needs a released urzua on `PATH`, or named in `KIT_TEST_URZUA`. CI uses the one in
`ci/urzua.pin`. The behaviour is specified in
[SPEC-1](docs/specs/SPEC-1-the-edit-hook-and-its-routes.md).

## License

[MIT](LICENSE)
