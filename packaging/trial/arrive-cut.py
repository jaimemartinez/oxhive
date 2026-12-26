#!/usr/bin/env python3
"""The power goes while the disk of a machine arrives from its backup, on a drive that loses what it was not told to keep.

    CI=true python3 packaging/trial/arrive-cut.py target/debug/oxhive-vm [ROUNDS] [--control]

After each cut Oxhive starts again on what the drive kept, and the disk goes on arriving. When it is called whole it has to be the same
as the one of the backup: a piece that the image believes to have, and that never reached the drive, would read as zeros for ever.
With --control only the control is done. The control is the same with images that do not wait for the data before they name it (`lazy_refcounts`, which Oxhive never asks for).
It is only printed: nothing has been missing there either, so this has not been seen to notice a loss. The machine is off: nothing else writes to its disk.
BROKE is not FAILED: the trial could not go on, because a drive was not let go of or could not be mounted, and it says nothing of Oxhive.
It needs QEMU, e2fsprogs, nbd-client, and the module nbd.
"""
import os, random, shutil, signal, subprocess, sys, threading, time
import failing, forgetful
from failing import ROOT, case, check, end, run, say, sudo, until
from server import Oxhive

BIN, ROUNDS = os.path.abspath(sys.argv[1]), int(next(filter(str.isdigit, sys.argv[2:]), 12))
MIB, AT, RAW, FIRST = 300, f"{ROOT}/forgetful", f"{ROOT}/forgetful.img", f"{ROOT}/first.img"


class Broke(Exception):
    """The trial, and not what it tries."""


def within(limit, *cmd):
    """What is wrong with it, or None. One that waits for a drive that is gone cannot even be killed, so it is left behind."""
    p = subprocess.Popen(["sudo", "-n", *cmd], text=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        said = p.communicate(timeout=limit)[0]
        return f"{' '.join(cmd)}: {p.returncode} {said.strip()[-600:]}" if p.returncode else None
    except subprocess.TimeoutExpired:
        return f"{' '.join(cmd)}: no answer in {limit} s"


def must(limit, *cmd):
    wrong = within(limit, *cmd)
    if wrong:
        raise Broke(wrong)


def unmount():
    began, wrong = time.time(), "not tried"
    while wrong and time.time() - began < 30:
        wrong = within(15, "umount", AT)
        if wrong:
            # A program that got its files open does not say in its command line where they are.
            within(15, "fuser", "-k", "-M", "-m", AT)
            time.sleep(0.5)
    if wrong:
        held = subprocess.run(["sudo", "-n", "fuser", "-v", "-M", "-m", AT], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30).stdout
        raise Broke(f"{wrong}. Held by: {held.strip()[-600:]}")


class Cuts(forgetful.Drive):
    """The power goes when it is told to keep something for the time number `at`, before it does."""
    flushes, at = 0, None

    def flush(self, *a):
        self.flushes += 1
        if self.at and self.flushes >= self.at:
            raise ConnectionError("the power goes")
        super().flush(*a)


def in_use(n):
    return os.path.exists(f"/sys/block/nbd{n}/pid")


turn = 0


def plug(seed):
    """In the next device each time: one that the system has not let go of yet is of no use."""
    global turn
    n = next((n % 16 for n in range(turn, turn + 16) if not in_use(n % 16)), None)
    if n is None:
        raise Broke("no device of NBD is free")
    turn = n + 1
    d = Cuts(RAW, 0.5, seed)
    d.gone, d.number, d.device = threading.Event(), n, f"/dev/nbd{n}"
    door = f"{ROOT}/door{n}"
    if os.path.exists(door):
        os.unlink(door)
    listening = forgetful.open_door(door)

    def attend():
        s, _ = listening.accept()
        try:
            forgetful.serve(s, d)
            for b in list(d.apart):
                d.keep(b)
            s.close()
        except OSError:
            d.power_cut()
            s.close()
            # The system goes on waiting for the answers that will not come, and with it all that has the drive open, until it is taken away.
            d.wrong = within(30, "nbd-client", "-d", d.device)
            d.gone.set()
        listening.close()

    d.wrong, d.thread = None, threading.Thread(target=attend, daemon=True)
    d.thread.start()
    must(30, "nbd-client", "-unix", door, d.device, "-b", "4096", "-C", "1")
    must(60, "mount", d.device, AT)
    return d


def unplug(d):
    if d.wrong:
        raise Broke(d.wrong)
    unmount()
    if not d.gone.is_set():
        must(30, "nbd-client", "-d", d.device)
    d.thread.join(60)
    began = time.time()
    while d.thread.is_alive() or in_use(d.number):
        if time.time() - began > 30:
            raise Broke(f"{d.device} is not free 30 s after it was taken away")
        time.sleep(0.05)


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
    # Confined, it may not run a program of this folder.
    return ["--qemu-dir", bin, "--confinement", "off"]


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
        except (SystemExit, ValueError):
            pass
        until("the power goes, or it is whole", lambda: d.gone.is_set() or whole(), 120)
        if not d.gone.is_set():
            d.at = None
            slay()
            unplug(d)
            return "it was whole before"
        slay()
        unplug(d)
        must(60, "mount", "-o", "loop", RAW, AT)
        o = Oxhive(BIN, 18190, f"{AT}/data", o0.secret, more)
        if o.call("GET", "/vms/104")[0] != 200:
            # The cut came before there was a machine: nothing was promised.
            o.p.terminate()
            o.p.wait(60)
            unmount()
            return "no machine yet"
    else:
        arrive(o)
    until("it is whole", whole, 180)
    count = d.flushes - began
    o.p.terminate()
    o.p.wait(60)
    r = subprocess.run(["qemu-img", "compare", "-f", "raw", "-F", "qcow2", f"{ROOT}/full.raw", f"{AT}/data/vms/104/disk-0.qcow2"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if at:
        unmount()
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
            while os.path.ismount(AT):
                unmount()
            # One that was not cut is still there.
            for i in filter(in_use, range(16)):
                must(30, "nbd-client", "-d", f"/dev/nbd{i}")
        say(f"       cut {n}: {ends[n]}")
    return ends


def cuts():
    try:
        cut_and_look()
    except Broke as e:
        say("BROKE ", e)
        failing.failures.append(f"BROKE, and it says nothing of Oxhive: {e}")


def cut_and_look():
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

    if "--control" not in sys.argv:
        ends = many("Oxhive", o, [])
        check("after some of the cuts the machine was there, half arrived", list(ends.values()).count("same") >= 5, ends)
        check("whatever is called whole is the same as in the backup", all(e in ("same", "no machine yet", "it was whole before") for e in ends.values()), ends)
    ends = many("the control", o, lazy())
    say("       the control: with images that do not wait for the data,", sum(e.startswith("DIFFERENT") for e in ends.values()), "of", len(ends), "cuts left something missing")


try:
    case(cuts)
finally:
    slay()
    within(30, "umount", "-l", AT)
    for i in filter(in_use, range(16)):
        within(30, "nbd-client", "-d", f"/dev/nbd{i}")
    if failing.failures:
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-5000:])
    end()
