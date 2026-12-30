#!/usr/bin/env python3
"""Whether every module of this crate says where it comes from, and whether what was taken over has its notice in NOTICES.md.

A module begins with a line `// From:`, `// Spec:`, `// Public:` or `// Own`, as packaging/engine/licences.py explains. The files of QEMU that may be taken
over are those of docs/engine-specs/TAKE.tsv and LOOKED.tsv; the descriptions, those that RECORD-BLOCKS.md or RECORD.md speak of. No file has the mail address of anybody.
Ends with 1 if anything is wrong."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
SPECS = os.path.join(HERE, "..", "..", "docs", "engine-specs")
GRANT = "Permission is hereby granted, free of charge, to any person obtaining a copy"
MAIL = re.compile(r"[\w.+-]+@[\w-]+\.\w")


def read(*path):
    with open(os.path.join(*path), encoding="utf-8") as f:
        return f.read()


def look(modules, allowed, notices, record):
    """What is wrong. `modules` is {path: text}."""
    bad, used = [], {}
    for path, text in sorted(modules.items()):
        top = re.match(r"(?:(?://.*)?\n)*", text)[0]
        origins = re.findall(r"^// (From|Spec|Public): *(.*?) *$", top, re.M)
        if not origins and not re.search(r"^// Own$", top, re.M):
            bad.append(f"{path} does not say where it comes from")
        for kind, what in origins:
            files = re.findall(r"[\w./-]+\.(?:c|h|inc)\b" if kind == "From" else r"docs/engine-specs/([\w-]+\.md)", what)
            if not what or (not files and kind != "Public"):
                bad.append(f"{path}: {kind} what")
            for name in files:
                if kind == "From":
                    used.setdefault(name, set()).add(path)
                elif kind == "Spec" and name not in record:
                    bad.append(f"{path}: no record speaks of {name}")
    told = {m[1]: set(re.findall(r"`([^`]+)`", m[2])) for m in re.finditer(r"^## `([^`]+)`\n\nIn (.*)\.\n\n```text\n(?=[^`]*copyright)", notices, re.M | re.I)}
    for name, where in sorted(used.items()):
        if name not in allowed:
            bad.append(f"{name} is not in TAKE.tsv or LOOKED.tsv: {', '.join(sorted(where))}")
        if name not in told:
            bad.append(f"{name} has no notice in NOTICES.md")
        bad += [f"NOTICES.md does not say that {name} is in {w}" for w in sorted(where - told.get(name, where))]
    if used and GRANT not in " ".join(notices.split()):
        bad.append("NOTICES.md has not the text of the licence")
    # The names stay and the addresses go. The address is not printed: this can be read by anybody.
    for path, text in [*sorted(modules.items()), ("NOTICES.md", notices)]:
        bad += [f"{path}:{n} has a mail address" for n, line in enumerate(text.split("\n"), 1) if MAIL.search(line)]
    return bad


def test():
    good = f"## `a/b.c`\n\nIn `src/x.rs`.\n\n```text\nCopyright (c) 2003 X\n```\n\n{GRANT}"
    ask = lambda text, notices=good: look({"src/x.rs": text}, {"a/b.c"}, notices, "A.md")
    assert not ask("// From: a/b.c of QEMU 10.0.16\n//\n// Copyright\nuse x;") and not ask("// Own\n") and not ask("// Spec: docs/engine-specs/A.md, section 2\n")
    for text in ("", "use x;\n// Own\n", "// From:\n", "// From: a/c.c\n", "// From: a/b.c, d.h\n", "// Spec: docs/engine-specs/B.md\n", "// Spec: x\n", "// Public:\n", "// Own\n// x@" + "y.org\n"):
        assert ask(text), text
    for notices in ("", good.replace("a/b.c", "a/d.c"), good.replace("x.rs", "y.rs"), good.replace("Copyright", ""), good.replace("free of charge", ""), good + " x@" + "y.org"):
        assert ask("// From: a/b.c\n", notices), notices


def main():
    test()
    modules, others = {}, []
    for at, below, files in os.walk(HERE):
        below[:] = [d for d in below if d != "target"]
        for f in files:
            if f.endswith(".rs"):
                path = os.path.join(at, f)
                modules[os.path.relpath(path, HERE).replace("\\", "/")] = read(path)
            elif f.endswith((".py", ".sh", ".toml", ".md")) and MAIL.search(read(at, f)):
                others.append(f"{f} has a mail address")
    allowed = {line.split("\t")[0].strip() for n in ("TAKE.tsv", "LOOKED.tsv") for line in read(SPECS, n).splitlines() if not line.startswith("#")}
    record = "".join(read(SPECS, n) for n in ("RECORD-BLOCKS.md", "RECORD.md") if os.path.exists(os.path.join(SPECS, n)))
    bad = look(modules, allowed, read(HERE, "NOTICES.md"), record) + others
    if bad:
        sys.exit("The origin of the modules is not in order:\n  " + "\n  ".join(bad))
    print(f"{len(modules)} modules say where they come from, and what was taken over has its notice")


if __name__ == "__main__":
    main()
