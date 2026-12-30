#!/usr/bin/env python3
"""Measures the qemu-img of the system and ours doing the same, by turns: time, time of processor, the most memory and calls to the system.

    against.py ORIGINAL OURS FOLDER [--rounds N] [--size MIB] [--only PATTERN]

Of each one the median is said, and the lowest and the highest between parentheses. Of the time, also between which two numbers the ratio is with a
certainty of 95 %, from the turns themselves: if 1.00 is between them, nobody is known to win. With 7 rounds they are far apart; `--rounds 60` tells more. The first round is not counted. The calls are counted apart,
once, with strace if it is there, and the memory in three runs, with the program `time`. FOLDER has to be on a disk that takes O_DIRECT.
"""

import argparse
import os
import random
import re
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

M = 2**20


def run(program, args, prefix=()):
    start = time.monotonic()
    child = subprocess.Popen([*prefix, program, *map(str, args)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    said = child.stderr.read()
    _, status, used = os.wait4(child.pid, 0)
    child.returncode = os.waitstatus_to_exitcode(status)
    if child.returncode:
        sys.exit(f"{program} {' '.join(map(str, args))}: {child.returncode}: {said.decode(errors='replace')}")
    return time.monotonic() - start, used.ru_utime + used.ru_stime


def most(program, args, at):
    """The most memory. A program begins with that of whoever starts it, so here a small one stands in between."""
    run("time", ["-q", "-f", "%M", "-o", at / "used", program, *args])
    return int((at / "used").read_text()) / 1024


# What is in the disks that are converted. Every cluster of the qcow2 ones is there, also the zeros of `zeros`; those of `disk` have holes.
KINDS = ("random", "zeros", "half", "disk")


def fill(f, kind, size, chance):
    """Writes what one of each kind has."""
    if kind == "disk":
        # As the files of a system: most are small and some very large, text and data already compressed, with room between them.
        at = 0
        while at < size:
            n = min(int(chance.lognormvariate(11, 2.2)) // 4096 * 4096 + 4096, 64 * M, size - at)
            what = chance.random()
            if what < 0.3:
                f.seek(n, 1)
            elif what < 0.35:
                f.write(bytes(n))
            elif what < 0.65:
                f.write((chance.randbytes(600) * (n // 600 + 1))[:n])
            else:
                f.write(chance.randbytes(n))
            at += n
        f.truncate(size)
        return
    for n in range(size // M):
        f.write(bytes(M) if kind == "zeros" or (kind == "half" and n % 2) else chance.randbytes(M))


def works(at, size):
    """Name, arguments, what is made and has to go before each time, and whether it writes in an image that both use."""
    new, count = at / "new", 100_000
    # A step that is odd in units of 4 KiB goes through the whole image, far from the one before each time.
    far = ["-s", 4096, "-S", 4096 * 40_503]
    yield "--version", ["--version"], None, None
    yield "info of an image", ["info", at / "full.qcow2"], None, None
    yield "create, 1 TiB", ["create", "-f", "qcow2", new, "1T"], new, None
    yield "check of a full image", ["check", at / "full.qcow2"], None, None
    for kind in KINDS:
        for a, b in (("raw", "qcow2"), ("qcow2", "qcow2"), ("qcow2", "raw")):
            yield f"convert {a} to {b}, {kind}", ["convert", "-f", a, "-O", b, at / f"{kind}.{a}", new], new, None
        yield f"convert qcow2 to qcow2, {kind}, O_DIRECT", ["convert", "-T", "none", "-t", "none", "-f", "qcow2", "-O", "qcow2", at / f"{kind}.qcow2", new], new, None
    yield "convert to qcow2, compressed", ["convert", "-c", "-f", "raw", "-O", "qcow2", at / "small.raw", new], new, None
    for cache, much in (("writeback", count), ("none", count // 5)):
        for depth in (1, 32):
            for write in (False, True):
                name = f"{much} scattered {'writes' if write else 'reads'} of 4 KiB, {depth} at once, {'O_DIRECT' if cache == 'none' else 'with the memory of the system'}"
                args = ["bench", "-f", "qcow2", "-t", cache, "-c", much, "-d", depth, *far, *(["-w", "--pattern=85"] if write else []), at / "full.qcow2"]
                yield name, args, None, at / "full.qcow2" if write else None
    # So many tables that nobody keeps them all in memory: one of 64 KiB for each 512 MiB of the disk.
    yield "info of an image of 1 TiB", ["info", at / "large.qcow2"], None, None
    yield "check of an image of 1 TiB", ["check", at / "large.qcow2"], None, None
    yield "20000 scattered reads of 4 KiB over 1 TiB, 32 at once", ["bench", "-f", "qcow2", "-c", 20_000, "-d", 32, "-s", 4096, "-S", (1 << 31) - 4096, at / "large.qcow2"], None, None


def middle(values, form):
    return f"{form(statistics.median(values))} ({form(min(values))}-{form(max(values))})"


def sure(ours, theirs):
    """Between which two numbers the ratio of the medians is, 95 times of 100. Each turn goes with its pair: a machine that is slow for a while is so for both."""
    chance, n = random.Random(1), len(ours)
    found = []
    for _ in range(2000):
        turns = [chance.randrange(n) for _ in range(n)]
        found.append(statistics.median(ours[i] for i in turns) / statistics.median(theirs[i] for i in turns))
    found.sort()
    return found[49], found[1949]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("original")
    p.add_argument("ours")
    p.add_argument("folder", type=Path)
    p.add_argument("--rounds", type=int, default=7)
    p.add_argument("--size", type=int, default=1024)
    p.add_argument("--only", default="", help="those whose name has this pattern")
    o = p.parse_args()
    at = o.folder
    at.mkdir(parents=True)
    both = {"QEMU": o.original, "ours": o.ours}
    for name, program in both.items():
        print(name, program, subprocess.run([program, "--version"], capture_output=True, text=True, check=True).stdout.splitlines()[0])

    # Data that does not repeat, half of it compressible.
    chance = random.Random(1)
    for name, size in (("dense.raw", o.size), ("small.raw", o.size // 8)):
        with open(at / name, "wb") as f:
            for _ in range(size):
                f.write(chance.randbytes(M // 2) + chance.randbytes(64) * (M // 128))
    # Every cluster is there, so that the writes give no new ones and each turn finds the same.
    subprocess.run([o.original, "convert", "-f", "raw", "-O", "qcow2", at / "dense.raw", at / "full.qcow2"], check=True)
    (at / "dense.raw").unlink()
    for kind in KINDS:
        with open(at / f"{kind}.raw", "wb") as f:
            fill(f, kind, o.size * M, chance)
        every = [] if kind == "disk" else ["-S", "0"]
        subprocess.run([o.original, "convert", *every, "-f", "raw", "-O", "qcow2", at / f"{kind}.raw", at / f"{kind}.qcow2"], check=True)
    subprocess.run([o.original, "create", "-q", "-f", "qcow2", "-o", "preallocation=metadata", at / "large.qcow2", "1T"], check=True)

    strace = shutil.which("strace")
    print(f"{o.size} MiB, {o.rounds} rounds by turns. Seconds, seconds of processor, MiB, calls\n")
    for name, args, made, written in works(at, o.size * M):
        if not re.search(o.only, name):
            continue
        got = {who: [] for who in both}
        for turn in range(o.rounds + 1):
            for who in list(both) if turn % 2 else reversed(both):
                if made:
                    made.unlink(missing_ok=True)
                    os.sync()
                one = run(both[who], args)
                if written:
                    os.sync()
                if turn:
                    got[who].append(one)
        print(name)
        used = {}
        for who, program in both.items():
            memory = []
            for _ in range(3):
                if made:
                    made.unlink(missing_ok=True)
                memory.append(most(program, args, at))
            calls = "?"
            if strace:
                if made:
                    made.unlink(missing_ok=True)
                run(program, args, (strace, "-f", "-c", "-o", str(at / "calls")))
                total = re.search(r"^\s*100\.00\s+\S+\s+(?:\d+\s+)?(\d+)\s.*total$", (at / "calls").read_text(), re.M)
                calls = total[1] if total else "?"
            wall, cpu = zip(*got[who])
            used[who] = statistics.median(memory)
            seconds = "{:.3f}".format
            print(f"  {who}: {middle(wall, seconds)}  cpu {middle(cpu, seconds)}  memory {middle(memory, '{:.1f}'.format)}  calls {calls}")
        a, b = ([statistics.median(v) for v in zip(*got[who])] for who in both)
        low, high = sure([x[0] for x in got["ours"]], [x[0] for x in got["QEMU"]])
        apart = max(x[0] for x in got["ours"]) < min(x[0] for x in got["QEMU"]) or max(x[0] for x in got["QEMU"]) < min(x[0] for x in got["ours"])
        print(f"  ours / QEMU: time {b[0] / a[0]:.2f}{'' if apart else ' (the two overlap)'}, sure {low:.3f} to {high:.3f}, processor {b[1] / max(a[1], 1e-6):.2f}, memory {used['ours'] / used['QEMU']:.2f}\n", flush=True)
    for name in ("full.qcow2",):
        subprocess.run([o.original, "check", at / name], check=True)


if __name__ == "__main__":
    main()
