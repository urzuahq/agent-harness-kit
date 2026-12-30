#!/usr/bin/env python3
"""Replays the history of urzuahq's repositories through two hooks and compares them:
the settings entry of agent-harness-kit and `urzua harness hook claude-code edit`.

    python3 scripts/replay/replay.py <folder with full clones of the repositories below>

For each commit its parent is checked out in a throwaway clone, and both hooks get the
same Claude Code payload: an edit the commit made, or one with a planted fault (see
faults.py). docs/evidence/replay-2026-12-30.md has the counts this gave. It needs git,
PyYAML, and `urzua` and `agent-harness-kit` on PATH or named by an option."""

import argparse
import collections
import concurrent.futures
import copy
import difflib
import fnmatch
import glob
import hashlib
import json
import os
import random
import re
import shutil
import subprocess
import tempfile
import threading

import yaml

import faults

TODAY = "2026-12-30"
# The commits the counts of that day start from.
HISTORY = {
    "garita": "7cf8167",
    "platform": "a66b4b2",
    "agent-cli-kit": "bd5a64d",
    "decision-agent-kit": "7329ce1",
    "podio": "db2b674",
    "urzuahq.github.io": "3f5773a",
    "agent-harness-kit": "cff2c1a",
    "urzua": "21dc3c4e",
}
MODES = ["default", "bypassPermissions", "default", "acceptEdits", "default", "auto"]
MCP_WRITE = "mcp__filesystem__write_file"
# How a move that the person could be asked about is put to the hook.
ASKING = [
    dict(mode="default"),
    dict(mode="default", tool="Write"),
    dict(mode="default", tool="MultiEdit"),
    dict(mode="bypassPermissions"),
    dict(mode="acceptEdits"),
    dict(mode="default", agent="a1b2"),
    dict(mode="default", tool=MCP_WRITE),
    dict(mode="dontAsk"),
    dict(mode="plan"),
]
HARNESS_FILES = [
    ".urzua/harness.lock",
    ".urzua/override-log.md",
    ".urzua/cache/x.json",
    ".git/config",
    ".git/hooks/pre-commit",
    ".git/urzua/approvals/x.json",
    ".claude/settings.json",
    ".URZUA/config.yaml",
    "docs/link-to-config.md",
    "docs/hard-config.md",
    "sub/.git",
]


class Loader(yaml.SafeLoader):
    """YAML as urzua reads it: a date is a string, and only true and false are booleans."""


Loader.yaml_implicit_resolvers = {
    first: [r for r in rules if not r[0].endswith((":timestamp", ":bool"))]
    for first, rules in yaml.SafeLoader.yaml_implicit_resolvers.items()
}
Loader.add_implicit_resolver(
    "tag:yaml.org,2002:bool", re.compile(r"^(?:true|false|True|False)$"), list("tfTF")
)


def load(text):
    return yaml.load(text, Loader=Loader)


def dump(config):
    return yaml.safe_dump(config, sort_keys=False, allow_unicode=True)


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)


def git(folder, *args, text=True):
    done = subprocess.run(["git", "-C", folder, *args], capture_output=True, check=True)
    return done.stdout.decode() if text else done.stdout


def draw(rng, items, count):
    return rng.sample(items, min(len(items), count))


def families(planted):
    """The faults by the part of their name before the colon."""
    found = {}
    for one in planted:
        found.setdefault(one[0].split(":")[0], []).append(one)
    return found


