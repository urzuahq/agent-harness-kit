# Four checks in a real Claude Code session

Date: 2026-12-30. agent-harness-kit 0.2.0 (commit 2523fe8, the tree of the release's merge), urzua 0.5.5 and
Claude Code 2.1.358, on Linux. The repository, the settings and the second hook are those that
`scripts/live-session.sh` makes: the printed settings entry, with another `PreToolUse` hook beside it.

| Check | Who | What happened |
|---|---|---|
| A move to Accepted that a person approves | a person, in an interactive session | The kit asked, through `urzua judge`. After "Yes" the record was Accepted, with the row that records the approval. |
| A move to Accepted that a person refuses | the same session | The kit asked. After "No" the record was unchanged. |
| The file changes between the check and the write | an agent, `claude -p` | The kit allowed the edit once. The second hook then added a line, and Claude Code put the checked edit on top of it. Both changes are in the file. |
| Another hook beside the kit | the same run | Both hooks ran, and the edit was made. The second hook also ran beside the kit in the person's session. |

The person's session ended after the refusal, so the last two were run apart, with the same script's
repository and a prompt that names only those two edits. `claude -p` shows no prompts; those two edits
need none.

The third check shows a limit, not a success of the kit: no hook that runs before the write can see a
change made after it. SPEC-1 names it in section 9, and the pull request check judges the result.
