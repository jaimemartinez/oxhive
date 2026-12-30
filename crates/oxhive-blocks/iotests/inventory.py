#!/usr/bin/env python3
"""Every iotest, once for each format and protocol that it is for: its place in the order and its state.

Prints Markdown. The counts are always over all of them, and not only over those that were tried.
--results takes the files that run.py leaves (of two that speak of the same, the last one counts), and
--record the logs of the stand-ins that record.sh makes, which say what each test needs.
"""

import argparse
import collections
import csv
import re
import sys

import catalog

PLACES = (
    "qcow2 and raw over file: tools",
    "qcow2 and raw over file: daemon",
    "qcow2 and raw over file: machine",
    "qcow2 and raw over file: need not known yet",
    "luks, and qcow2 and raw over nbd",
    "vmdk, vhdx, vpc and vdi",
    "the other formats",
    "over fuse, nfs, ssh and rbd",
)
NEEDS = ("tools", "daemon", "machine")  # each one includes those before
STATES = {"pass": "pass", "fail": "fail", "notrun": "not run", "different": "different on purpose", "": "not tried"}
ESCAPE = {"\\\\": "\\", "\\t": "\t", "\\n": "\n", "\\r": "\r"}


def only_asks(arguments):
    """Whether a call only asks what the program has (`-machine help`, `-drive format=help`)."""
    if any(a in ("-h", "-help", "--help", "-version", "--version") for a in arguments):
        return True
    return any(option.startswith("-") and re.search(r"(^|[,=])help(,|$)", value)
               for option, value in zip(arguments, arguments[1:]))


def need_of(program, arguments):
    if program.endswith(("-img", "-io", "-nbd")) or only_asks(arguments):
        return "tools"
    return "daemon" if program.endswith("-storage-daemon") else "machine"


def read_records(paths, tests, results):
    """What each test needs and the programs that it used, by its name, from any format where it ran."""
    names = {test.base: test.name for test in tests}
    needs, programs = {}, collections.defaultdict(set)
    left_out = set()
    for path in paths:
        with open(path, encoding="utf-8", errors="surrogateescape", newline="\n") as file:
            for line in file:
                words = [re.sub(r"\\[\\tnr]", lambda m: ESCAPE[m[0]], w) for w in line.rstrip("\n").split("\t")]
                parts = words[0].split("-", 2)
                if len(words) < 2 or len(parts) < 3 or parts[2] not in names:
                    continue  # check itself also calls the programs, outside of any test
                fmt, protocol, name = parts[0], parts[1], names[parts[2]]
                # One that was not run may have called a program only to find that out.
                if results.get((name, fmt, protocol), ("",))[0] not in ("pass", "fail", "different"):
                    left_out.add((name, fmt, protocol))
                    continue
                need = need_of(words[1], words[2:])
                needs[name] = max(needs.get(name, "tools"), need, key=NEEDS.index)
                programs[name].add(words[1])
    if left_out:
        catalog.warn(f"{len(left_out)} records are of tests with no result that says that they ran, and say nothing")
    return needs, programs


def place_of(fmt, protocol, need):
    if protocol not in ("file", "nbd"):
        return 7
    if fmt in ("qcow2", "raw"):
        if protocol == "nbd":
            return 4
        return NEEDS.index(need) if need else 3
    if fmt == "luks":
        return 4
    return 5 if fmt in ("vmdk", "vhdx", "vpc", "vdi") else 6


def table(head, rows):
    print("| " + " | ".join(head) + " |")
    print("|---|" + "---:|" * (len(head) - 1))
    for row in rows:
        print("| " + " | ".join(map(str, row)) + " |")
    print()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tests", metavar="TESTS", help="the folder tests/qemu-iotests")
    parser.add_argument("--results", metavar="FILE", action="append", default=[])
    parser.add_argument("--record", metavar="LOG", action="append", default=[])
    parser.add_argument("--csv", metavar="FILE", help="write all the rows there")
    options = parser.parse_args()

    tests = [t for t in catalog.find_tests(options.tests) if t.formats and t.protocols]
    results = {}
    for path in options.results:
        results.update(catalog.read_results(path))
    needs, programs = read_records(options.record, tests, results)

    rows = []
    for test in tests:
        for fmt in test.formats:
            for protocol in test.protocols:
                state, reason = results.get((test.name, fmt, protocol), ("", ""))
                need = needs.get(test.name, "")
                rows.append((place_of(fmt, protocol, need), test, fmt, protocol, need, state, reason))
    rows.sort(key=lambda row: row[0])

    strangers = results.keys() - {(test.name, fmt, protocol) for _, test, fmt, protocol, *_ in rows}
    if strangers:
        catalog.warn(f"{len(strangers)} results are of what is not in the inventory, and are not counted: "
                     + ", ".join("/".join((f, p, t)) for t, f, p in sorted(strangers)[:5]))

    if options.csv:
        with open(options.csv, "w", encoding="utf-8", newline="") as file:
            writer = csv.writer(file, lineterminator="\n")
            writer.writerow("order place test format protocol need programs state reason groups".split())
            for place, test, fmt, protocol, need, state, reason in rows:
                writer.writerow((place + 1, PLACES[place], test.name, fmt, protocol, need or "not known",
                                 " ".join(sorted(programs[test.name])), STATES[state], reason,
                                 " ".join(test.groups)))

    count = collections.Counter(row[5] for row in rows)
    print(f"**{count['pass']} pass of {len(rows)}** ({len(tests)} tests, each one once for each format and protocol "
          f"that it is for): {count['fail']} fail, {count['notrun']} not run, "
          f"{count['different']} different on purpose, {count['']} not tried.\n")

    by_place = collections.Counter((row[0], row[5]) for row in rows)
    lines = []
    for place, title in enumerate(PLACES):
        counts = [by_place[place, state] for state in STATES]
        lines.append([place + 1, title, sum(counts), *counts])
    lines.append(["", "**all**", len(rows), *(count[state] for state in STATES)])
    table(["Order", "What", "All", *(s.capitalize() for s in STATES.values())], lines)

    everything = collections.Counter()
    passed = collections.Counter()
    for _, _, fmt, protocol, _, state, _ in rows:
        for cell in ((fmt, protocol), (fmt, ""), ("", protocol), ("", "")):
            everything[cell] += 1
            passed[cell] += state == "pass"
    print("Those that pass, of all that there are:\n")
    table(["Format", *catalog.PROTOCOLS, "all"],
          [[fmt or "**all**", *(f"{passed[fmt, p]}/{everything[fmt, p]}" if everything[fmt, p] else ""
                                for p in (*catalog.PROTOCOLS, ""))] for fmt in (*catalog.FORMATS, "")])

    needed = collections.Counter(needs.get(test.name, "") for test in tests)
    print(f"What each of the {len(tests)} tests needs, as far as it was recorded:\n")
    table(["Need", "Tests"], [*((need, needed[need]) for need in NEEDS), ("not known yet", needed[""])])


if __name__ == "__main__":
    sys.exit(main())
