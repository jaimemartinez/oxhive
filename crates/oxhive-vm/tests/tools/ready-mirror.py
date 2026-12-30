#!/usr/bin/env python3
"""How a copy of the disks of a guest that never stops writing comes to its end, with QEMU alone.

    ready-mirror.py [--qemu FILE] [--rounds N] [--patience SECONDS] [--delay MS]... [--work DIR]

Each round copies two disks over NBD in the background and says when QEMU calls both of them ready. If that does not happen in time,
half of the rounds stop the guest, and the others change to `write-blocking`, and each says how long it took from there. It also says how
many writes the guest does each second. With --delay everything that the two sides say takes that long to arrive, as in a network: each
one given is tried apart. Linux with KVM, and some GiB free in --work.
"""
import argparse, asyncio, json, multiprocessing, os, re, shutil, socket, subprocess, time

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("--qemu", default="/usr/bin/qemu-system-x86_64")
o.add_argument("--rounds", type=int, default=6)
o.add_argument("--patience", type=float, default=60)
o.add_argument("--delay", type=float, action="append")
o.add_argument("--work", default="/var/tmp/ready-mirror")
o = o.parse_args()

# The guest of the migration tests: a boot sector that writes a number to every sector, in order.
tests = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../src/manager/migrate/tests.rs")
code = re.search(r"const GUEST: \[u8; 96\] = \[(.*?)\];", re.sub(r"//.*", "", open(tests, encoding="utf-8").read()), re.S)[1]
code = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2})\b", code))
assert len(code) == 96

os.makedirs(o.work)  # only a new folder: it is deleted at the end
os.chdir(o.work)


def run(*a):
    subprocess.run(a, check=True, stdout=subprocess.DEVNULL)


class Qemu:
    def __init__(self):
        with open("raw", "wb") as f:
            f.write(code.ljust(510, b"\0") + b"\x55\xaa")
            f.truncate(1 << 30)
        run("qemu-img", "convert", "-O", "qcow2", "-f", "raw", "raw", "d0")
        run("qemu-img", "create", "-q", "-f", "qcow2", "d1", "1G")
        self.p = subprocess.Popen(
            [o.qemu, "-machine", "q35", "-accel", "kvm", "-cpu", "max", "-m", "64", "-display", "none", "-nodefaults",
             "-qmp", "unix:qmp,server=on,wait=off",
             "-drive", "if=none,id=disk0,format=qcow2,discard=unmap,file=d0", "-device", "virtio-blk-pci,drive=disk0,bootindex=1",
             "-drive", "if=none,id=disk1,format=qcow2,discard=unmap,file=d1", "-device", "ide-hd,bus=ide.1,drive=disk1"],
            stdin=subprocess.DEVNULL)
        self.s = socket.socket(socket.AF_UNIX)
        for _ in range(200):
            try:
                self.s.connect("qmp")
                break
            except OSError:
                time.sleep(.05)
        self.f = self.s.makefile("r")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, cmd, may_fail=False, **a):
        self.s.sendall(json.dumps({"execute": cmd, "arguments": {k.replace("_", "-"): v for k, v in a.items()}}).encode() + b"\n")
        while line := self.f.readline():
            v = json.loads(line)
            if "return" in v:
                return v["return"]
            if "error" in v:
                if may_fail:
                    return None
                raise RuntimeError(f"{cmd}: {v['error']}")
        raise EOFError(cmd)

    def writes(self, seconds):
        count = lambda: sum(d["stats"]["wr_operations"] for d in self("query-blockstats"))
        a, t = count(), time.monotonic()
        time.sleep(seconds)
        return round((count() - a) / (time.monotonic() - t))

    def ready(self, patience, seen=None):
        """How many seconds until both are ready, or None."""
        began = time.monotonic()
        while time.monotonic() - began < patience:
            jobs = self("query-jobs")
            if errors := [j["error"] for j in jobs if j.get("error")]:
                raise RuntimeError(errors)
            if all(j["status"] == "ready" for j in jobs):
                return time.monotonic() - began
            if seen is not None:
                seen.append(sum(j["total-progress"] - j["current-progress"] for j in jobs))
            time.sleep(.002)


