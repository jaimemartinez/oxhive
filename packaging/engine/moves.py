#!/usr/bin/env python3
"""A Linux of Debian 13 that is taken from one process of our engine to another one, again and again, while it writes in half of its memory with every processor.

    WHAT=moves.py packaging/engine/small.sh ENGINE GUEST OUT [--moves 10]      GUEST is moves.c, compiled

The guest says each second how many pages it wrote, and whether any of them, a number in a register or its time was not what it had to be. A move is good if the guest goes on with the next number in the other process, with nothing wrong in it,
nothing that its kernel complains of, and the first process does nothing more. With `--beside N` QEMU does the same in the same computer, by turns, N times each one. In OUT it leaves what the serial port said in each process, and `figures.json`. It runs as root in a container that is thrown away."""
import argparse, glob, json, os, re, socket, statistics, subprocess, sys, tempfile, time

# What a kernel says when its time, its interrupts or its memory are not as they were.
COMPLAINS = re.compile(r"clocksource: .*(?:unstable|skew)|TSC unstable|stall on CPU|detected stalls|soft lockup|hard LOCKUP|BUG:|Oops|WARNING:|Call Trace|segfault|blocked for more|nobody cared|Kernel panic|general protection")


def sh(*a, **more):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **more).stdout


def system(at, guest):
    sh("dpkg-deb", "-x", glob.glob("/kernels/*.deb")[0], f"{at}/k")
    os.makedirs(f"{at}/r")
    sh("cp", guest, f"{at}/r/init")
    os.chmod(f"{at}/r/init", 0o755)
    subprocess.run(f"find . | cpio -o -H newc --quiet >{at}/disk", shell=True, cwd=f"{at}/r", check=True)
    return glob.glob(f"{at}/k/boot/vmlinuz-*")[0], f"{at}/disk"


class Engine:
    all = []

    def __init__(self, args, at, name, more=()):
        self.name, self.serial, self.err = name, f"{at}/{name}.txt", open(f"{at}/{name}.err", "w+")
        way = f"/tmp/{name}.qmp"
        self.p = subprocess.Popen([*args, "-serial", f"file:{self.serial}", "-qmp", f"unix:{way},server=on,wait=off", *more], stdin=subprocess.DEVNULL, stderr=self.err)
        Engine.all.append(self)
        for _ in range(2000):
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(way)
                break
            except OSError:
                if self.p.poll() is not None:
                    self.fail("it ended at its start")
                time.sleep(0.005)
        else:
            self.fail("nobody answers")
        s.settimeout(120)
        self.talk = s.makefile("rw")
        self.talk.readline()
        self.ask("qmp_capabilities")

    def fail(self, why):
        self.err.seek(0)
        sys.exit(f"FAIL {self.name}: {why}\n{self.err.read()[-4000:]}\n{self.said()[-4000:]}")

    def ask(self, order, **with_):
        self.talk.write(json.dumps({"execute": order, "arguments": with_}) + "\n")
        self.talk.flush()
        while True:
            l = self.talk.readline()
            if not l:
                self.fail(f"it closed before answering to {order}")
            l = json.loads(l)
            if "error" in l:
                self.fail(f"{order}: {l['error']}")
            if "return" in l:
                return l["return"]

    def said(self):
        try:
            with open(self.serial, errors="replace") as f:
                return f.read()
        except FileNotFoundError:
            return ""

    def turns(self):
        return [(int(n), int(w), int(b), int(s)) for n, w, b, s in re.findall(r"=turn (\d+) cpus \d+ pages \d+ written (\d+) bad (\d+) slept (\d+) ms", self.said())]

    def until(self, done, what, limit=90):
        end = time.monotonic() + limit
        while time.monotonic() < end:
            if got := done():
                return got
            if self.p.poll() is not None:
                self.fail(f"it ended while waiting for {what}")
            time.sleep(0.02)
        self.fail(f"it never came to {what}")

    def moved(self, limit=180):
        def look():
            m = self.ask("query-migrate")
            if m.get("status") in ("failed", "cancelled"):
                self.fail(f"the move: {m}")
            return m if m.get("status") == "completed" else None
        return self.until(look, "the end of the move", limit)

    def end(self):
        self.p.kill()
        self.p.wait()


