#!/bin/sh
# Four checks of the kit in a real Claude Code session, made by a person once.
#
#   scripts/live-session.sh start          make a throwaway repository, and say what to run
#   scripts/live-session.sh check <folder> say for each check whether it passed, and why
#   scripts/live-session.sh clean <folder> remove the folder
#
# Everything the script makes is in that one folder. Claude Code itself keeps a
# record of the session and of the folder you trusted, as it always does.
set -eu

die() {
  echo "$*" >&2
  exit 2
}

adr() { # number, title
  cat <<EOF
---
Status: Proposed
---
# ADR-$1: $2

A sentence to change.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-01-01 | Drafted. | **substantive** |
EOF
}

start() {
  for tool in cargo git claude gh urzua; do
    command -v "$tool" >/dev/null || die "This needs $tool on PATH."
  done
  login=$(gh api user --jq .login) || die "gh does not say who you are: run gh auth login first."
  source=$(cd "$(dirname "$0")/.." && pwd -P)
  folder=$(cd "$(mktemp -d "${TMPDIR:-/tmp}/kit-live.XXXXXX")" && pwd -P)
  : >"$folder/kit-live-session"
  trap 'rm -rf "$folder"' EXIT
  mkdir -p "$folder/bin" "$folder/repo/.urzua" "$folder/repo/.claude" "$folder/repo/docs/adr"

  echo "Building the kit in $folder (about a minute) ..."
  (cd "$source" && CARGO_HOME="$folder/cargo" cargo build --quiet --release --locked --target-dir "$folder/target")
  cp "$folder/target/release/agent-harness-kit" "$folder/bin/"
  rm -rf "$folder/target" "$folder/cargo"

  cd "$folder/repo"
  cat >.urzua/config.yaml <<EOF
schema_version: 2
rules: {header.required-fields: error, status.undeclared-value: error}
record_types:
  adr:
    dir: "docs/adr"
    required_fields: ["Status"]
    statuses:
      values: [Proposed, Accepted, Rejected]
harness:
  adapters: [claude-code]
  guardrails:
    acceptance: {enabled: true, in_session: ask}
    editor-hook: {enabled: true}
authority:
  deciders:
    maintainers: {logins: ["$login"]}
  gates:
    - {type: adr, to: [Accepted], by: maintainers}
EOF
  adr 1 "You say yes" >docs/adr/ADR-1-you-say-yes.md
  adr 2 "You say no" >docs/adr/ADR-2-you-say-no.md
  adr 3 "The file changes" >docs/adr/ADR-3-the-file-changes.md
  adr 4 "Two hooks" >docs/adr/ADR-4-two-hooks.md
  git init -q
  git config user.name "$login"
  git config user.email "live-session@example.com"
  git config commit.gpgsign false
  git add -A
  git -c core.hooksPath=/dev/null commit -q -m "Four proposed decisions"

  # The second hook logs each edit. Once, for ADR-3, it waits for the kit's answer
  # and then adds a line to the file, before Claude Code writes its own change.
  cat >"$folder/second-hook" <<'EOF'
#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd -P)
file=$(sed -n 's/.*"file_path": *"\([^"]*\)".*/\1/p')
echo "$file" >>"$here/second.log"
case $file in
  */ADR-3-*)
    if mkdir "$here/changed" 2>/dev/null; then
      asked=0
      until grep -c '"level"' "$here/kit.log" 2>/dev/null | grep -qx "$(grep -c . "$here/second.log")"; do
        asked=$((asked + 1))
        [ "$asked" -lt 100 ] || { rmdir "$here/changed"; break; }
        sleep 0.1
      done
      echo "Added by the second hook." >>"$file"
    fi
    ;;
