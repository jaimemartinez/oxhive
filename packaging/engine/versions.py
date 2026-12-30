#!/usr/bin/env python3
"""What each version of the two PCs changes in the devices, asked of QEMU itself: it makes crates/oxhive-engine-boards/src/versions.tsv, or says whether it is still right.

    versions.py make PROGRAM   writes the table on its output      versions.py check PROGRAM TABLE   ends badly if they differ

The table has, from the newest version to the oldest, what each one adds to the one after it: family (`*` for both), version, type, property and value. The last one counts.
A line that begins with `=` has instead what the program says of the machine itself: name, most processors, whether it is deprecated."""
import json, re, subprocess, sys

FAMILIES = {"pc-q35-": "q35", "pc-i440fx-": "pc"}


def ask(program):
    p = subprocess.Popen([program, "-machine", "none", "-display", "none", "-nodefaults", "-qmp", "stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    def say(order, **arguments):
        p.stdin.write(json.dumps({"execute": order, "arguments": arguments}) + "\n")
        p.stdin.flush()
        for line in p.stdout:
            answer = json.loads(line)
            if "return" in answer or "error" in answer:
                return answer["return"]
        sys.exit(f"{program} ended before answering")
    p.stdout.readline()
    say("qmp_capabilities")
    machines = say("query-machines", **{"compat-props": True})
    say("quit")
    p.wait(30)
    return machines


def table(program):
    found = {f: {} for f in FAMILIES.values()}
    for m in ask(program):
        for start, family in FAMILIES.items():
            if m["name"].startswith(start):
                found[family][tuple(map(int, re.findall(r"\d+", m["name"][len(start):])))] = m
    out, steps = [], {}
    for family, versions in found.items():
        before = []
        for v in sorted(versions, reverse=True):
            m = versions[v]
            out.append("\t".join(["=", m["name"], str(m["cpu-max"]), "deprecated" if m.get("deprecated") else "good"]))
            now = [(p["qom-type"], p["property"], p["value"]) for p in m["compat-props"]]
            if now[: len(before)] != before:
                sys.exit(f"{m['name']} does not begin with what the version after it has: the table cannot be made of steps")
            steps[family, v] = now[len(before):]
            before = now
    versions = sorted({v for _, v in steps}, reverse=True)
    for v in versions:
        q35, pc = steps.get(("q35", v)), steps.get(("pc", v))
        for family, step in [("*", q35)] if q35 == pc else [("q35", q35), ("pc", pc)]:
            for row in step or []:
                if any(c in part for part in row for c in "\t\n"):
                    sys.exit(f"a property has a tab in it: {row}")
                out.append("\t".join([family, ".".join(map(str, v)), *row]))
    return "\n".join(out) + "\n"


if len(sys.argv) == 3 and sys.argv[1] == "make":
    sys.stdout.write(table(sys.argv[2]))
elif len(sys.argv) == 4 and sys.argv[1] == "check":
    with open(sys.argv[3], encoding="utf-8") as f:
        there = "".join(l for l in f if not l.startswith("#"))
    now = table(sys.argv[2])
    if there != now:
        a, b = set(there.splitlines()), set(now.splitlines())
        sys.exit("the table is not what the program says\n" + "\n".join(["only there: " + l for l in sorted(a - b)][:20] + ["only the program: " + l for l in sorted(b - a)][:20]))
    print(f"{len(now.splitlines())} lines, as the program says")
else:
    sys.exit(__doc__)