def far(delay, here, there):
    """What arrives at `here` goes to `there` some ms later, and the other way round, in the same order."""
    async def carry(reader, writer):
        line = asyncio.Queue()

        async def give():
            while item := await line.get():
                at, data = item
                await asyncio.sleep(max(0, at - time.monotonic()))
                writer.write(data)
                await writer.drain()
            writer.close()
        out = asyncio.create_task(give())
        while data := await reader.read(1 << 20):
            line.put_nowait((time.monotonic() + delay / 1e3, data))
        line.put_nowait(None)
        await out

    async def one(reader, writer):
        r, w = await asyncio.open_unix_connection(there)
        await asyncio.gather(carry(reader, w), carry(r, writer), return_exceptions=True)

    async def serve():
        async with await asyncio.start_unix_server(one, here) as s:
            await s.serve_forever()
    asyncio.run(serve())


def round_(q, how, delay):
    nbd = []
    for i in (0, 1):
        run("qemu-img", "create", "-q", "-f", "qcow2", f"t{i}", "1G")
        nbd.append(subprocess.Popen(["qemu-nbd", "-t", "-k", f"{o.work}/n{i}", "-x", f"disk{i}", "-f", "qcow2", f"t{i}"], stderr=subprocess.DEVNULL))
        if delay:
            while not os.path.exists(f"n{i}"):
                time.sleep(.01)
            nbd.append(multiprocessing.Process(target=far, args=(delay, f"f{i}", f"n{i}")))
            nbd[-1].start()
    before = q.writes(3)
    for i in (0, 1):
        # Until its server listens.
        while q("blockdev-add", may_fail=True, driver="nbd", node_name=f"moved{i}", server={"type": "unix", "path": f"{'f' if delay else 'n'}{i}"}, export=f"disk{i}") is None:
            time.sleep(.01)
        q("blockdev-mirror", job_id=f"mirror{i}", device=f"disk{i}", target=f"moved{i}", sync="full", auto_dismiss=False)
    left = []
    took = q.ready(o.patience, left)
    said = f"ready by itself in {took:.1f} s" if took is not None else f"NOT READY in {o.patience:.0f} s, with {min(left[-200:])} to {max(left[-200:])} bytes left at the end"
    said += f"; writes each second: {before} before, {q.writes(3)} with the copy"
    if how == "stop":
        q("stop")
        after = q.ready(30)
        said += "; with the guest stopped: " + ("never ready" if after is None else f"ready in {after * 1e3:.0f} ms")
    else:
        for i in (0, 1):
            q("block-job-change", id=f"mirror{i}", type="mirror", copy_mode="write-blocking")
        after = q.ready(30)
        said += "; with write-blocking: " + ("never ready" if after is None else f"ready in {after * 1e3:.0f} ms") + f", {q.writes(3)} writes each second"
        q("stop")
        q.ready(30)
    while jobs := q("query-jobs"):
        for j in jobs:
            if j["status"] == "concluded":
                q("job-dismiss", may_fail=True, id=j["id"])
            else:
                q("block-job-cancel", may_fail=True, device=j["id"])
        time.sleep(.01)
    for i in (0, 1):
        q("blockdev-del", node_name=f"moved{i}")
    q("cont")
    for p in nbd:
        p.kill()
        p.wait() if isinstance(p, subprocess.Popen) else p.join()
    for i in (0, 1):
        for f in (f"t{i}", f"n{i}", f"f{i}"):
            if os.path.exists(f):
                os.unlink(f)
    return said, took is not None


q = Qemu()
try:
    print(subprocess.run([o.qemu, "--version"], capture_output=True, text=True).stdout.splitlines()[0], "| Linux", os.uname().release, flush=True)
    time.sleep(3)
    for delay in o.delay or [0]:
        good = 0
        for n in range(o.rounds):
            said, ok = round_(q, ("stop", "blocking")[n % 2], delay)
            good += ok
            print(f"{delay} ms, {n + 1}: {said}", flush=True)
        print(f"{delay} ms: {good} of {o.rounds} were ready by themselves", flush=True)
finally:
    q.p.kill()
    q.p.wait()
    shutil.rmtree(o.work)
