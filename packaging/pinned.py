#!/usr/bin/env python3
"""Every action of the workflows is named by its commit, with its version beside it: a tag can be moved to another
commit, and nobody would see it here. Fails if one is not."""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
USES = re.compile(r"^\s*(?:-\s+)?uses:\s*(\S+)(.*)$")
PINNED = re.compile(r"[\w.-]+/[\w./-]+@[0-9a-f]{40}")


def loose(text):
    """The number of each line that names an action in another way, and the line."""
    for n, line in enumerate(text.splitlines(), 1):
        m = USES.match(line)
        # One of this same repository goes with its commit.
        if m and not m[1].startswith("./") and not (PINNED.fullmatch(m[1]) and re.fullmatch(r"\s+# v\d+(\.\d+)*", m[2])):
            yield n, line.strip()


def main():
    good = "      - uses: actions/checkout@" + "a" * 40 + " # v5.1.0\n"
    for bad in ["- uses: actions/checkout@v5", "  uses: a/b@main # v1", "- uses: a/b@" + "a" * 40]:
        assert list(loose(bad)), bad
    assert not list(loose(good + "- uses: ./here\n- run: echo\n"))
    found = [f"{f.relative_to(ROOT)}:{n}: {line}" for f in sorted([*(ROOT / ".github").rglob("*.y*ml"), *(ROOT / "packaging").rglob("action.y*ml")]) for n, line in loose(f.read_text(encoding="utf-8"))]
    print("\n".join(found) if found else "Every action is named by its commit.")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
