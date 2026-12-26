#!/usr/bin/env python3
"""A full copy of a machine to a drive that gives errors for a while: it is refused, or it is the same on the drive. The same with a disk
made from a template that is moved there, with the errors just when the new path to that template is written, and with all else that
qemu-img changes in a disk: a new one, one that grows, one that grows after it was imported, a snapshot, and the
mark of one that arrives from its backup. There the drive begins to fail at each of the times that qemu-img waits for it, one after the
other: it hears most of them by itself, but not the last one.

    CI=true python3 packaging/trial/copy-drive.py target/debug/oxhive-vm [--before] [--short]

It needs QEMU, e2fsprogs, dmsetup and a C compiler. With --before what it finds is only printed, except with --proved, which demands the fault. With --short it is done once.
With --proved there are only the full copies and the disks made from a template that are moved.
"""
import json, os, shutil, signal, subprocess, sys, threading, time
from failing import ROOT, Drive, case, check, end, forget, run, say, until
from server import Oxhive

BIN, BEFORE = os.path.abspath(sys.argv[1]), "--before" in sys.argv
# Less than 512 MiB, what one table of the image covers: to begin another one QEMU waits for the drive, and then it notices by itself.
MIB = 400


def copied(at):
    return [os.path.join(d, f) for d, _, files in os.walk(at) for f in files if f.endswith(".qcow2")]


def bytes_in(path):
    try:
        return os.stat(path).st_blocks * 512
    except OSError:
        return 0


def spoiled(o, name, first=lambda: None):
    """A location in a drive where all that is free, and the disks that `first` left there, gives errors when it is told to."""
    # With room for the whole size of any disk, which is what Oxhive asks for, and the reserve.
    d = Drive(name, 8192)
    os.makedirs(f"{d.at}/place")
    o.do("POST", "/storage", {"name": name, "path": f"{d.at}/place"})
    first()
    run("sync")
    o.stop()
    until("it can be unmounted", lambda: subprocess.run(["sudo", "-n", "umount", d.at], stderr=subprocess.DEVNULL).returncode == 0, 20)
    d.mount()
    d.spoil(*copied(d.at))
    o.start()
    return d


def kept(d):
    """Whether the only disk that there would be after a power cut is the same."""
    at = d.cut()
    left = copied(at)
    r = subprocess.run(["qemu-img", "compare", "-f", "raw", "-F", "qcow2", f"{ROOT}/full.raw", left[0]], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) if left else None
    say("       on the drive:", r.stdout.strip()[-300:] if r else "nothing")
    forget(at)
    return r is not None and r.returncode == 0


def errors(o, turn):
    d = spoiled(o, f"copy{turn}")
    id, said = 200 + turn, []

    def copy():
        try:
            o.do("POST", "/vms/100/clone", {"name": f"copy{turn}", "id": id, "locations": [f"copy{turn}"]})
            said.append("done")
        except SystemExit as e:
            said.append(str(e))

    t = threading.Thread(target=copy)
    t.start()
    until("the copy grows", lambda: said or sum(map(bytes_in, copied(d.at))) > 32 << 20, 60)
    # It stands still meanwhile, so that the drive is well again before the copy ends.
    who = [int(p) for p in subprocess.run(["pgrep", "-f", f"convert.*{d.at}/"], text=True, stdout=subprocess.PIPE).stdout.split()]
    for p in who:
        os.kill(p, signal.SIGSTOP)
    d.turn("bad")
    # What is in memory goes to the drive now, and it does not take it.
    subprocess.run(["sync", "-f", d.at], stderr=subprocess.DEVNULL)
    d.turn("good")
    for p in who:
        os.kill(p, signal.SIGCONT)
    say(f"       turn {turn}: the errors came with {'the copy halfway' if who and not said else 'the copy already done'}")
    t.join(300)
    say(f"       turn {turn}: {said[0][-300:]}")
    return kept(d) if said[0] == "done" else None