def one(name, args, out, moves, limits):
    at = f"{out}/{name}"
    os.makedirs(at)
    print(f"== {name}: {' '.join(args)}", flush=True)
    here = Engine(args, at, f"{name}-0")
    here.until(lambda: len(here.turns()) >= 3, "three turns", 120)
    figures, last = [], 0
    for n in range(1, moves + 1):
        way = f"unix:/tmp/{name}-{n}.way"
        there = Engine(args, at, f"{name}-{n}", ["-incoming", way])
        here.ask("migrate-set-capabilities", capabilities=[{"capability": "auto-converge", "state": True}])
        here.ask("migrate-set-parameters", **limits)
        here.ask("migrate", uri=way)
        m = here.moved()
        there.until(lambda: there.ask("query-status")["status"] == "running", "running there")
        if (s := here.ask("query-status")["status"]) != "postmigrate":
            here.fail(f"it is {s} after the move")
        before = here.said()
        # A line may be half in each one.
        whole = lambda: here.said() + there.said()
        turns = lambda: [int(t) for t in re.findall(r"=turn (\d+) .*? clock \S+\r?\n", whole())]
        first = len(turns())
        there.until(lambda: len(turns()) >= first + 3, "three turns more")
        if here.said() != before:
            here.fail("it goes on after the machine went away")
        text = whole()
        numbers = turns()
        if numbers != list(range(numbers[0], numbers[0] + len(numbers))):
            there.fail(f"the turns are {numbers}")
        # What the kernel says at its start is of the computer, and not of the move.
        complains = [l for l in there.said().splitlines() if COMPLAINS.search(l)]
        if wrong := re.findall(r"=bad .*|=turn .* bad [1-9].*", text) + ([] if "qemu" in args[0] else complains):
            there.fail(f"it is not as it was: {wrong[:20]}")
        if complains:
            print("  the kernel complains:", complains[:5], flush=True)
        slept = [t[3] for t in there.turns()]
        ram = m["ram"]
        figures.append({"stopped, ms": m["downtime"], "all, ms": m["total-time"], "MiB": round(ram["transferred"] / 2**20), "rounds": ram["dirty-sync-count"], "held back, %": m.get("cpu-throttle-percentage", 0), "longest second, ms": max(slept)})
        print(n, figures[-1], flush=True)
        here.end()
        here = there
    print(here.turns()[-1:], "after", moves, "moves")
    here.end()
    return figures


def main():
    p = argparse.ArgumentParser()
    p.add_argument("engine"), p.add_argument("guest"), p.add_argument("out")
    p.add_argument("--moves", type=int, default=10)
    p.add_argument("--beside", type=int, default=0)
    a = p.parse_args()
    os.makedirs(a.out, exist_ok=True)
    with tempfile.TemporaryDirectory(dir="/dev/shm") as at:
        kernel, disk = system(at, a.guest)
        base = [a.engine, "-accel", "kvm", "-cpu", "host", "-nodefaults", "-display", "none", "-kernel", kernel, "-initrd", disk, "-append", "console=ttyS0 panic=-1"]
        fast = {"max-bandwidth": 1 << 30, "downtime-limit": 300}
        # So slow that it has to hold the processors back.
        slow = {"max-bandwidth": 200 << 20, "downtime-limit": 100}
        kinds = {
            "q35": ([*base, "-machine", "q35", "-smp", "4", "-m", "512"], a.moves, fast),
            "pc": ([*base, "-machine", "pc", "-smp", "2", "-m", "256"], a.moves, fast),
            "one": ([*base, "-machine", "q35", "-smp", "1", "-m", "256"], a.moves, fast),
            "held-back": ([*base, "-machine", "q35", "-smp", "2", "-m", "256"], 2, slow),
        }
        all, bad = {}, []

        def some(kind, name, args, n, limits):
            # One that fails says why, and the others are tried too.
            try:
                all.setdefault(kind, []).extend(one(name, args, a.out, n, limits))
            except (Exception, SystemExit) as why:
                print(f"FAIL {name}: {why!r}", flush=True)
                bad.append(name)
            finally:
                # Those that one that failed left would take the processors from the next one.
                for e in Engine.all:
                    e.end()
                Engine.all.clear()

        for name, (args, n, limits) in kinds.items():
            some(name, name, args, n, limits)
        both = {"ours": base, "qemu": ["qemu-system-x86_64", *base[1:]]}
        for turn in range(a.beside):
            for who in sorted(both, reverse=turn % 2 == 1):
                for kind, more, limits in (("4-of-512", ["-smp", "4", "-m", "512"], fast), ("2-held-back", ["-smp", "2", "-m", "256"], slow)):
                    # Each one starts the kernel in its way: here without a firmware, there with its own.
                    some(f"beside {kind} {who}", f"{who}-{kind}-{turn}", [*both[who], "-machine", "q35", *more], 4 if limits is fast else 1, limits)
    for name, figures in all.items():
        if not figures:
            continue
        print(name, {k: (min(f[k] for f in figures), statistics.median(f[k] for f in figures), max(f[k] for f in figures)) for k in figures[0]})
    with open(f"{a.out}/figures.json", "w") as f:
        json.dump(all, f, indent=1)
    if bad:
        sys.exit(f"{len(bad)} failed: {', '.join(bad)}")


main()
