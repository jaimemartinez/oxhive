#!/usr/bin/env python3
"""Interrupts disk copies of a guest that never stops writing, and counts how often QEMU crashes.

    interrupt-mirror.py MODE HOW [--qemu FILE] [--seconds N] [--work DIR]

MODE  background | blocking   (copy mode of the mirror once both sides are equal)
HOW   force      cancel by force
      soft       let it end, with both disks equal
      cut        the target dies, and then by force
      cutsoft    the target dies, and QEMU ends the copy by itself
      stopforce  the guest is stopped first, and then by force

Linux with KVM, and a few GiB free in --work (faster in memory: /dev/shm/x). glibc checks the heap,
so that damage is seen when it happens. "blocking force" crashes within minutes, with QEMU 8.2.2 and with 11.1.4.
"""
import argparse, json, os, random, re, shutil, signal, socket, subprocess, time

HOW = ("force", "soft", "cut", "cutsoft", "stopforce")
o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("mode", choices=("background", "blocking"))
o.add_argument("how", choices=HOW)
o.add_argument("--qemu", default="/usr/bin/qemu-system-x86_64")
o.add_argument("--seconds", type=float, default=300)
o.add_argument("--work", default="/dev/shm/interrupt-mirror")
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


class Late(Exception):
    pass


def late(*_):
    raise Late()


class Qemu:
    def __init__(self):
        with open("raw", "wb") as f:
            f.write(code.ljust(510, b"\0") + b"\x55\xaa")
            f.truncate(1 << 30)
        run("qemu-img", "convert", "-O", "qcow2", "-f", "raw", "raw", "d0")
        run("qemu-img", "create", "-q", "-f", "qcow2", "d1", "1G")
        for f in ("raw", "qmp"):
            if os.path.exists(f):
                os.unlink(f)
        self.p = subprocess.Popen(
            [o.qemu, "-machine", "q35", "-accel", "kvm", "-cpu", "max", "-m", "64", "-display", "none", "-nodefaults",
             "-qmp", "unix:qmp,server=on,wait=off",
             "-drive", "if=none,id=disk0,format=qcow2,discard=unmap,file=d0", "-device", "virtio-blk-pci,drive=disk0,bootindex=1",
             "-drive", "if=none,id=disk1,format=qcow2,discard=unmap,file=d1", "-device", "ide-hd,bus=ide.1,drive=disk1"],
            stdin=subprocess.DEVNULL, stderr=open("log", "wb"),
            env=dict(os.environ, LD_PRELOAD="libc_malloc_debug.so.0", MALLOC_CHECK_="3", MALLOC_PERTURB_="165"))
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


def cycle(q, nbd):
    for i in (0, 1):
        for f in (f"t{i}", f"n{i}"):
            if os.path.exists(f):
                os.unlink(f)
        run("qemu-img", "create", "-q", "-f", "qcow2", f"t{i}", "1G")
        nbd.append(subprocess.Popen(["qemu-nbd", "-t", "-k", f"{o.work}/n{i}", "-x", f"disk{i}", "-f", "qcow2", f"t{i}"], stderr=subprocess.DEVNULL))
    for i in (0, 1):
        # Until its server listens.
        while q("blockdev-add", may_fail=True, driver="nbd", node_name=f"moved{i}", server={"type": "unix", "path": f"n{i}"}, export=f"disk{i}") is None:
            time.sleep(.01)
        q("blockdev-mirror", job_id=f"mirror{i}", device=f"disk{i}", target=f"moved{i}", sync="full", auto_dismiss=False)
    while not all(j["status"] == "ready" or j.get("error") for j in q("query-jobs")):
        time.sleep(.01)
    if o.mode == "blocking":
        for i in (0, 1):
            q("block-job-change", id=f"mirror{i}", type="mirror", copy_mode="write-blocking")
    time.sleep(random.random() * .4)
    if o.how.startswith("cut"):
        for p in nbd:
            p.kill()
        time.sleep(random.random() * .02)
    if o.how == "stopforce":
        q("stop")
    while jobs := q("query-jobs"):
        for j in jobs:
            if j["status"] == "concluded":
                q("job-dismiss", may_fail=True, id=j["id"])
            elif o.how != "cutsoft":
                q("block-job-cancel", may_fail=True, device=j["id"], force=o.how != "soft")
        time.sleep(.01)
    for i in (0, 1):
        q("blockdev-del", node_name=f"moved{i}")
    if o.how == "stopforce":
        q("cont")


signal.signal(signal.SIGALRM, late)
q, n, crashes, stuck, end = Qemu(), 0, 0, 0, time.time() + o.seconds
try:
    while time.time() < end:
        n, nbd = n + 1, []
        signal.alarm(20)
        try:
            cycle(q, nbd)
            signal.alarm(0)
        except (Late, EOFError, OSError) as e:
            signal.alarm(0)
            if isinstance(e, Late):
                stuck += 1
                q.p.kill()
            else:
                crashes += 1
            status = q.p.wait()
            print(f"cycle {n}: {'stuck' if isinstance(e, Late) else f'crash {status}'}: {open('log').read()[-200:].strip()}", flush=True)
            q = Qemu()
        finally:
            for p in nbd:
                p.kill()
                p.wait()
finally:
    q.p.kill()
    q.p.wait()
    shutil.rmtree(o.work)
print(f"{o.mode} {o.how}: {crashes} crashes, {stuck} stuck, {n} cycles", flush=True)