# In the place of qemu-img, for what `stand` names: it stands still when it is going to wait for the drive for the time number `at`, or
# before anything if that is 0, and once it ended.
STAND_IN = """#!/bin/sh
read verb at 2>/dev/null <{root}/stand
if [ "$1" != "$verb" ]; then exec {img} "$@"; fi
if [ "$at" = 0 ]; then : >{root}/begins; while [ -e {root}/begins ]; do sleep 0.05; done; fi
AT=$at LD_PRELOAD={root}/tools/at.so {img} "$@"; how=$?
: >{root}/ended; while [ -e {root}/ended ]; do sleep 0.05; done
exit $how
"""
AT = """
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
static int times;
static void stand(void) {
    char *at = getenv("AT");
    if (!at || __sync_add_and_fetch(&times, 1) != atoi(at)) return;
    close(open("ROOT/begins", O_CREAT | O_WRONLY, 0600));
    while (!access("ROOT/begins", F_OK)) usleep(20000);
}
int fdatasync(int fd) { stand(); return ((int (*)(int))dlsym(RTLD_NEXT, "fdatasync"))(fd); }
int fsync(int fd) { stand(); return ((int (*)(int))dlsym(RTLD_NEXT, "fsync"))(fd); }
"""


def errors_in(o, d, verb, path, body, at=0):
    """The drive gives errors from that moment of qemu-img until it ends. None if it is refused, and "past" if it does not wait so often."""
    said = []

    def ask():
        try:
            o.do("POST", path, body)
            said.append("done")
        except SystemExit as e:
            said.append(str(e))

    with open(f"{ROOT}/stand", "w") as f:
        f.write(f"{verb} {at}\n")
    t = threading.Thread(target=ask)
    t.start()
    until(f"qemu-img is going to {verb}", lambda: said or any(os.path.exists(f"{ROOT}/{f}") for f in ("begins", "ended")), 60)
    if os.path.exists(f"{ROOT}/ended"):
        os.remove(f"{ROOT}/stand")
        os.remove(f"{ROOT}/ended")
        t.join(300)
        return "past"
    if said:
        raise SystemExit(f"it ended before: {said[0]}")
    # Only the first time: what is undone afterwards does not wait.
    os.remove(f"{ROOT}/stand")
    # What is read is in memory already: only what is written gives errors.
    for f in copied(d.at):
        with open(f, "rb") as whole:
            whole.read()
    d.turn("bad")
    os.remove(f"{ROOT}/begins")
    until("qemu-img ended", lambda: os.path.exists(f"{ROOT}/ended"), 60)
    d.turn("good")
    os.remove(f"{ROOT}/ended")
    t.join(300)
    say(f"       {d.name.split('-')[-1]}: {said[0][-300:]}")
    return said[0] == "done" or None


def path_errors(o, turn):
    d = spoiled(o, f"path{turn}")
    id = 300 + turn
    o.do("POST", "/vms/100/clone", {"name": f"linked{turn}", "id": id, "linked": True})
    return errors_in(o, d, "rebase", f"/vms/{id}/disks/0/move", {"location": f"path{turn}"}) and kept(d)


def seen(d, good):
    """Whether what was asked for would be there after a power cut."""
    at = d.cut()
    images = [json.loads(r.stdout) for r in (subprocess.run(["qemu-img", "info", "-f", "qcow2", "--output=json", f], text=True, stdout=subprocess.PIPE) for f in copied(at)) if not r.returncode]
    forget(at)
    there = good(images)
    say("       on the drive:", "it is there" if there else f"it is not there: {json.dumps(images)[:300]}")
    return there


