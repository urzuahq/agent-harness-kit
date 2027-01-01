---
Stable-Id: 01MB7HQZ5K7BH836Q5B6BQ9Y01
Status: Planned
Date: 2027-01-01
Author: urzua domain agent
---
# 1 — The kit answers after a shell command, and with a not-run report when it cannot check

## What

The kit takes over the check that urzua's harness runs after a shell command (`urzua harness hook claude-code
post-command`). Where that check cannot run, the kit says so with the agent CLI contract's `not-run` report.

## Why

The second part is an open item that moves here from urzua's `MILE-368`:
https://github.com/urzuahq/urzua/blob/main/docs/milestones/MILE-368-git-hooks-and-the-editor-hook-s-fallback-block-when-urzua-cannot-run-and-hooks-on-not-run-is-removed.md

- The maintainer kept it as live work on 2026-12-09 (decision 2392): "waive the blocking items as superseded by ADR-114
  and keep the rest in MILE-368 as live work".
- The harness has moved to this repository since (decision 3885), and urzua's own is frozen.

Today urzua's check prints sentences that begin "urzua harness (post-command): … NOT judged" in all three cases below.
It never blocks, which is right. An agent has to read prose to learn that nothing was checked.

## Done means

- After a shell command that changed a record or a protected path, the kit reports what urzua's own check reports today,
  shown by a replay of the same commands through both.
- With `git` absent, with a configuration that does not load, and with an `urzua check` that cannot run, the kit puts the
  `not-run` report in the host's format and does not block, since a hook that runs after the fact cannot. Shown by a test
  for each of the three.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2027-01-01 | Initial record, `Status: Planned`. **Why:** the item on the post-command check moves here from urzua's `MILE-368`, still open. | **structural** |
