#!/usr/bin/env python3
"""A full copy of a machine to a drive that gives errors for a while: it is refused, or it is the same on the drive. The same with a disk
made from a template that is moved there, with the errors just when the new path to that template is written, and with all else that
qemu-img changes in a disk: a new one, one that grows, one that grows after it was imported, a snapshot, and the
mark of one that arrives from its backup.

    CI=true python3 packaging/trial/copy-drive.py target/debug/oxhive-vm [--before] [--short]

It needs QEMU, e2fsprogs and dmsetup. With --before what it finds is only printed. With --short it is done once.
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


# In the place of qemu-img: it stands still before it writes the path, and once it ended.
STAND_IN = """#!/bin/sh
if [ "$1" != "$(cat {root}/stand 2>/dev/null)" ]; then exec {img} "$@"; fi
: >{root}/begins; while [ -e {root}/begins ]; do sleep 0.05; done
{img} "$@"; how=$?
: >{root}/ended; while [ -e {root}/ended ]; do sleep 0.05; done
exit $how
"""


def errors_in(o, d, verb, method, path, body):
    """The drive gives errors while qemu-img does that, and only then. None if it is refused."""
    said = []

    def ask():
        try:
            o.do(method, path, body)
            said.append("done")
        except SystemExit as e:
            said.append(str(e))

    with open(f"{ROOT}/stand", "w") as f:
        f.write(verb)
    t = threading.Thread(target=ask)
    t.start()
    until(f"qemu-img is going to {verb}", lambda: said or os.path.exists(f"{ROOT}/begins"), 60)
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
    return errors_in(o, d, "rebase", "POST", f"/vms/{id}/disks/0/move", {"location": f"path{turn}"}) and kept(d)


def seen(d, good):
    """Whether what was asked for would be there after a power cut."""
    at = d.cut()
    images = [json.loads(r.stdout) for r in (subprocess.run(["qemu-img", "info", "-f", "qcow2", "--output=json", f], text=True, stdout=subprocess.PIPE) for f in copied(at)) if not r.returncode]
    forget(at)
    there = good(images)
    say("       on the drive:", "it is there" if there else f"it is not there: {json.dumps(images)[:300]}")
    return there


def changes(o):
    stand_in(o)
    ends = {}
    for i, (name, verb, path, body, good) in enumerate([
        ("new", "create", "disks", {"size_gib": 1, "location": "new"}, lambda l: len(l) == 2),
        ("grown", "resize", "disks/0/resize", {"size_gib": 5}, lambda l: any(v["virtual-size"] == 5 << 30 for v in l)),
        ("snapshot", "snapshot", "snapshots", {"name": "one"}, lambda l: any(v.get("snapshots") for v in l)),
    ]):
        id = 400 + i
        d = spoiled(o, name, lambda: o.do("POST", "/vms/100/clone", {"name": name, "id": id, "locations": [name]}))
        ends[name] = errors_in(o, d, verb, "POST", f"/vms/{id}/{path}", body) and seen(d, good)
    d = spoiled(o, "imported")
    body = {"id": 409, "name": "imported", "memory_mib": 128, "cores": 1, "locations": ["imported"]}
    ends["imported"] = errors_in(o, d, "resize", "POST", "/imports/full.raw", body) and seen(d, lambda l: any(v["virtual-size"] == 1 << 30 for v in l))
    d = spoiled(o, "mark")
    # If it is whole already it has no mark, and no need of it.
    marked = lambda l: any("arriving-from-backup" in v.get("backing-filename", "") for v in l)
    ends["mark"] = errors_in(o, d, "rebase", "POST", f"/backups/{o.backup}/run", {"id": 410, "locations": ["mark"]}) and (seen(d, marked) or kept(d))
    if BEFORE:
        say(f"       the program from before: {list(ends.values()).count(False)} of {len(ends)} changes called done were missing on the drive: {ends}")
        return
    check("no change of a disk that is called done is missing on the drive", False not in ends.values(), ends)
    check("all of them were refused", all(e is None for e in ends.values()), ends)


def stand_in(o):
    tools = f"{ROOT}/tools"
    os.makedirs(tools)
    os.symlink(shutil.which("qemu-system-x86_64"), f"{tools}/qemu-system-x86_64")
    with open(f"{tools}/qemu-img", "w") as f:
        f.write(STAND_IN.format(root=ROOT, img=shutil.which("qemu-img")))
    os.chmod(f"{tools}/qemu-img", 0o755)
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
        return
    check(f"no {what} that is called done is different on the drive", False not in ends, ends)
    check(f"some {what} was refused, or this tries nothing", None in ends, ends)


o = None
try:
    o = Oxhive(BIN, 18190)
    o.prepare(MIB)
    case(copies, o)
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