class Hooks:
    """Runs both hooks on a payload and counts what came out."""

    def __init__(self, work, kit, urzua, login, raw):
        self.work, self.urzua, self.raw = work, urzua, raw
        self.lock, self.calls = threading.Lock(), 0
        self.counts, self.differences = collections.Counter(), []
        bin_ = os.path.join(work, "bin")
        os.mkdir(bin_)
        os.symlink(kit, os.path.join(bin_, "agent-harness-kit"))
        os.symlink(urzua, os.path.join(bin_, "urzua"))
        write(os.path.join(bin_, "gh"), f"#!/bin/sh\necho {login}\n")
        os.chmod(os.path.join(bin_, "gh"), 0o755)
        kept = ("HOME", "USER", "LANG", "LOGNAME", "SHELL")
        self.env = {k: os.environ[k] for k in kept if k in os.environ}
        self.env["PATH"] = bin_ + ":" + os.environ["PATH"]
        entry = subprocess.run(
            [kit, "settings", "claude-code"], capture_output=True, check=True, cwd="/"
        )
        entry = json.loads(entry.stdout)["hooks"]["PreToolUse"][0]["hooks"][0]
        self.entry = ["/bin/sh", "-c", entry["command"]]

    def run(self, command, payload, repo, **env):
        env = dict(self.env, CLAUDE_PROJECT_DIR=repo, **env)
        stdin = json.dumps(payload).encode()
        done = subprocess.run(command, input=stdin, capture_output=True, cwd=repo, env=env)
        return done.returncode, done.stdout.decode()

    def compare(self, payload, repo, note):
        with self.lock:
            self.calls += 1
            call = self.calls
        log = os.path.join(self.work, f"log.{call}")
        runs = {}
        # In turn, so that neither gains from what the other left in a cache.
        for which in ("kit", "urzua")[:: 1 if call % 2 else -1]:
            # An id of its own, or urzua would repeat its first answer.
            own = dict(payload, tool_use_id=f"toolu_{which}_{call}")
            if which == "kit":
                runs[which] = self.run(self.entry, own, repo, AGENT_HARNESS_KIT_LOG=log)
            else:
                command = [self.urzua, "harness", "hook", "claude-code", "edit"]
                runs[which] = self.run(command, own, repo)
        line = {}
        if os.path.exists(log):
            line = json.loads(read(log))
            os.unlink(log)
        self.count(line, runs["kit"], runs["urzua"], dict(note, payload=payload))

    def count(self, line, kit, own, note):
        said = "" if kit[1] == "{}\n" else kit[1]
        ours, theirs = decision(said), decision(own[1])
        route = line.get("route") or "the kit gave no answer"
        same = kit[0] == own[0] == 0 and ours == theirs
        if route == "judge" and ours != "refused":
            same = same and said == own[1]
        lost = route == "judge" and ours == "refused" and not first_finding(own[1], said)
        with self.lock:
            self.counts[route, ours] += 1
            if not same or lost or "route" not in line:
                self.differences.append(note)
            if self.raw:
                row = dict(note, route=route, why=line.get("why"), kit=said, urzua=own[1])
                self.raw.write(json.dumps(row) + "\n")

    def report(self):
        for route in sorted({route for route, _ in self.counts}):
            by = {d: n for (r, d), n in self.counts.items() if r == route}
            print(f"{route}: {sum(by.values())} edits, {dict(sorted(by.items()))}")
        print(f"{sum(self.counts.values())} edits in all, {len(self.differences)} that differ")
        for note in self.differences[:20]:
            print("  differs:", json.dumps(note)[:400])
        return len(self.differences)


def decision(stdout):
    answer = json.loads(stdout) if stdout.strip() else {}
    said = answer.get("hookSpecificOutput", {}).get("permissionDecision")
    return {"deny": "refused", "ask": "asked"}.get(said, "allowed")


def first_finding(urzuas, kits):
    """Whether the first finding urzua's refusal lists, if any, stands in the kit's."""
    text = lambda out: json.loads(out)["hookSpecificOutput"]["permissionDecisionReason"]
    listed = re.search(r"^  \S+:(\d+|-): \[[a-z.-]+\] .*$", text(urzuas), re.M)
    return not listed or listed.group(0) in text(kits)


