#!/usr/bin/env python3
"""The power goes while the disk of a machine arrives from its backup, on a drive that loses what it was not told to keep.

    CI=true python3 packaging/trial/arrive-cut.py target/debug/oxhive-vm [ROUNDS]

After each cut Oxhive starts again on what the drive kept, and the disk goes on arriving. When it is called whole it has to be the same
as the one of the backup: a piece that the image believes to have, and that never reached the drive, would read as zeros for ever.
The control is the same with images that do not wait for the data before they name it (`lazy_refcounts`, which Oxhive never asks for):
something has to be missing there, or this tries nothing. The machine is off: nothing else writes to its disk.
It needs QEMU, e2fsprogs, nbd-client, and the module nbd.
"""
import os, random, shutil, signal, subprocess, sys, threading, time
import failing, forgetful
from failing import ROOT, case, check, end, run, say, sudo, until
from server import Oxhive

BIN, ROUNDS = os.path.abspath(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 12
MIB, DEV, AT, RAW, FIRST = 300, "/dev/nbd0", f"{ROOT}/forgetful", f"{ROOT}/forgetful.img", f"{ROOT}/first.img"


class Cuts(forgetful.Drive):
    """The power goes when it is told to keep something for the time number `at`, before it does."""
    flushes, at = 0, None

    def flush(self, *a):
        self.flushes += 1
        if self.at and self.flushes >= self.at:
            raise ConnectionError("the power goes")
        super().flush(*a)

    def power_cut(self):
        super().power_cut()
        self.gone.set()


def plug(seed):
    d = Cuts(RAW, 0.5, seed)
    d.gone = threading.Event()
    door = f"{ROOT}/door"
    listening = forgetful.open_door(door)

    def attend():
        s, _ = listening.accept()
        try:
            forgetful.serve(s, d)
            for b in list(d.apart):
                d.keep(b)
        except OSError:
            d.power_cut()
        s.close()
        listening.close()

    d.thread = threading.Thread(target=attend, daemon=True)
    d.thread.start()
    sudo("nbd-client", "-unix", door, DEV, "-b", "4096", "-C", "1")
    sudo("mount", DEV, AT)
    return d


def unplug(d):
    until("it is unmounted", lambda: subprocess.run(["sudo", "-n", "umount", AT], stderr=subprocess.DEVNULL).returncode == 0, 60)
    subprocess.run(["sudo", "-n", "nbd-client", "-d", DEV], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    d.thread.join(60)
    until("the device is free", lambda: not os.path.exists("/sys/block/nbd0/pid"), 30)


def slay():
    """Oxhive and what it started, as when the power goes: all that has the folder of this trial in its command line."""
    for pid in subprocess.run(["pgrep", "-f", f"{AT}/data"], text=True, stdout=subprocess.PIPE).stdout.split():
        try:
            os.kill(int(pid), signal.SIGKILL)
        except ProcessLookupError:
            pass
    time.sleep(1)


def arrive(o):
    o.do("POST", f"/backups/{o.backup}/run", {"id": 104})
    o.do("POST", "/vms/104/power/stop")


def lazy():
    """The folder of QEMU, with a qemu-img that makes images which do not wait."""
    bin = f"{ROOT}/lazy/bin"
    os.makedirs(bin)
    os.symlink("/usr/share", f"{ROOT}/lazy/share")
    os.symlink(shutil.which("qemu-system-x86_64"), f"{bin}/qemu-system-x86_64")
    with open(f"{bin}/qemu-img", "w") as f:
        f.write(f'#!/bin/sh\n[ "$1" = create ] && {{ shift; set -- create -o lazy_refcounts=on "$@"; }}\nexec {shutil.which("qemu-img")} "$@"\n')
    os.chmod(f"{bin}/qemu-img", 0o755)
    return ["--qemu-dir", bin]


def round(o0, more, seed, at):
    """How it ends: the same, or what is different. With `at` None, how many times the drive was told to keep something."""
    shutil.copyfile(FIRST, RAW)
    d = plug(seed)
    o = Oxhive(BIN, 18190, f"{AT}/data", o0.secret, more)
    o.backup = o0.backup
    began = d.flushes

    def whole():
        s, v, _ = o.call("GET", "/vms/104")
        return s == 200 and v.get("arriving") is None

    if at:
        d.at = began + at
        try:
            arrive(o)
        except SystemExit:
            pass
        until("the power goes, or it is whole", lambda: d.gone.is_set() or whole(), 120)
        if not d.gone.is_set():
            slay()
            unplug(d)
            return "it was whole before"
        slay()
        unplug(d)
        sudo("mount", "-o", "loop", RAW, AT)
        o = Oxhive(BIN, 18190, f"{AT}/data", o0.secret, more)
        if o.call("GET", "/vms/104")[0] != 200:
            # The cut came before there was a machine: nothing was promised.
            o.p.terminate()
            o.p.wait(60)
            sudo("umount", AT)
            return "no machine yet"
    else:
        arrive(o)
    until("it is whole", whole, 180)
    count = d.flushes - began
    o.p.terminate()
    o.p.wait(60)
    r = subprocess.run(["qemu-img", "compare", "-f", "raw", "-F", "qcow2", f"{ROOT}/full.raw", f"{AT}/data/vms/104/disk-0.qcow2"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if at:
        sudo("umount", AT)
        return "same" if r.returncode == 0 else f"DIFFERENT: {r.stdout.strip()[-200:]}"
    check("without a cut it is the same", r.returncode == 0, r.stdout)
    unplug(d)
    return count


def many(name, o0, more):
    """What each round ended with."""
    count = round(o0, more, 1, None)
    say(f"       {name}: the drive is told {count} times to keep what it has")
    # The last ones are those of the disk that is about to be called whole.
    some = sorted(set(random.Random(7).sample(range(1, count + 1), min(count, ROUNDS))) | {n for n in range(count - 5, count + 1) if n > 0})
    ends = {}
    for n in some:
        try:
            ends[n] = round(o0, more, n, n)
        except SystemExit as e:
            ends[n] = f"it does not end: {e}"
            slay()
            subprocess.run(["sudo", "-n", "umount", "-l", AT])
            subprocess.run(["sudo", "-n", "nbd-client", "-d", DEV])
        say(f"       cut {n}: {ends[n]}")
    return ends


def cuts():
    sudo("modprobe", "nbd")
    with open(RAW, "wb") as f:
        f.truncate(4 << 30)
    run("mkfs.ext4", "-q", "-b", "4096", "-E", f"lazy_itable_init=0,lazy_journal_init=0,root_owner={os.getuid()}:{os.getgid()}", RAW)
    os.makedirs(AT)
    sudo("mount", "-o", "loop", RAW, AT)
    o = Oxhive(BIN, 18190, f"{AT}/data")
    o.prepare(MIB)
    o.p.terminate()
    o.p.wait(60)
    sudo("umount", AT)
    os.rename(RAW, FIRST)

    ends = many("Oxhive", o, [])
    check("after some of the cuts the machine was there, half arrived", list(ends.values()).count("same") >= 5, ends)
    check("whatever is called whole is the same as in the backup", all(e in ("same", "no machine yet", "it was whole before") for e in ends.values()), ends)
    ends = many("the control", o, lazy())
    check("the control: with images that do not wait for the data, something is missing", any(e.startswith("DIFFERENT") for e in ends.values()), ends)


try:
    case(cuts)
finally:
    slay()
    subprocess.run(["sudo", "-n", "umount", "-l", AT], stderr=subprocess.DEVNULL)
    subprocess.run(["sudo", "-n", "nbd-client", "-d", DEV], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if failing.failures:
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-5000:])
    end()