def changes(o):
    marked = lambda l: any("arriving-from-backup" in v.get("backing-filename", "") for v in l)
    grown = lambda gib: lambda l: any(v["virtual-size"] == gib << 30 for v in l)
    ends, id = {}, 400
    for name, verb, path, body, good in [
        ("new", "create", "disks", {"size_gib": 1}, lambda l: len(l) == 2),
        ("grown", "resize", "disks/0/resize", {"size_gib": 5}, grown(5)),
        ("snapshot", "snapshot", "snapshots", {"name": "one"}, lambda l: any(v.get("snapshots") for v in l)),
        ("imported", "resize", None, {"name": "imported", "memory_mib": 128, "cores": 1}, grown(1)),
        ("mark", "rebase", None, {}, marked),
    ]:
        ends[name] = []
        for at in range(1, 16):
            id, place = id + 1, f"{name}{at}"
            if path:
                d = spoiled(o, place, lambda: o.do("POST", "/vms/100/clone", {"name": place, "id": id, "locations": [place]}))
                where, what = f"/vms/{id}/{path}", body | ({"location": place} if name == "new" else {})
            else:
                d = spoiled(o, place)
                where, what = "/imports/full.raw" if name == "imported" else f"/backups/{o.backup}/run", body | {"id": id, "locations": [place]}
            if name == "imported" and at == 1 or name == "imported" and ends[name][-1] is not None:
                # It goes away once it is a machine.
                with open(f"{ROOT}/full.raw", "rb") as f:
                    o.do("PUT", "/imports/full.raw", f)
            end = errors_in(o, d, verb, where, what, at)
            if end == "past":
                break
            # One that arrived is whole without its mark too.
            ends[name].append(end and (seen(d, good) or name == "mark" and kept(d)))
    say(f"       {ends}")
    for name, all in ends.items():
        if BEFORE:
            say(f"       the program from before, {name}: {all.count(False)} of {len(all)} times it was called done and was missing on the drive")
        else:
            check(f"{name}: it is never called done and missing on the drive", False not in all, all)
            check(f"{name}: it was refused some time, or this tries nothing", None in all, all)


def stand_in(o):
    tools = f"{ROOT}/tools"
    os.makedirs(tools)
    os.symlink(shutil.which("qemu-system-x86_64"), f"{tools}/qemu-system-x86_64")
    with open(f"{tools}/qemu-img", "w") as f:
        f.write(STAND_IN.format(root=ROOT, img=shutil.which("qemu-img")))
    os.chmod(f"{tools}/qemu-img", 0o755)
    with open(f"{tools}/at.c", "w") as f:
        f.write(AT.replace("ROOT", ROOT))
    run("cc", "-shared", "-fPIC", "-O1", "-o", f"{tools}/at.so", f"{tools}/at.c", "-ldl")
    o.stop()
    # Confined, it could not run what is in a temporary folder.
    o.more = ("--qemu-dir", tools, "--confinement", "off")
    o.start()


def paths(o):
    o.do("PUT", "/vms/100/template", {"active": True})
    judge([path_errors(o, turn) for turn in range(1 if "--short" in sys.argv else 3)], "move")


def copies(o):
    judge([errors(o, turn) for turn in range(1 if "--short" in sys.argv else 3)], "copy")


def judge(ends, what):
    if BEFORE:
        say(f"       the program from before: {ends.count(False)} of {len(ends)} times a {what} called done was not the same on the drive")
        if "--proved" in sys.argv:
            check(f"the program from before does call done a {what} that is not, or this tries nothing", False in ends, ends)
        return
    check(f"no {what} that is called done is different on the drive", False not in ends, ends)
    check(f"some {what} was refused, or this tries nothing", None in ends, ends)


o = None
try:
    o = Oxhive(BIN, 18190)
    o.prepare(MIB)
    case(copies, o)
    stand_in(o)
    if "--proved" not in sys.argv:
        case(changes, o)
    case(paths, o)
except SystemExit as e:
    check("the trial, to the end", False, e)
finally:
    if o:
        o.p.terminate()
        o.p.wait(60)
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-4000:])
    end()