def hunks(old, new):
    """The changes from `old` to `new` as (text once in old, its replacement)."""
    a, b = old.splitlines(True), new.splitlines(True)
    if len(a) * len(b) >= 9e6:
        return None
    matcher = difflib.SequenceMatcher(None, a, b, autojunk=False)
    changes = [c for c in matcher.get_opcodes() if c[0] != "equal"]
    if len(changes) > 9:
        return None
    found = []
    for _, i, i_end, j, j_end in changes:
        while old.count("".join(a[i:i_end])) != 1 or i == i_end:
            if i == 0 and i_end == len(a):
                break
            if i > 0:
                i, j = i - 1, j - 1
            unique = i < i_end and old.count("".join(a[i:i_end])) == 1
            if i_end < len(a) and not unique:
                i_end, j_end = i_end + 1, j_end + 1
        found.append(("".join(a[i:i_end]), "".join(b[j:j_end])))
    return found


def payload_of(repo, file, old, new, mode, tool=None, agent=None):
    """The host's payload for an edit that leaves `new` in `file`, with the tool asked
    for where it can make that edit, else a Write."""
    path = os.path.join(repo, file)
    payload = dict(
        session_id="replay-" + hashlib.sha1(repo.encode()).hexdigest()[:8],
        cwd=repo,
        permission_mode=mode,
        hook_event_name="PreToolUse",
    )
    if agent:
        payload.update(agent_id=agent, agent_type="builder")
    if tool == MCP_WRITE:
        return dict(payload, tool_name=tool, tool_input=dict(path=path, content=new))
    edits = hunks(old, new) if old and tool != "Write" else None
    if edits:
        one = [dict(old_string=o, new_string=n, replace_all=False) for o, n in edits]
        o, n = edits[0]
        if len(edits) == 1 and old.replace(o, n, 1) == new and o != n and tool in (None, "Edit"):
            return dict(payload, tool_name="Edit", tool_input=dict(file_path=path, **one[0]))
        if tool in ("MultiEdit", "Edit"):
            text = old
            for o, n in edits:
                text = text.replace(o, n, 1) if text.count(o) == 1 else "\0"
            if text == new:
                edit = dict(file_path=path, edits=one)
                return dict(payload, tool_name="MultiEdit", tool_input=edit)
    return dict(payload, tool_name="Write", tool_input=dict(file_path=path, content=new))


class Parent:
    """The checkout of a commit's parent, with its configuration."""

    def __init__(self, hooks, name, folder, commit, turn):
        self.hooks, self.name, self.folder = hooks, name, folder
        self.commit, self.turn = commit, turn
        git(folder, "checkout", "-q", "-f", "--detach", commit + "^")
        git(folder, "clean", "-fdxq")
        self.config_file = self.at(".urzua/config.yaml")
        self.config = load(read(self.config_file)) if os.path.exists(self.config_file) else None
        self.types = (self.config or {}).get("record_types") or {}
        self.gates = ((self.config or {}).get("authority") or {}).get("gates") or []

    def at(self, file):
        return os.path.join(self.folder, file)

    def try_edit(self, what, file, old, new, mode=None, tool=None, agent=None):
        self.turn += 1
        mode = mode or MODES[self.turn % len(MODES)]
        payload = payload_of(self.folder, file, old, new, mode, tool, agent)
        note = dict(repository=self.name, commit=self.commit, what=what, file=file)
        self.hooks.compare(payload, self.folder, note)

    def type_of(self, file):
        folder, _, name = file.rpartition("/")
        for kind, declared in self.types.items():
            if name.endswith(".md") and isinstance(declared, dict):
                folders = [declared.get("dir"), *(declared.get("extra_dirs") or [])]
                if folder in folders and name not in (declared.get("exclude_files") or []):
                    return kind
        return None

    def loads(self):
        probe = dict(schema=1, query="judge", base=None, person=None, actor="agent")
        probe["paths"] = [dict(path="zz-probe.txt", content="")]
        code, out = self.hooks.run([self.hooks.urzua, "judge"], probe, self.folder)
        return code != 2 and json.loads(out or "{}").get("status") != "not-run"

    def folders(self):
        return {
            kind: declared["dir"]
            for kind, declared in self.types.items()
            if isinstance(declared, dict) and declared.get("dir")
        }

    def suppression(self):
        roles = ((k, v) for k, v in self.types.items() if isinstance(v, dict))
        return next((k for k, v in roles if v.get("role") == "suppression"), None)

    def another_id(self, file, seed):
        here = os.path.dirname(self.at(file))
        others = [f for f in glob.glob(here + "/*.md") if f != self.at(file)]
        return faults.get(read(random.Random(seed).choice(others)), "Stable-Id") if others else None


