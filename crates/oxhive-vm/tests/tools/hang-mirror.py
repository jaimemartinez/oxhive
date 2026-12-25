#!/usr/bin/env python3
"""Begins and ends a mirror while another one copies what the guest writes, and counts how often QEMU hangs.

    hang-mirror.py HOW [--qemu FILE] [--turns N] [--work DIR]

HOW   start       one mirror after the other
      paused      both created paused, and then let go
      cancel      created paused, and both cancelled by force while they copy
      stopcancel  the same, with the guest stopped first

Linux with KVM. QEMU 8.2.0 to 8.2.2 hang within a few turns with "start" and "cancel", and the guest with them.
See docs/MIGRATION.md.
"""
import argparse, json, os, re, shutil, socket, subprocess, time

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("how", choices=("start", "paused", "cancel", "stopcancel"))
o.add_argument("--qemu", default="/usr/bin/qemu-system-x86_64")
o.add_argument("--turns", type=int, default=20)
o.add_argument("--work", default="/dev/shm/hang-mirror")
o = o.parse_args()

# The guest of the migration tests: a boot sector that writes a number to every sector, in order.
tests = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../src/manager/migrate/tests.rs")
code = re.search(r"const GUEST: \[u8; 96\] = \[(.*?)\];", re.sub(r"//.*", "", open(tests, encoding="utf-8").read()), re.S)[1]
code = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2})\b", code))
assert len(code) == 96

SIZE = 64 << 20
os.makedirs(o.work)  # only a new folder: it is deleted at the end
os.chdir(o.work)


class Qemu:
    def __init__(self):
        if os.path.exists("q"):
            os.remove("q")
        with open("disk", "wb") as f:
            f.write((code.ljust(510, b"\0") + b"\x55\xaa").ljust(SIZE, b"\0"))
        disk = json.dumps({"driver": "file", "filename": "disk", "node-name": "s0"})
        self.p = subprocess.Popen([o.qemu, "-machine", "q35,accel=kvm", "-m", "64", "-display", "none", "-nodefaults", "-blockdev", disk,
                                   "-device", "virtio-blk-pci,drive=s0", "-qmp", "unix:q,server,nowait"])
        while not os.path.exists("q"):
            assert self.p.poll() is None, "QEMU does not start"
            time.sleep(0.05)
        time.sleep(0.1)
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect("q")
        self.s.settimeout(5)
        self.f = self.s.makefile("rb")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, cmd, **args):
        a = {k.replace("_", "-"): v for k, v in args.items()}
        self.s.sendall(json.dumps({"execute": cmd, "arguments": a}).encode() + b"\n")
        while True:
            r = json.loads(self.f.readline())
            assert "error" not in r, r
            if "return" in r:
                return r["return"]


def written():
    with open("disk", "rb") as f:
        f.seek(2048 * 512)
        b = f.read()
    return next((n for n in range(1, len(b) // 512) if b[n * 512:n * 512 + 4] == b"\0\0\0\0"), 0)


def turn(q):
    slow = {"node_name": "t0", "size": SIZE, "latency_ns": 50_000_000}
    q("blockdev-add", driver="null-co", **slow)
    for n in ("s1", "t1"):
        q("blockdev-add", driver="null-co", node_name=n, size=SIZE)
    apart = o.how != "start"
    for i in (0, 1):
        q("blockdev-mirror", job_id=f"m{i}", device=f"s{i}", target=f"t{i}", sync="full", speed=1 if apart else 0)
        if apart:
            q("block-job-pause", device=f"m{i}")
        time.sleep(0.3)
    if apart:
        for i in (0, 1):
            q("block-job-set-speed", device=f"m{i}", speed=0)
            q("block-job-resume", device=f"m{i}")
        time.sleep(1)
    if o.how == "stopcancel":
        q("stop")
    if "cancel" in o.how:
        for i in (1, 0):
            q("block-job-cancel", device=f"m{i}", force=True)
        while q("query-block-jobs"):
            time.sleep(0.005)
    if o.how == "stopcancel":
        q("cont")
    time.sleep(0.3)
    q("query-status")


hung = 0
try:
    for n in range(o.turns):
        q = Qemu()
        try:
            while written() < 50:
                time.sleep(0.1)
            try:
                turn(q)
            except socket.timeout:
                hung += 1
                before = written()
                time.sleep(2)
                print(f"turn {n}: hung; the guest wrote {written() - before} sectors in 2 s", flush=True)
        finally:
            q.p.kill()
            q.p.wait()
finally:
    os.chdir("/")
    shutil.rmtree(o.work)
print(f"{o.how}: hung {hung} of {o.turns}")
