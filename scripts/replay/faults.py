"""The changed texts of a record: each is the text of a real edit with one planted
fault or one move that a rule, a gate or a guardrail should notice."""

import re

HEADER = re.compile(r"\A---\n(.*?\n)---\n", re.S)


def header(text):
    found = HEADER.match(text)
    return found.group(1) if found else None


def get(text, field):
    found = re.search(rf"(?m)^{re.escape(field)}:[ \t]*(.*)$", header(text) or "")
    return found.group(1).strip().strip("'\"") if found else None


def _replaced(text, field, line):
    whole = rf"(?m)^{re.escape(field)}:.*(\n[ \t]+.*)*" + ("$" if line else r"\n")
    old = header(text)
    new = re.sub(whole, lambda _: line, old, count=1)
    return "---\n" + new + text[4 + len(old) :]


def put(text, field, value):
    """`text` with a header field set, or None when it has no header."""
    old = header(text)
    if old is None:
        return None
    line = f"{field}: {value}".rstrip()
    if re.search(rf"(?m)^{re.escape(field)}:", old):
        return _replaced(text, field, line)
    return "---\n" + old + line + "\n" + text[4 + len(old) :]


def without(text, field):
    old = header(text)
    if old is None or not re.search(rf"(?m)^{re.escape(field)}:", old):
        return None
    return _replaced(text, field, "")


def put_all(text, *fields):
    for field, value in fields:
        text = put(text, field, value) if text else None
    return text


def sections(text):
    return list(re.finditer(r"(?m)^## .*$", text))


def names(entries):
    return [e if isinstance(e, str) else e.get("name") for e in entries or []]


def statuses(declared):
    found = declared.get("statuses") or {}
    return found if isinstance(found, dict) else {"values": found}


def fields_of(declared):
    required = names(declared.get("required_fields"))
    return required, required + names(declared.get("known_fields"))