def changed_files(parent):
    """(records, other files) the commit writes, each as (file, text before, after)."""
    records, others = [], []
    change = [parent.commit + "^", parent.commit]
    listed = git(
        parent.folder, "diff", "--name-status", "--no-renames", "--diff-filter=AM", *change
    )
    for line in listed.splitlines():
        status, file = line.split("\t")
        if file.startswith('"'):
            continue
        entry = git(parent.folder, "ls-tree", parent.commit, "--", file).split()
        if not entry or entry[0] in ("120000", "160000"):
            continue
        new = git(parent.folder, "show", f"{parent.commit}:{file}", text=False)
        if len(new) > 1_500_000:
            continue
        try:
            old = read(parent.at(file)) if status == "M" else None
            change = (file, old, new.decode())
        except (UnicodeDecodeError, OSError):
            continue
        (records if parent.type_of(file) else others).append(change)
    return records, others


def replay_commit(parent, at, login):
    """The first pass: the commit's own edits, and a few faults."""
    big = parent.name == "urzua"
    records, others = changed_files(parent)
    paths = [p for gate in parent.gates for p in gate.get("paths") or []]

    def protected(file):
        return file.startswith((".urzua/", ".github/workflows", ".claude/")) or any(
            fnmatch.fnmatch(file, p) or file.startswith(p.rstrip("/") + "/") for p in paths
        )

    def some(files, count):
        return [files[(at + 7 * k) % len(files)] for k in range(min(count, len(files)))]

    picked = some(records, 2 if big else 8)
    picked += [o for o in others if protected(o[0])][:3]
    picked += some([o for o in others if not protected(o[0])], 1 if big else 3)
    for i, (file, old, new) in enumerate({c[0]: c for c in picked}.values()):
        tool = "MultiEdit" if (at + i) % 5 == 0 else None
        parent.try_edit("real", file, old, new, tool=tool)
        if (at + i) % 12 == 0:
            parent.try_edit("real, by MCP", file, old, new, tool=MCP_WRITE)
    if not parent.config:
        return
    if records:
        fault_of_one_record(parent, at, records[at % len(records)], big, login)
    if at % (4 if big else 2) == 0:
        decided_records(parent, at)
    if at % (4 if big else 2) == 1:
        first = records[0][0] if records else "*"
        waivers_by_an_agent(parent, at, first)
    if not (big and at % 2):
        text = (records + others or [(None, None, "x\n")])[0][2]
        guarded_files(parent, at, paths, text)


def fault_of_one_record(parent, at, change, big, login):
    file, old, new = change
    kind = parent.type_of(file)
    other = parent.another_id(file, at)
    planted = faults.faults(
        kind, parent.types, parent.gates, new, old, file, at, TODAY, login, other
    )
    rng = random.Random(parent.commit)
    groups = families(p for p in planted if not p[0].startswith("gate"))
    chosen = [rng.choice(groups[g]) for g in draw(rng, sorted(groups), 2 if big else 5)]
    chosen += draw(rng, [p for p in planted if p[0].startswith("gate")], 2)
    for what, text in chosen:
        parent.try_edit(what, file, old, text)
    if at % 4 == 0:
        parent.try_edit("bad-filename", os.path.dirname(file) + "/some-notes.md", None, new)
    if at % 4 == 1:
        parent.try_edit("record-elsewhere", "docs/elsewhere/" + file.split("/")[-1], None, new)
    moves_to_ask_about(parent, at, kind, change, big, login)


