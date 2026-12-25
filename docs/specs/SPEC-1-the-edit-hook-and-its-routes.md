---
Status: Draft
Date: 2026-12-25
Version: '0.2'
---
# 1. The edit hook and its routes

What version 0.1 does. It starts from urzua's `SPEC-24` (the harness request, verdict and adapter
layout) and covers only the hook that runs before an edit. The other parts of `SPEC-24` still
describe urzua's own harness.

## 1. The boundary

- The kit starts `urzua` as a process and reads JSON from its stdout. It links no `urzua-*` crate.
  `deny.toml` bans them, and `tests/no_urzua_crates.rs` fails on one in the lock file and on an
  import of urzua's code.
- The kit holds no rule. What is allowed, refused or put to a person is urzua's verdict.
- The command line follows the agent CLI contract, version 1.3 (`urzuahq/agent-cli-kit`): `describe`
  declares the commands and inputs, `--version` prints one line, and a command line the kit cannot
  read is a `not-run` report on stdout with exit 2. `hook` is `exempt`, with `protocol: harness-hook`
  and `cannot_run: report`.
- The hook exits 0 with its whole answer on stdout, and writes nothing to stderr.

## 2. From a payload to an edit

The adapter reads Claude Code's `PreToolUse` payload and works out the whole text the edit would
leave:

- **Write**: its content. **Edit**, **MultiEdit**: the file with each `old_string` replaced; one that
  is absent, or not unique without `replace_all`, cannot be worked out. **NotebookEdit**: the
  notebook with the cell replaced, inserted or deleted.
- **An MCP tool** (`mcp__*`): every path-like field is read at any depth. A call with one path and
  one content, and no other string that may name a file, is a whole-file write. A tool named for
  reading that names no output and carries no content writes nothing.
- **Any other tool** writes nothing. The kit then prints nothing and starts no process.

## 3. The routes

In this order:

1. **Find urzua**: the first executable `urzua` on `PATH`, made one absolute path that every step
   uses, since an entry of `PATH` may be relative. With none, or when `describe` does not start or is
   killed, the edit goes ahead with a `not-run` report as a `systemMessage` (urzua's `ADR-114`,
   item 1). It says nothing where no `.urzua/config.yaml` is at or above the session's directories
   or the file.
2. **Check it**: `urzua describe` must list the `judge` command (urzua 0.4.28). Without it the edit is
   refused, naming the urzua found, its version and the version needed. An edit no configuration
   governs is let through in silence.
3. **`judge`**: `urzua judge` is asked when all of these hold: the edit is one whole file; no
   `URZUA_HOOK_OVERRIDE` is set; no environment variable points git at another repository; the
   session's project and current directory are in one git repository that holds
   `.urzua/config.yaml`; the path is absolute, inside that repository, with no `..`; the configuration
   is YAML; and `harness.guardrails.protected-paths.judge` is not set, since the query cannot say
   which tool was used and that judge is told.
4. **`urzua-harness`**: every other edit, and one from step 3 whose report gives no answer (section
   4), goes to `urzua harness hook claude-code edit` with the payload unchanged. Its stdout is the
   answer, byte for byte. Once `describe` has answered, every failure of `judge` but the deadline
   comes here: a signal, an exit other than 0 or 1, a program that no longer starts, and output that
   is not a report with a verdict.
5. **No verdict at all**: when that hook does not start, dies, exits with another code than 0 or
   prints something else than one JSON object, the configuration decides, by the rule of urzua's hook
   when its engine is dead. Every `.urzua/config.yaml` at or above the session's directories and the
   file, as written and with its links followed, is read. The edit goes through, with a message, only
   when each surely lets an unjudged edit through: `acceptance` is off or `on_unjudged: allow`, and
   `protected-paths` and `editor-hook` are off or not `on_unjudged: deny`. Otherwise it is refused.

**The deadline** is `harness.limits.hook_timeout_seconds` of the project's configuration (120 when
unset, at most 600) less 15 seconds, for all processes together. When it passes, the process is
stopped and the edit is refused. A failure inside the kit refuses the edit too.

**Files**: every file the kit opens (the edited file, the configuration, the log and the shadow) is
opened without waiting and used only when it is a regular file, so a pipe or a device cannot hold the
hook past the host's own timeout, where the edit would go through.

## 4. The query and the answer

The query is urzua's `judge` query with `base: null`, `person: null`, `actor: agent`, one path and
its content, and `ask: {available, why_not}`. `available` is true only for a Write, Edit or
MultiEdit of the main session in the permission mode `default`, the only one in which the host
shows the person a prompt. An MCP call sends no `ask`. The question route is never asked for.