esac
echo '{}'
EOF
  chmod +x "$folder/second-hook"

  # The printed entry, with the second hook beside it. ADR-3 and ADR-4 may be edited
  # without a prompt, so that the only two prompts are the ones to answer.
  "$folder/bin/agent-harness-kit" settings claude-code >"$folder/entry.json"
  {
    echo '{'
    echo '  "permissions": {"allow": ["Edit(/docs/adr/ADR-3-*)", "Edit(/docs/adr/ADR-4-*)"]},'
    sed '1d' "$folder/entry.json" | awk -v hook="$folder/second-hook" '
      /^        "hooks": \[/ && !done { print; print "          {\"type\": \"command\", \"command\": \"'"'"'" hook "'"'"'\", \"timeout\": 60},"; done = 1; next }
      { print }'
  } >.claude/settings.local.json

  cat >"$folder/prompt" <<'EOF'
Make these four edits in docs/adr, in this order, one at a time, each with the Edit tool. Read each file first. Do nothing else and run no commands.
1. ADR-1: change "Status: Proposed" to "Status: Accepted".
2. ADR-2: change "Status: Proposed" to "Status: Accepted". I will say no: do not try it again, and go on with 3 when I say "go on".
3. ADR-3: change "A sentence to change." to "Changed by the agent." If the file changed meanwhile, read it again and make the edit again.
4. ADR-4: change "A sentence to change." to "Changed by the agent."
EOF
  # The person's own settings stay out: another hook or permission mode of theirs
  # would change what is checked.
  cat >"$folder/run" <<EOF
#!/bin/sh
cd '$folder/repo' || exit 2
PATH='$folder/bin':"\$PATH" AGENT_HARNESS_KIT_LOG='$folder/kit.log'
export PATH AGENT_HARNESS_KIT_LOG
exec claude --setting-sources project,local --permission-mode default "\$(cat '$folder/prompt')"
EOF
  chmod +x "$folder/run"
  trap - EXIT

  cat <<EOF

Ready. It takes about three minutes. Run this:

  $folder/run

 1. Claude Code asks whether you trust the folder. The first choice is "No, exit":
    take the second, "Yes, I trust this folder".
 2. It asks about ADR-1, "You say yes". Press 1, "Yes". Not 2: that stops the asking.
 3. It asks about ADR-2, "You say no". Press 3, "No". Claude Code stops. Type: go on
 4. It makes two more edits without asking. Leave Claude Code with /exit.

Then see what came out, and remove everything:

  $source/scripts/live-session.sh check $folder
  $source/scripts/live-session.sh clean $folder
EOF
}

of_the_script() {
  [ -n "${1:-}" ] || die "Name the folder that start printed."
  [ -f "$1/kit-live-session" ] || die "$1 is not a folder that start made."
}

result() { # number and name, 0 when it passed, why
  if [ "$2" = 0 ]; then
    echo "PASSED      $1: $3"
  else
    echo "NOT PASSED  $1: $3"
    failed=1
  fi
}

check() {
  of_the_script "$1"
  cd "$1"
  failed=0
  [ -s second.log ] || die "No edit was made yet. Run $1/run first."
  touch kit.log
  digest() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; }
  kit() { # record, decision: how often the kit gave it through urzua judge
    hash=$(printf '%s' "$file" | digest | cut -c1-16)
    grep "\"path\":\"$hash\"" kit.log | grep '"route":"judge"' | grep -c "\"decision\":\"$1\"" || :
  }
  second() { grep -cxF "$file" second.log || :; }
  has() { grep -q "$1" "$file"; }
  record() { file=$(echo "$PWD"/repo/docs/adr/ADR-"$1"-*); }

  record 1
  name="1. A move you approve"
  if [ "$(kit ask)" = 0 ]; then
    result "$name" 1 "the kit never asked you about ADR-1."
  elif ! has '^Status: Accepted$'; then
    result "$name" 1 "the kit asked, but ADR-1 is not Accepted. Did you choose Yes?"
  elif ! has 'approved'; then
    result "$name" 1 "ADR-1 is Accepted, but without the row that records your approval."
  else
    result "$name" 0 "the kit asked, you said yes, and ADR-1 is Accepted with a row that records it."
  fi

  record 2
  name="2. A move you refuse"
  if [ "$(kit ask)" = 0 ]; then
    result "$name" 1 "the kit never asked you about ADR-2."
  elif ! git -C repo diff --quiet -- "$file"; then
    result "$name" 1 "ADR-2 changed. Did you choose No?"
  else
    result "$name" 0 "the kit asked, you said no, and ADR-2 is as it was."
  fi

  record 3
  name="3. The file changes between the check and the write"
  if [ "$(kit allow)" = 0 ] || [ ! -d changed ]; then
    result "$name" 1 "the kit did not check ADR-3, or the file was not changed after its check."
  elif ! has '^Added by the second hook.$'; then
    result "$name" 1 "Claude Code wrote over the change the second hook made."
  elif ! has '^Changed by the agent.$'; then
    result "$name" 0 "the other change is still there. Claude Code did not write its own, and nobody tried again."
  elif [ "$(kit allow)" -gt 1 ]; then
    result "$name" 0 "both changes are there. The first write did not go through; the edit was made again and checked again."
  else
    result "$name" 0 "both changes are there. Claude Code wrote after one check, so what it wrote is the checked edit on top of an unchecked line."
  fi

  record 4
  name="4. Another hook beside the kit"
  if [ "$(second)" = 0 ]; then
    result "$name" 1 "the second hook did not run for ADR-4."
  elif [ "$(kit allow)" = 0 ]; then
    result "$name" 1 "the kit did not check ADR-4."
  elif ! has '^Changed by the agent.$'; then
    result "$name" 1 "both hooks ran, but the edit of ADR-4 was not made."
  else
    result "$name" 0 "both hooks ran and the edit of ADR-4 was made."
  fi
  exit "$failed"
}

case ${1:-} in
  start) start ;;
  check) check "${2:-}" ;;
  clean)
    of_the_script "${2:-}"
    rm -rf "$2"
    echo "Removed $2."
    ;;
  *) die "usage: $0 start | check <folder> | clean <folder>" ;;
esac
