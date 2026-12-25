#!/usr/bin/env python3
"""Begins and ends a mirror while another one copies what the guest writes, and counts how often QEMU hangs.

    hang-mirror.py HOW [--qemu FILE] [--turns N] [--work DIR]

HOW   start       one mirror after the other
      paused      both created paused, and then let go
      cancel      created paused, and both cancelled by force while they copy
      stopcancel  the same, with the guest stopped first
      lost        both go over NBD, and the two connections close at once while they copy
      lostpause   the same, but an error pauses the copy; then it is undone as in stopcancel

Linux with KVM. QEMU 8.2.0 to 8.2.2 hang within a few turns with "start" and "cancel", and the guest with them.
See docs/MIGRATION.md.
"""
import argparse, json, os, random, re, shutil, socket, subprocess, time

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("how", choices=("start", "paused", "cancel", "stopcancel", "lost", "lostpause"))
o.add_argument("--qemu", default="/usr/bin/qemu-system-x86_64")
o.add_argument("--turns", type=int, default=20)
o.add_argument("--work", default="/dev/shm/hang-mirror")
o = o.parse_args()

# The guest of the migration tests: a boot sector that writes a number to every sector, in order.
tests = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../src/manager/migrate/tests.rs")
code = re.search(r"const GUEST: \[u8; 96\] = \[(.*?)\];", re.sub(r"//.*", "", open(tests, encoding="utf-8").read()), re.S)[1]
code = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2})\b", code))
assert len(code) == 96

SIZE, MANY = 64 << 20, 512 << 20
os.makedirs(o.work)  # only a new folder: it is deleted at the end
os.chdir(o.work)


def connect(path, p):
    while not os.path.exists(path):
        assert p.poll() is None, "QEMU does not start"
        time.sleep(0.05)
    time.sleep(0.1)


class Qemu:
    def __init__(self, target=False):
        """The one with the guest, or the other side of the copy."""
        q = "other" if target else "q"
        if os.path.exists(q):
            os.remove(q)
        if target:
            self.p = subprocess.Popen([o.qemu, "-machine", "none", "-display", "none", "-nodefaults", "-qmp", f"unix:{q},server,nowait"])
        else:
            self.guest()
        connect(q, self.p)
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(q)
        self.s.settimeout(5)
        self.f = self.s.makefile("rb")
        self.f.readline()
        self("qmp_capabilities")

    def guest(self):
        with open("disk", "wb") as f:
            f.write((code.ljust(510, b"\0") + b"\x55\xaa").ljust(SIZE, b"\0"))
        disk = json.dumps({"driver": "file", "filename": "disk", "node-name": "s0"})
        self.p = subprocess.Popen([o.qemu, "-machine", "q35,accel=kvm", "-m", "64", "-display", "none", "-nodefaults", "-blockdev", disk,
                                   "-device", "virtio-blk-pci,drive=s0", "-qmp", "unix:q,server,nowait"])

    def __call__(self, cmd, refused=False, **args):
        a = {k.replace("_", "-"): v for k, v in args.items()}
        self.s.sendall(json.dumps({"execute": cmd, "arguments": a}).encode() + b"\n")
        while True:
            r = json.loads(self.f.readline())
            assert refused or "error" not in r, r
            if "return" in r or "error" in r:
                return r.get("return")


def written():
    with open("disk", "rb") as f:
        f.seek(2048 * 512)
        b = f.read()
    return next((n for n in range(1, len(b) // 512) if b[n * 512:n * 512 + 4] == b"\0\0\0\0"), 0)


def turn(q, other):
    if other:
        # Enough for both to be halfway when the other side goes away.
        if not os.path.exists("full"):
            with open("full", "wb") as f:
                f.write(b"\7" * MANY)
        q("blockdev-add", driver="file", node_name="s1", filename="full", read_only=True)
        if os.path.exists("nbd"):
            os.remove("nbd")
        other("nbd-server-start", addr={"type": "unix", "data": {"path": "nbd"}})
        for i in (0, 1):
            other("blockdev-add", driver="null-co", node_name=f"t{i}", size=(SIZE, MANY)[i], latency_ns=50_000_000)
            other("block-export-add", type="nbd", id=f"e{i}", node_name=f"t{i}", name=f"t{i}", writable=True)
            q("blockdev-add", driver="nbd", node_name=f"t{i}", server={"type": "unix", "path": "nbd"}, export=f"t{i}")
    else:
        q("blockdev-add", driver="null-co", node_name="t0", size=SIZE, latency_ns=50_000_000)
        for n in ("s1", "t1"):
            q("blockdev-add", driver="null-co", node_name=n, size=SIZE)
    apart = o.how != "start"
    on = "stop" if o.how == "lostpause" else "report"
    for i in (0, 1):
        q("blockdev-mirror", job_id=f"m{i}", device=f"s{i}", target=f"t{i}", sync="full", speed=1 if apart else 0,
          on_source_error=on, on_target_error=on)
        if apart:
            q("block-job-pause", device=f"m{i}")
        time.sleep(0.3)
    if apart:
        for i in (0, 1):
            q("block-job-set-speed", device=f"m{i}", speed=0)
            q("block-job-resume", device=f"m{i}")
        time.sleep(random.uniform(0.2, 0.8) if other else 1)
    if other:
        other.p.kill()
        other.p.wait()
        time.sleep(1)
        q("query-status")
        seen.append(sorted(f"{j['status']}, {j['io-status']}" for j in q("query-block-jobs")))
    undo = o.how in ("stopcancel", "lostpause")
    if undo:
        q("stop")
    if o.how == "lostpause":
        for i in (0, 1):
            q("block-job-resume", refused=True, device=f"m{i}")
    if undo or o.how == "cancel":
        for i in (1, 0):
            q("block-job-cancel", device=f"m{i}", force=True)
        while q("query-block-jobs"):
            time.sleep(0.005)
    if undo:
        q("cont")
    time.sleep(0.3)
    q("query-status")


hung, seen = 0, []
try:
    for n in range(o.turns):
        q = Qemu()
        other = Qemu(target=True) if o.how.startswith("lost") else None
        try:
            while written() < 50:
                time.sleep(0.1)
            try:
                turn(q, other)
            except socket.timeout:
                hung += 1
                before = written()
                time.sleep(2)
                print(f"turn {n}: hung; the guest wrote {written() - before} sectors in 2 s", flush=True)
        finally:
            for x in filter(None, (q, other)):
                x.p.kill()
                x.p.wait()
finally:
    os.chdir("/")
    shutil.rmtree(o.work)
print(f"{o.how}: hung {hung} of {o.turns}")
for state in sorted({str(s) for s in seen}):
    print(f"  copies once the other side was gone: {state} ({sum(str(s) == state for s in seen)} times)")