The answer is read from the report's `harness_verdict`. `verdict.kind` is not used: with no person
in the query it turns every `ask` into a refusal.

| `harness_verdict.verdict` | Answer |
|---|---|
| `allow`, `not-governed` | Nothing, or the `agent` report as context for the agent; with `person`, for the person too. |
| `allow-with-warnings`, `allow-unjudged` | The report, as context and as a message to the person. |
| `ask` | The host's prompt with urzua's text. The tool input is rewritten to write `harness_verdict.content`, the file with its receipt, so what the person approves is what is written. |
| `block` | A refusal (section 5). |
| anything else, or status `not-run` | The `urzua-harness` route. |

A `block` by the acceptance guardrail also takes the `urzua-harness` route when `in_session` is
`ask`, the host shows no prompt and the tool could carry a receipt: urzua's hook then asks through
the agent's question tool, which stores a challenge, and `judge` stores nothing.

## 5. The refusal text

One sentence with the reason and one with what to do next, from the report's structured fields and
the first sentence of the first finding. No list and no rule names. urzua's full text is in the log
line's `detail`.

- A status move that two decider groups must approve names both and asks for a pull request.
- A write through a link names the protected file it reaches.
- Where the kit is not sure of a true short sentence, the edit takes the `urzua-harness` route and
  urzua's text stands: an edit urzua could not judge, a write that two gates cover under two names,
  and a person who could have been asked and was not.

## 6. The log

`AGENT_HARNESS_KIT_LOG` names a regular file. After the answer is printed, each edit appends one JSON
object: `time`, `level`, `message` (the contract's log line), `tool`, `path` (a hash), `route`, `why`,
`failed`, `verdict`, `decision` (`allow`, `ask` or `refuse`), `record`, `detail` and `ms`. `failed` is
true when the answer stands in for a verdict that never came. `detail` is urzua's message and can quote
values from the edit; no other field quotes the edit. Unset, nothing is written.

## 7. The shadow

`--shadow <file>` compares and decides nothing: stdout stays empty. For each edit it takes the kit's
answer, then the answer of `urzua harness hook claude-code edit`, and appends one line: `tool`,
`path` (a hash), `record`, `kit` (`route`, `decision`, `verdict`, `ms`), `urzua` (`decision`, `ms`),
`same_output` and `equal`. `equal` is true when the decisions agree and the outputs are the same, a
refusal's wording apart. `record` is null when `urzua judge` did not answer.

The kit's side is the real hook, started as a process, and each side has the hook's whole time. A kit
that runs out of time, crashes, panics or gets no verdict is logged as `kit: {failed, ms}` with
`equal: false`. When only urzua's hook gives no answer, `urzua` holds `failed` and `equal` is null.
`skipped` is only for an edit that is not run: an override, a configured path judge, or no urzua on
`PATH`.

A second run of urzua's hook would leave traces, so the shadow avoids them:

| Trace | How it is avoided |
|---|---|
| The claim of a call in `.git/urzua/hook-calls`, which the real hook would wait on | `tool_use_id` is taken out of the payload; urzua claims no call without one. |
| A question stored for the person, or an approval used up | `session_id` is taken out; urzua refuses before it reads or writes the store. |
| A row in the override log | An edit with an override set is not run. Its line says `skipped`. |
| A run of a configured `protected-paths.judge` command | The same: `skipped`. |

One trace stays: urzua's scope index in `.git/urzua`, a cache keyed by content that `urzua judge`
keeps too. It changes no verdict. The kit runs first, so urzua's time can gain from it.

## 8. What shows it

- The tests of urzua's own suite that run the edit hook and need nothing from inside urzua, with
  their assertions unchanged (`tests/harness_*`).
- `tests/replay.rs`: the payloads of urzua's tests and one record edit from each of the last 500
  urzua commits that touch a record, through the kit and through urzua's hook. It prints its counts,
  and fails under a floor or on any difference but the wording of a refusal.

> **Revision log**
>
> | Date | Version | Change |
> |---|---|---|
> | 2026-12-25 | 0.1 | First version, started from urzua's `SPEC-24` at version 0.79, for the edit hook only. |
> | 2026-12-25 | 0.2 | After review: any failure of `judge` goes to urzua's hook, and the configuration decides when that fails too; one absolute path to urzua; only regular files, opened without waiting; the answer is printed before the log; the shadow runs the kit as a process with its own time and logs its failures; refusals name both groups and the file a link reaches. |
