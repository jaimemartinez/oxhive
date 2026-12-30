#!/usr/bin/env python3
"""Runs all the rounds of TestFloat and says how many cases each operation did: testfloat.py WORK LEVEL SECONDS [OPERATION...]. testfloat.sh calls it."""
import collections, concurrent.futures, fnmatch, os, re, subprocess, sys, time

KINDS = ["8086-SSE", "8086", "ARM-VFPv2", "ARM-VFPv2-defaultNaN", "RISCV"]
ROUNDS = {0: "even", 1: "to zero", 2: "down", 3: "up", 4: "away", 6: "to odd"}


def rounds(name, depends):
    """What it depends on, each value with each other."""
    turns = ROUNDS if {"round", "given"} & depends else [0]
    for turn in turns:
        for after in (0, 1) if "tiny" in depends else (1,):
            for digits in (80, 64, 32) if "digits" in depends else (80,):
                for exact in (0, 1) if "given" in depends else (1,):
                    yield [turn, after, digits, exact]


def main():
    work, level, seconds, wanted = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:] or ["*"]
    what = [l.split() for l in subprocess.run([f"{work}/drive-RISCV"], capture_output=True, text=True, check=True).stdout.splitlines()]
    what = [(w[0], set(w[1:])) for w in what if any(fnmatch.fnmatch(w[0], p) for p in wanted)]
    if not what:
        sys.exit("no operation is called like that")
    todo = []
    for name, depends in what:
        for k, kind in enumerate(KINDS):
            if "bf16" in name and not os.path.exists(f"{work}/berkeley-softfloat-3/source/{kind}/s_bf16UIToCommonNaN.c"):
                continue
            # The kinds differ in the NaN and in the whole numbers out of place: the deepest level once, and the first one for the rest.
            deep = level if k == 0 else 1
            todo += [(name, kind, [name, k, *r, deep, k + 1, seconds]) for r in rounds(name, depends)]

    def run(one):
        name, kind, asked = one
        began = time.monotonic()
        p = subprocess.run([f"{work}/drive-{kind}", *map(str, asked)], capture_output=True, text=True, errors="replace")
        did = re.search(r"^In (\d+) tests, no errors found", p.stdout, re.M)
        return int(did[1]) if did and p.returncode == 0 else None, time.monotonic() - began >= seconds - 0.5, p.stdout + p.stderr

    count, cut, bad = collections.Counter(), collections.Counter(), collections.Counter()
    # Those of 80 bits are not asked to round to odd by TestFloat itself: SoftFloat does it, so it is asked here.
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for (name, kind, asked), (did, short, said) in zip(todo, pool.map(run, todo)):
            if did is None or did == 0:
                bad[name] += 1
                if bad[name] <= 2:
                    print(f"FAIL {name} {kind} {ROUNDS[asked[2]]} {asked[3:]}\n" + "\n".join(said.splitlines()[:12]), flush=True)
            else:
                count[name] += did
                cut[name] += short
    turns = collections.Counter(t[0] for t in todo)
    for name, _ in what:
        if not bad[name]:
            print(f"good {name}: {count[name]:,} cases in {turns[name]} rounds" + (f", {cut[name]} of them cut after {seconds} s" if cut[name] else ", whole"))
        else:
            print(f"FAIL {name}: {bad[name]} of {turns[name]} rounds")
    print(f"{sum(count.values()):,} cases at level {level}; {len(what) - len(bad)} of {len(what)} operations are right")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
