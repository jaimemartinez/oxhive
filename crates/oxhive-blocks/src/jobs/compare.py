#!/usr/bin/env python3
"""The same works by the engines of this folder and by qemu-storage-daemon, by turns over copies of the same images, and then the images are compared.

compare.py PROGRAM FOLDER MIB ROUNDS [WORKERS...]
PROGRAM: the tests of this crate, compiled with --release. WORKERS: how many threads ours has, one after another; 4 if it is not said.

It prints for each work the seconds, those of processor and the peak of memory in MiB: the middle one, and the least and the most. "ended" is when the job
says so. "safe" is when what it copied is in the drive: ours says that it ended only then, so for it they are the same."""

import json
import os
import shutil
import socket
import statistics
import subprocess
import sys
import time

program, folder, mib, rounds = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
threads = sys.argv[5:] or ["4"]
os.makedirs(folder, exist_ok=True)


def run(*args):
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL)


def path(name):
    return os.path.join(folder, name)


def make():
    """A base full of data, and a disk over it with a quarter of its own in pieces, and zeros."""
    run("qemu-img", "create", "-f", "qcow2", path("base.0"), f"{mib}M")
    run("qemu-img", "create", "-f", "qcow2", "-b", "base.0", "-F", "qcow2", path("disk.0"), f"{mib}M")
    fill = [f"write -P {1 + n % 250} {n}M 1M" for n in range(mib * 3 // 4)]
    over = [f"write -P {1 + n % 249} {n * 256}k 64k" for n in range(mib * 4) if n % 4 != 3]
    over += [f"write -z {n}M 512k" for n in range(5, mib, 16)]
    for name, lines in ("base.0", fill), ("disk.0", over):
        subprocess.run(["qemu-io", "-f", "qcow2", path(name)], input="\n".join(lines), text=True, check=True, stdout=subprocess.DEVNULL)


def fresh(who):
    """New copies, already in the drive, so that nobody pays for them."""
    for name in "base", "disk":
        shutil.copyfile(path(name + ".0"), path(f"{name}.{who}"))
    run("qemu-img", "rebase", "-u", "-b", f"base.{who}", "-F", "qcow2", path(f"disk.{who}"))
    if os.path.exists(path(f"copy.{who}")):
        os.remove(path(f"copy.{who}"))
    run("qemu-img", "create", "-f", "qcow2", path(f"copy.{who}"), f"{mib}M")
    os.sync()


def ours(work, workers):
    other = {"commit": "base.ours", "stream": "", "backup": "copy.ours", "mirror": "copy.ours"}[work]
    files = path("disk.ours") + (" " + path(other) if other else "")
    out = subprocess.run([program, "--ignored", "--exact", "jobs::real::one_work", "--nocapture"], env={**os.environ, "JOBS_DO": work, "JOBS_FILES": files, "JOBS_WORKERS": workers},
                         text=True, capture_output=True)
    line = next((l for l in out.stdout.splitlines() if "OURS " in l), None)
    if line is None:
        sys.exit(f"ours failed: {out.stdout}{out.stderr}")
    seconds, cpu, peak = line[line.index("OURS "):].split()[1:]
    return float(seconds), float(seconds), float(cpu), int(peak) / 1024


class Daemon:
    def __init__(self, *nodes):
        self.sock = path("qmp")
        if os.path.exists(self.sock):
            os.remove(self.sock)
        args = ["qemu-storage-daemon"]
        for n in nodes:
            args += ["--blockdev", json.dumps(n)]
        args += ["--chardev", f"socket,id=c,path={self.sock},server=on,wait=off", "--monitor", "chardev=c"]
        self.process = subprocess.Popen(args)
        self.line = socket.socket(socket.AF_UNIX)
        for _ in range(500):
            try:
                self.line.connect(self.sock)
                break
            except OSError:
                time.sleep(0.01)
        self.file = self.line.makefile("rw")
        self.file.readline()
        self.say("qmp_capabilities")

    def say(self, command, **arguments):
        self.file.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.file.flush()
        while True:
            got = json.loads(self.file.readline())
            if "error" in got:
                sys.exit(f"{command}: {got}")
            if "return" in got:
                return
            self.early = getattr(self, "early", []) + [got]

    def wait(self, *names):
        while True:
            early = getattr(self, "early", [])
            got = early.pop(0) if early else json.loads(self.file.readline())
            if got.get("event") in names:
                if "error" in got["data"]:
                    sys.exit(str(got))
                return

    def used(self):
        with open(f"/proc/{self.process.pid}/stat") as f:
            t = f.read().rsplit(")", 1)[1].split()
        with open(f"/proc/{self.process.pid}/status") as f:
            peak = next(int(l.split()[1]) for l in f if l.startswith("VmHWM"))
        return (int(t[11]) + int(t[12])) / os.sysconf("SC_CLK_TCK"), peak / 1024


def node(name, file, **more):
    return {"driver": "qcow2", "node-name": name, "discard": "unmap", "file": {"driver": "file", "filename": path(file), "discard": "unmap"}, **more}


def theirs(work):
    base, disk = node("base", "base.theirs"), node("disk", "disk.theirs", backing="base")
    d = Daemon(base, disk, *([node("copy", "copy.theirs")] if work in ("backup", "mirror") else []))
    cpu = d.used()[0]
    start = time.monotonic()
    if work == "commit":
        d.say("block-commit", **{"job-id": "j", "device": "disk"})
        d.wait("BLOCK_JOB_READY")
        d.say("block-job-complete", device="j")
    elif work == "stream":
        d.say("block-stream", **{"job-id": "j", "device": "disk"})
    elif work == "backup":
        d.say("blockdev-backup", **{"job-id": "j", "device": "disk", "target": "copy", "sync": "full"})
    else:
        d.say("blockdev-mirror", **{"job-id": "j", "device": "disk", "target": "copy", "sync": "full"})
        d.wait("BLOCK_JOB_READY")
        d.say("block-job-cancel", device="j")
    d.wait("BLOCK_JOB_COMPLETED")
    ended = time.monotonic() - start
    cpu, peak = d.used()[0] - cpu, d.used()[1]
    d.say("quit")
    d.process.wait()
    for name in "base", "disk", "copy":
        fd = os.open(path(name + ".theirs"), os.O_RDONLY)
        os.fsync(fd)
        os.close(fd)
    return ended, time.monotonic() - start, cpu, peak


make()
print(f"{mib} MiB, {rounds} rounds, {os.cpu_count()} processors", flush=True)
for work in "commit", "stream", "backup", "mirror":
    turns = [f"ours {n}" for n in threads] + ["theirs"]
    seen = {name: [] for name in turns}
    result = {"commit": "base", "stream": "disk"}.get(work, "copy")
    for n in range(rounds):
        # Another begins each time, and nobody goes always after the same.
        order = turns[n % len(turns):] + turns[:n % len(turns)]
        for name in order if n // len(turns) % 2 == 0 else order[::-1]:
            who, _, workers = name.partition(" ")
            fresh(who)
            seen[name].append(ours(work, workers) if workers else theirs(work))
            image = path(f"{result}.{who}")
            run("qemu-img", "compare", "-f", "qcow2", "-F", "qcow2", image, path("disk.0"))
            run("qemu-img", "check", "-f", "qcow2", image)
    for who, all in seen.items():
        cells = [f"{name} {statistics.median(v):.2f} ({min(v):.2f} to {max(v):.2f})" for name, v in zip(("ended", "safe", "processor", "MiB"), zip(*all))]
        print(f"{work:7} {who:7}", "  ".join(cells), flush=True)