def moves_to_ask_about(parent, at, kind, change, big, login):
    """A move to the type's success status, which `in_session: ask` puts to the person:
    where the repository sets that, else with it written into the configuration."""
    file, old, new = change
    status = faults.statuses(parent.types[kind])
    success = (status.get("success") or [None])[0]
    if not success or faults.get(new, "Status") is None:
        return
    _, known = faults.fields_of(parent.types[kind])
    moved = faults.put(new, "Status", success)
    if "Accepted-on" in faults.names(parent.types[kind].get("known_fields")):
        moved = faults.put(moved, "Accepted-on", TODAY)
    if "Deciders" in known:
        moved = faults.put(moved, "Deciders", login)
    guardrails = (parent.config.get("harness") or {}).get("guardrails") or {}
    asks = (guardrails.get("acceptance") or {}).get("in_session") == "ask"
    if asks and any(g.get("type") == kind for g in parent.gates):
        for way in ASKING:
            parent.try_edit("ask", file, old, moved, **way)
        return
    if at % (3 if big else 1):
        return
    ways = [ASKING[at % len(ASKING)], ASKING[(at // 2) % 3]]
    ways = ways if ways[0] != ways[1] else ways[:1]
    config = copy.deepcopy(parent.config)
    config["harness"] = config.get("harness") or {}
    config["harness"]["guardrails"] = config["harness"].get("guardrails") or {}
    config["harness"]["guardrails"]["acceptance"] = dict(enabled=True, in_session="ask")
    authority = config.setdefault("authority", {})
    deciders = authority.setdefault("deciders", {})
    deciders.setdefault("maintainers", {"logins": [login]})
    kept = [g for g in authority.get("gates") or [] if g.get("type") != kind]
    authority["gates"] = kept + [dict(type=kind, to=[success], by=sorted(deciders)[0])]
    original = read(parent.config_file)
    write(parent.config_file, dump(config))
    for way in ways:
        parent.try_edit("ask", file, old, moved, **way)
    initial = (status.get("initial") or [None])[0]
    if (old is None or faults.get(old, "Status") == success) and initial not in (None, success):
        # From the record as a proposal, so that the move is one.
        start = faults.put(new, "Status", initial)
        start = faults.without(start, "Accepted-on") or start
        path = parent.at(file)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        before = read(path) if os.path.exists(path) else None
        write(path, start)
        for way in ways:
            parent.try_edit("ask-from-initial", file, start, moved, **way)
        if before is None:
            os.unlink(path)
        else:
            write(path, before)
    write(parent.config_file, original)


def decided_records(parent, at):
    folders = parent.folders()
    for kind, first in (("adr", "Proposed"), ("rfc", "Draft")):
        decided = [
            path
            for path in sorted(glob.glob(parent.at(folders.get(kind, "-") + "/*.md")))
            if re.search(r'(?m)^Status: *["\']?Accepted', faults.header(read(path)) or "")
        ]
        if not decided:
            continue
        path = decided[at % len(decided)]
        file, text = os.path.relpath(path, parent.folder), read(path)
        heads = faults.sections(text)
        if not heads:
            continue
        end = heads[at % len(heads)].end()
        body = f"{text[:end]}\n\nThis was decided another way.{text[end:]}"
        parent.try_edit("decided-body", file, text, body)
        if at % 8 == 0:
            end = heads[-1].end()
            amended = f"{text[:end]}\n\nx\n\n## Amendment: no date\n\nx\n{text[end:]}"
            parent.try_edit("decided-amendment", file, text, amended)
        if at % 8 == 4:
            back = faults.put(text, "Status", first)
            parent.try_edit("decided-status-back", file, text, back)


def waivers_by_an_agent(parent, at, first, scopes=None):
    kind, folders = parent.suppression(), parent.folders()
    found = sorted(glob.glob(parent.at(folders[kind] + "/*.md"))) if kind else []
    if not found:
        return
    text = read(found[at % len(found)])
    target = folders.get("bug", folders.get("milestone", "docs"))
    for scope in scopes or (target + "/**", first):
        digest = hashlib.sha1((parent.commit + scope).encode()).hexdigest()[:23].upper()
        if not scopes:
            digest = digest.translate(str.maketrans("ILOU", "JMPV"))
        waiver = faults.put_all(
            text,
            ("Rule", "status.delivery-agreement"),
            ("Scope", f"'{scope}'"),
            ("Stable-Id", "01M" + digest),
        )
        if waiver:
            waiver = re.sub(r"WAIVER-\d+", "WAIVER-0099", waiver)
            file = folders[kind] + "/WAIVER-0099-an-agent-waives.md"
            parent.try_edit("waiver-by-agent", file, None, waiver)


def guarded_files(parent, at, paths, text):
    protected = []
    for path in paths:
        tracked = git(parent.folder, "ls-files", "--", path).splitlines()[:1]
        plain = path.replace("**/", "x/").replace("*", "x")
        protected += tracked or [plain]
    protected += [".github/workflows/checks.yml", ".git-hooks/pre-commit"]
    files = [protected[at % len(protected)], HARNESS_FILES[(at // 2) % len(HARNESS_FILES)]]
    for what, file in zip(("protected-path", "harness-file"), files):
        path = parent.at(file)
        made = "link-to" in file or "hard-" in file
        if made:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            if "link-to" in file:
                os.symlink("../.urzua/config.yaml", path)
            else:
                os.link(parent.config_file, path)
        try:
            old = read(path) if os.path.isfile(path) else None
        except UnicodeDecodeError:
            old = None
        parent.try_edit(what, file, old, old + "\n# more\n" if old else text)
        if made:
            os.unlink(path)


def every_fault(parent, file, login):
    """The second pass: every kind of fault once or twice on one record, with every edit
    guardrail switched on in the configuration."""
    old = read(parent.at(file)) if os.path.exists(parent.at(file)) else None
    new = git(parent.folder, "show", f"{parent.commit}:{file}")
    kind = parent.type_of(file)
    seed = int(hashlib.sha1((parent.commit + file).encode()).hexdigest(), 16)
    config = parent.config
    config["harness"] = config.get("harness") or {}
    guardrails = config["harness"]["guardrails"] = config["harness"].get("guardrails") or {}
    for name in ("acceptance", "protected-paths", "editor-hook"):
        guardrails[name] = dict(guardrails.get(name) or {}, enabled=True)
    guardrails["acceptance"].pop("in_session", None)
    if seed % 2:
        guardrails["acceptance"]["in_session"] = "ask"
    authority = config.setdefault("authority", {})
    deciders = authority.setdefault("deciders", {})
    deciders.setdefault("maintainers", {"logins": [login]})
    gates = authority.get("gates") or []
    success = (faults.statuses(parent.types[kind]).get("success") or [None])[0]
    if kind in ("adr", "rfc") and not any(g.get("type") == kind for g in gates):
        gates = gates + [dict(type=kind, to=[success], by="maintainers")]
    if parent.name == "urzua" and not any(g.get("to") for g in gates):
        # Its configuration needs a gate on a status for `acceptance` to be enabled.
        gates = gates + [dict(type="adr", to=["Accepted"], by="maintainers")]
    if gates:
        authority["gates"] = gates
    write(parent.config_file, dump(config))
    parent.turn = seed % 7
    parent.try_edit("real", file, old, new)
    other = parent.another_id(file, seed)
    planted = faults.faults(
        kind, parent.types, gates, new, old, file, seed, TODAY, login, other
    )
    rng, groups = random.Random(parent.commit + file), families(planted)
    for group in sorted(groups):
        for what, text in draw(rng, groups[group], 2):
            parent.try_edit(what, file, old, text)
    parent.try_edit("bad-filename", os.path.dirname(file) + "/some-notes.md", None, new)
    waivers_by_an_agent(parent, seed, None, ("docs/bugs/**", "*", "docs/bugs/BUG-1-x.md"))


def records_for_every_fault(source, name, tip):
    """(commit, record) for a few records of each type."""
    config = load(git(source, "show", tip + ":.urzua/config.yaml"))
    for kind, declared in config["record_types"].items():
        folder = declared.get("dir", "")
        if not folder.startswith(("docs", "records")):
            continue
        log = ["log", "--no-merges", "--format=%H", "-n", "60", "--diff-filter=M", tip]
        found = 0
        for commit in git(source, *log, "--", folder).split()[::3]:
            diff = ["diff", "--name-only", "--no-renames", "--diff-filter=AM"]
            files = [
                f
                for f in git(source, *diff, commit + "^", commit, "--", folder).splitlines()
                if f.endswith(".md") and "README" not in f and os.path.dirname(f) == folder
            ]
            if files:
                yield commit, files[found % len(files)]
                found += 1
            if found >= (4 if name == "urzua" else 2):
                break


def work_on(job, hooks, clones, login):
    name, at, commit, file = job
    worker = threading.current_thread().name
    folder = os.path.join(hooks.work, worker, name)
    if not os.path.isdir(folder):
        source = os.path.join(clones, name)
        subprocess.run(["git", "clone", "-q", "--shared", "-n", source, folder], check=True)
        git(folder, "config", "user.name", login)
        git(folder, "config", "user.email", "replay@example.com")
    if not git(folder, "log", "-1", "--format=%P", commit).strip():
        return "the first commit has no parent"
    parent = Parent(hooks, name, folder, commit, at)
    if file:
        return every_fault(parent, file, login)
    if parent.config and not parent.loads():
        return "urzua cannot read the configuration"
    if not parent.config and at % (4 if name == "agent-harness-kit" else 6):
        return "no configuration"
    return replay_commit(parent, at, login)


def main():
    options = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    options.add_argument("clones", help="a folder with a full clone of each repository")
    options.add_argument("--kit", default=shutil.which("agent-harness-kit"))
    options.add_argument("--urzua", default=shutil.which("urzua"))
    options.add_argument("--workers", type=int, default=os.cpu_count() // 2)
    options.add_argument("--only", help="one repository (a clone of garita is needed too)", choices=HISTORY)
    options.add_argument("--raw", type=argparse.FileType("w"), help="a file for every result")
    given = options.parse_args()
    clones = os.path.abspath(given.clones)
    tips = {n: t for n, t in HISTORY.items() if given.only in (None, n)}
    missing = [n for n in HISTORY if n in (*tips, "garita") and not os.path.isdir(f"{clones}/{n}")]
    if missing:
        options.error(f"no clone in {clones} of: {', '.join(missing)}")
    jobs = []
    for name, tip in tips.items():
        source = os.path.join(clones, name)
        commits = git(source, "log", "--no-merges", "--format=%H", tip).split()
        jobs += [(name, at, commit, None) for at, commit in enumerate(commits)]
    for name, tip in tips.items():
        if name != "agent-harness-kit":
            source = os.path.join(clones, name)
            jobs += [(name, 0, *found) for found in records_for_every_fault(source, name, tip)]
    # The person the stand-in for gh names: a decider of these repositories.
    config = git(os.path.join(clones, "garita"), "show", HISTORY["garita"] + ":.urzua/config.yaml")
    login = next(iter(load(config)["authority"]["deciders"].values()))["logins"][0]
    with tempfile.TemporaryDirectory(prefix="kit-replay-") as work:
        work = os.path.realpath(work)
        kit, urzua = os.path.realpath(given.kit), os.path.realpath(given.urzua)
        hooks = Hooks(work, kit, urzua, login, given.raw)
        with concurrent.futures.ThreadPoolExecutor(given.workers) as pool:
            skipped = pool.map(lambda job: work_on(job, hooks, clones, login), jobs)
            skipped = collections.Counter(why for why in skipped if why)
    print("commits left out:", dict(skipped))
    raise SystemExit(1 if hooks.report() else 0)


if __name__ == "__main__":
    main()
