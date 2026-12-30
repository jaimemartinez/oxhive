#!/usr/bin/env python3
"""Every job of the workflows runs in the node with Debian 13 (packaging/debian), which is the system that people have. One that is on the
computer of GitHub, or in a container over its kernel, says why just before its `runs-on`, and so does a step that leaves the node:

    # Outside: the servers are machines with Debian 13 of their own.

Fails if one does not."""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NODE = "python3 packaging/debian/node.py run {0}"
SHELL = re.compile(r"shell:\s*['\"]?" + re.escape(NODE))
WHY = re.compile(r"\s*# Outside: \S+ \S+")

# Those that have not been moved yet, or were moved and have not passed there. What they prove, they prove on another system. This list only gets shorter: a
# new workflow is not put here, and one that is in its place is taken out.
LATER = set("""
    android android-translator android-used arm arm-engine arm-fast arm-node asked balance bring busy complains control devices everyday folders full
    guide-install guide-storage installs levels libraries living machines map measures move-now networks nfs-locks overhead own-rules people phones
    processors proxmox reactions repaired secure-boot servers stuck-drive systems tasks three-servers two-nodes way windows writing zfs-cache
""".split())


def jobs(text):
    """What is before the jobs, and the number of the line and the lines of each one."""
    lines = text.splitlines()
    first = lines.index("jobs:")
    at = [n for n, l in enumerate(lines) if n > first and re.match(r"  [\w-]+:\s*$", l)]
    return lines[:first], [(a, lines[a:b]) for a, b in zip(at, [*at[1:], len(lines)])]


def told(lines, n):
    """Whether the comment just before that line says why."""
    while n and lines[n - 1].lstrip().startswith("#"):
        n -= 1
        if WHY.match(lines[n]):
            return True
    return False


def wrong(text):
    """The number of each line that should say why, and what is missing."""
    head, all_ = jobs(text)
    always = any(SHELL.search(l) for l in head)
    for at, lines in all_:
        on = next((n for n, l in enumerate(lines) if re.match(r"    runs-on:", l)), None)
        if on is None:
            continue
        # A step has its own at a deeper place.
        inside = always or any(SHELL.search(l) and re.match(r"    \S|      run:", l) for l in lines)
        own = [n for n, l in enumerate(lines) if re.match(r"\s{8,}(- )?shell:", l)]
        # In a container over the kernel of that computer.
        yield from ((at + n + 1, "this job is over another kernel, and does not say why") for n, l in enumerate(lines) if "shallow:" in l and not told(lines, n))
        if not inside and not told(lines, on):
            yield at + on + 1, "this job is not in the node, and does not say why"
        if inside:
            yield from ((at + n + 1, "this step leaves the node, and does not say why") for n in own if not told(lines, n))


def main():
    node = "jobs:\n  a:\n    runs-on: ubuntu-24.04\n    defaults: { run: { shell: '" + NODE + "' } }\n    steps:\n      - run: a\n"
    assert not list(wrong(node))
    assert len(list(wrong(node + "      - run: a\n        shell: bash\n"))) == 1
    assert not list(wrong(node + "      - run: a\n        # Outside: it needs docker\n        shell: bash\n"))
    assert len(list(wrong(node + "        with: { shallow: true }\n"))) == 1
    assert len(list(wrong("jobs:\n  a:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: a\n"))) == 1
    assert not list(wrong("jobs:\n  a:\n    # Outside: it only reads text.\n    # Nothing else.\n    runs-on: ubuntu-24.04\n"))
    said = {f: list(wrong(f.read_text(encoding="utf-8"))) for f in sorted((ROOT / ".github/workflows").glob("*.y*ml"))}
    found = [f"{f.relative_to(ROOT)}:{n}: {what}" for f, all_ in said.items() if f.stem not in LATER for n, what in all_]
    waiting = {f.stem for f, all_ in said.items() if all_}
    found += [f"packaging/where.py: {x} is in its place now, or does not exist: take it out of LATER" for x in sorted(LATER - waiting)]
    print("\n".join(found) if found else f"Every job runs in Debian 13, or says why not. Still to be moved: {len(LATER)} workflows")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