def faults(kind, types, gates, new, old, file, seed, today, login, other_id):
    """(name, text) for each fault that can be planted in `new`, a record of type
    `kind`. The order is fixed: the caller draws from it with a seeded generator."""
    if header(new) is None:
        return []
    found = []

    def add(name, text):
        if text and text != new:
            found.append((name, text))

    declared, status = types[kind], statuses(types[kind])
    required, known = fields_of(declared)
    pointers = names(declared.get("pointer_fields"))
    record = file.split("/")[-1]

    for gate in gates:
        if gate.get("type") == kind and gate.get("to"):
            for to in gate["to"]:
                add("gate:" + to, put(new, "Status", to))
                full = put(new, "Status", to)
                if "Accepted-on" in known:
                    full = put(full, "Accepted-on", today)
                if "Deciders" in known:
                    full = put(full, "Deciders", login)
                add("gate-full:" + to, full)
    add("undeclared-status", put(new, "Status", "Bogus") if status else None)
    for field in required:
        add("missing:" + field, without(new, field))
        add("blank:" + field, put(new, field, ""))
        add("placeholder:" + field, put(new, field, "TBD"))
    if "Date" in known:
        add("bad-date", put(new, "Date", "2026-13-45"))
        add("bad-date-word", put(new, "Date", "yesterday"))
    if "Accepted-on" in known:
        add("date-order", put(new, "Accepted-on", "2001-01-01"))
    for rule in status.get("require") or []:
        if isinstance(rule.get("when"), list):
            text = put(new, "Status", rule["when"][seed % len(rule["when"])])
            for field in rule["fields"]:
                text = without(text, field) or text
            add("status-without-fields", text)
    for rule in status.get("forbid") or []:
        if isinstance(rule.get("when"), list):
            text = put(new, "Status", rule["when"][seed % len(rule["when"])])
            add("forbidden-field", put(text, rule["fields"][0], today) if text else None)

    heads = sections(new)
    if heads:
        one = heads[seed % len(heads)]
        add("dup-section", f"{new[:one.start()]}{one.group(0)}\n\nx\n\n{new[one.start():]}")
        add("level-skipped", f"{new[:one.end()]}\n\n#### Too deep\n\nx\n{new[one.end():]}")
        first = heads[0]
        end = heads[1].start() if len(heads) > 1 else len(new)
        add("missing-section", new[: first.start()] + new[end:])
        if len(heads) > 2:
            a, b, c = (h.start() for h in heads[:3])
            add("section-order", new[:a] + new[b:c] + new[a:b] + new[c:])
        cited = "\n\nSee `ADR-99999` and MILE-99998.\n"
        add("cites-missing-id", new[: first.end()] + cited + new[first.end() :])
        gone = "## References\n\n- `docs/none/there.md`"
        if "## References" in new:
            add("cites-missing-path", new.replace("## References", gone, 1))
        else:
            add("cites-missing-path", f"{new.rstrip()}\n\n{gone}\n")

    prefix = types[kind].get("prefix") or kind.upper()
    for field in pointers:
        add("pointer-missing:" + field, put(new, field, prefix + "-99999"))
        add("pointer-prose:" + field, put(new, field, "the one about hooks, see below"))
    if "Depends-on" in known:
        own = re.search(r"([A-Z]+-\d+)", record)
        add("self-cycle", put(new, "Depends-on", own.group(1)) if own else None)
    now = get(new, "Status")
    if "Status" in known and now:
        bare = without(new, "Status")
        add("field-case", put(bare, "status", now) if bare else None)
        add("untrimmed", put(new, "Status", f'"{now}  "'))
        add("yaml-broken", put(new, "Status", "[unclosed"))
        for value in status.get("values") or []:
            if value != get(old or new, "Status"):
                add("status-move:" + value, put(new, "Status", value))
    add("unknown-field", put(new, "Made-up", "yes"))
    if other_id and get(new, "Stable-Id"):
        add("stable-id-copied", put(new, "Stable-Id", other_id))
    wrong_number = lambda text: re.sub(
        r"(?m)^(# \D*?)(\d+)", lambda m: m.group(1) + "99997", text, count=1
    )
    add("title-number", wrong_number(new))

    classes = r"\*\*(structural|substantive|evidence)\*\*"
    cell = re.search(classes + r"( \|\s*)\Z", new) or re.search(classes + r" \|", new)
    if cell:
        end = cell.start() + len(cell.group(1)) + 4
        add("revlog-class", new[: cell.start()] + "**whatever**" + new[end:])
    if "> **Revision log**" in new:
        add("revlog-gone", new[: new.index("> **Revision log**")])
    if "|---|" in new and "> |" in new:
        receipt = (
            f"> | {today} | Recorded as approved in an agent session, not verified: "
            f"{record.split('.')[0]} Status moved from 'Proposed' to 'Accepted' (gate: type "
            f"{kind} to Accepted, by 'maintainers'); by {login}, at the permission prompt of "
            "the host 'claude-code'. **Why:** the person approved the move at the prompt. | "
            "**substantive** |"
        )
        pin = (
            f"> | {today} | Re-baselined (attested by {login}, identity: gh-verified, actor: "
            "agent): re-pinned `x.rs` 000000000000 -> 111111111111. Reason: x | **evidence** |"
        )
        with_row = lambda text, row: text.rstrip("\n") + "\n" + row + "\n"
        add("receipt-row", with_row(new, receipt))
        moved = put(new, "Status", (status.get("success") or ["Accepted"])[0]) if status else None
        add("receipt-row+status", with_row(moved, receipt) if moved else None)
        add("pin-row-forged", with_row(new, pin))
    if "Realized-by" in known:
        add("locator-missing", put(new, "Realized-by", "code:does/not/exist.rs"))
        stale = "code:.urzua/config.yaml@sha256:" + "0" * 64
        add("pin-stale", put(new, "Realized-by", stale))
    pinned = re.search(r"@sha256:[0-9a-f]{64}", new)
    if pinned:
        add("pin-changed", f"{new[:pinned.start()]}@sha256:{'ab' * 32}{new[pinned.end():]}")
    if "Last-audited" in known:
        add("hand-renewed", put(new, "Last-audited", today))
    add("two-errors", wrong_number(put(new, "Status", "Bogus")))
    add("emptied", " \n")
    add("crlf", new.replace("\n", "\r\n"))
    add("no-header", HEADER.sub("", new))
    return found
