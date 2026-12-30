#!/usr/bin/env python3
"""How much memory a machine at rest takes beyond that of its guest, with 1, 10 and 40 of them at once: what each one has written is paid by each, and the code that they only read is paid once.

    packaging/engine/memory.py [--pages NAME=SYMBOLS] NAME=PROGRAM ...

PROGRAM is the example `start` of oxhive-engine-kvm, or `oxhive-engine`, or `qemu-system-x86_64`. SYMBOLS is what `nm -C -n --defined-only` says of a program with its symbols: then it says which code was touched. It
ends badly if a NAME that is in memory.most takes more than what is said there. It runs as root in a container of Debian 13 that is thrown away (small.sh), with KVM."""
import argparse, bisect, collections, os, re, struct, sys, tempfile, time
from small import QUIET, Machine, system

GUEST = 128


def start(program, given):
    name = os.path.basename(program)
    if name.startswith("start"):
        return Machine([program, given[0], "--disk", given[1], "--line", QUIET, "--memory", str(GUEST), "--cpus", "1"])
    return Machine([program, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "1", "-m", str(GUEST), "-nodefaults", "-display", "none", "-serial", "stdio", "-kernel", given[0], "-initrd", given[1], "-append", QUIET])


def pieces(pid):
    """Each place of its memory that is not the guest's: where, what it is, and its figures in KiB."""
    out = []
    with open(f"/proc/{pid}/smaps") as f:
        for l in f:
            if head := re.match(r"([0-9a-f]+)-([0-9a-f]+) (\S+) (\S+) \S+ \S+ *(.*)", l):
                a, b = int(head[1], 16), int(head[2], 16)
                out.append((a, b, head[3], int(head[4], 16), head[5], {}))
            elif m := re.match(r"(\w+): +(\d+) kB", l):
                out[-1][5][m[1]] = int(m[2])
    return [p for p in out if p[1] - p[0] != GUEST << 20]


def figures(machines):
    pss = written = 0
    for m in machines:
        for p in pieces(m.p.pid):
            pss += p[5]["Pss"]
            written += p[5]["Private_Dirty"]
    return pss, written


def where(m):
    out = collections.Counter()
    for a, b, may, _, name, has in pieces(m.p.pid):
        out[f"{os.path.basename(name) or 'without a name'} {may}"] += has["Private_Dirty"]
    return "; ".join(f"{n}: {k}" for n, k in out.most_common(12) if k)


def touched(m, program, symbols):
    """The pages of the program that it has, by whose code there is most of in each one."""
    names, places = [], []
    with open(symbols) as f:
        for l in f:
            at, kind, name = l.rstrip("\n").split(" ", 2)
            places.append(int(at, 16)), names.append(name)
    mine = [p for p in pieces(m.p.pid) if p[4] == os.path.realpath(program)]
    base = min(p[0] for p in mine)
    count, code = collections.Counter(), collections.defaultdict(list)
    with open(f"/proc/{m.p.pid}/pagemap", "rb") as f:
        for a, b, may, _, _, _ in mine:
            f.seek(a // 4096 * 8)
            for n, (word,) in enumerate(struct.iter_unpack("<Q", f.read((b - a) // 4096 * 8))):
                if not word >> 63:
                    continue
                at = a - base + n * 4096
                has = collections.Counter()
                i = max(bisect.bisect_right(places, at) - 1, 0)
                while i < len(places) and places[i] < at + 4096:
                    end = places[i + 1] if i + 1 < len(places) else at + 4096
                    has[names[i]] += max(0, min(end, at + 4096) - max(places[i], at))
                    i += 1
                name = has.most_common(1)[0][0] if has else "?"
                whose = (re.search(r"[A-Za-z_]\w*(?=::)", name) or [name[:40]])[0]
                count[may, whose] += 1
                code[whose].append(name)
    print(f"  pages that it touched: {sum(count.values())}")
    for (may, whose), n in count.most_common(40):
        print(f"    {n:4} {may} {whose}: {'; '.join(x[:70] for x in list(dict.fromkeys(code[whose]))[:6])}")


def main():
    a = argparse.ArgumentParser()
    pair = lambda s: s.split("=", 1)
    a.add_argument("programs", nargs="+", type=pair)
    a.add_argument("--pages", action="append", default=[], type=pair)
    a = a.parse_args()
    pages, bad = dict(a.pages), []
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "memory.most")) as f:
        most = {l[0]: (int(l[1]), int(l[2])) for l in (l.split(None, 3) for l in f) if l and l[0][0] != "#"}
    table = []
    with tempfile.TemporaryDirectory(dir="/dev/shm") as at:
        given = system(at)
        for name, program in a.programs:
            row = [name]
            for many in (1, 10, 40):
                machines = []
                for _ in range(many):
                    machines.append(start(program, given))
                    machines[-1].until(b"= up\n")
                time.sleep(3)
                pss, written = figures(machines)
                row.append(f"{pss / many:.0f} ({written / many:.0f} written)")
                if many == 1:
                    one = pss
                    print(f"{name}: written, in KiB: {where(machines[0])}")
                    if name in pages:
                        touched(machines[0], program, pages[name])
                for m in machines:
                    m.end()
            row.append(f"{(pss - written):.0f}")
            table.append(row)
            if name in most:
                each, alone = most[name]
                if written / many > each or one > alone:
                    bad.append(f"{name}: each one writes {written / many:.0f} KiB of {each}, and one alone takes {one:.0f} of {alone}")
    print("| KiB for each machine | 1 | 10 | 40 | what the 40 share, once |")
    for row in table:
        print("|", " | ".join(row), "|")
    sys.exit("It takes more than it may. If it has to, say why in memory.most. " + "; ".join(bad) if bad else 0)


if __name__ == "__main__":
    main()
