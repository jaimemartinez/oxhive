#!/usr/bin/env python3
"""What it costs to check a backup of a few GiB, and what whoever else uses that drive notices meanwhile, with three programs: one that reads
what the system remembers, as before; one that reads from the drive; and that of now, which also rests as long as it reads while a machine runs.

    python3 packaging/trial/check-cost.py --patch memory|drive     changes the source, to build the first two
    CI=true python3 packaging/trial/check-cost.py GIB memory=PROGRAM drive=PROGRAM now=PROGRAM

It needs qemu-system-x86, qemu-utils, and disk for five times those GiB. What each one really read from the drive is what the kernel counted.
"""
import mmap, os, random, sys, threading, time

PATCHES = {
    "refresh": ("crates/oxhive-backup/src/place.rs", "    let _ = File::open(at).map(|f| rustix::fs::fadvise(&f, 0, None, rustix::fs::Advice::DontNeed));\n", "    let _ = at;\n"),
    "rest": ("crates/oxhive-vm/src/manager/mend.rs", "        if runs {\n            std::thread::sleep(", "        if runs && took.is_zero() {\n            std::thread::sleep("),
}
if sys.argv[1] == "--patch":
    for name in {"memory": ["refresh", "rest"], "drive": ["rest"]}[sys.argv[2]]:
        file, old, new = PATCHES[name]
        with open(file, encoding="utf-8") as f:
            text = f.read()
        if text.count(old) != 1:
            sys.exit(f"{file} is not as it was when this was written: {name}")
        with open(file, "w", encoding="utf-8") as f:
            f.write(text.replace(old, new))
    sys.exit()

import traceback
from failing import ROOT, check, end, failures, run, say, sudo, until
from server import Oxhive

GIB, PROGRAMS = int(sys.argv[1]), dict(a.split("=", 1) for a in sys.argv[2:])
OTHER = f"{ROOT}/other"


class Neighbour:
    """Reads 4 KiB at a time, here and there and from the drive, as the disk of a machine does, and notes how long each one takes."""

    def __enter__(self):
        self.took, self.over = [], False
        self.t = threading.Thread(target=self.work)
        self.t.start()
        return self

    def work(self):
        f, buf = os.open(OTHER, os.O_RDONLY | os.O_DIRECT), mmap.mmap(-1, 4096)
        while not self.over:
            at, began = random.randrange(1 << 18) * 4096, time.perf_counter()
            os.preadv(f, [buf], at)
            self.took.append((time.perf_counter() - began) * 1000)
        os.close(f)

    def __exit__(self, *_):
        self.over = True
        self.t.join()

    def slow(self):
        """What 99 of 100 are within. The worst one goes up and down by itself, also with nothing else."""
        t = sorted(self.took)
        return t[len(t) * 99 // 100]

    def said(self):
        t = sorted(self.took)
        return f"half within {t[len(t) // 2]:.2f} ms, 99 of 100 within {t[len(t) * 99 // 100]:.2f}, the worst {t[-1]:.1f}"


def came(o):
    """Bytes that the server had from the drive."""
    return int(next(l for l in sudo("cat", f"/proc/{o.p.pid}/io").splitlines() if l.startswith("read_bytes")).split()[1])


def one(o, name):
    for d, _, files in os.walk(f"{ROOT}/backups/chunks"):
        for f in files:
            with open(f"{d}/{f}", "rb") as x:
                while x.read(1 << 20):
                    pass
    before, began = came(o), time.time()
    with Neighbour() as n:
        o.do("POST", f"/backups/{o.backup}/verify", {})
    took, read = time.time() - began, came(o) - before
    say(f"{name}: {GIB} GiB in {took:.1f} s, {GIB * 1024 / took:.0f} MiB/s; from the drive {read >> 20} MiB. The neighbour: {n.said()}")
    return took, read, n.slow()


running = []
try:
    with open(OTHER, "wb") as f:
        for _ in range(1024):
            f.write(os.urandom(1 << 20))
        os.fsync(f.fileno())
    o = Oxhive(os.path.abspath(PROGRAMS["now"]), 8944)
    running.append(o)
    o.prepare(GIB * 1024)
    os.remove(f"{ROOT}/full.raw")
    run("sync")
    with Neighbour() as n:
        time.sleep(15)
    say(f"with nothing else, the neighbour: {n.said()}")
    alone = n.slow()
    seen = {}
    for name, program in PROGRAMS.items():
        o.stop()
        o.bin = os.path.abspath(program)
        o.start()
        # It goes on while the server is changed, and the new one takes a moment to ask it how it is.
        if o.vm(100)["status"] == "stopped":
            o.do("POST", "/vms/100/power/start")
        until("the machine runs", lambda: o.vm(100)["status"] == "running")
        seen[name] = [one(o, f"{name}, {n + 1}") for n in range(3)]
    size = GIB << 30
    check("the one of before had it from memory", max(r for _, r, _ in seen["memory"]) < size // 10, seen)
    check("the other two had all of it from the drive", min(r for n in ("drive", "now") for _, r, _ in seen[n]) >= size * 99 // 100, seen)
    # The one in the middle: the drive of a rented computer is of others too, and one time in three it may be much faster or slower.
    usual = {n: sorted(t for t, _, _ in all)[1] for n, all in seen.items()}
    # How much longer the neighbour waits because of it. It reads half of the time, so it is about half; how long it takes says little, because
    # a rented drive may have a limit, and what it rests is then given back.
    more = {n: sorted(w for _, _, w in all)[1] - alone for n, all in seen.items()}
    say("the neighbour waits longer, in ms:", {n: round(w, 2) for n, w in more.items()})
    check("while a machine runs it rests", usual["now"] > usual["drive"], usual)
    check("and the neighbour notices it", more["now"] < more["drive"] * 0.75, (alone, more))
    o.do("POST", "/vms/100/power/stop")
    took, _, _ = one(o, "now, with all the machines off")
    check("and with all of them off it does not", took < usual["now"], (took, usual))
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for x in reversed(running):
    x.stop()
if failures:
    print(f"==== oxhive.log\n{run('tail', '-n', '80', f'{ROOT}/oxhive.log')}")
end()
