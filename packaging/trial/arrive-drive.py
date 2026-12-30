#!/usr/bin/env python3
"""A machine made from a backup whose disk arrives at a drive that gives errors for a while, read as a power cut would leave it.

    CI=true python3 packaging/trial/arrive-drive.py target/debug/oxhive-vm [--before]

It needs QEMU, e2fsprogs and dmsetup. With --before the program is one that did not hear the errors of the drive, and what it
did is only printed: no loss has been seen with it.
"""
import json, os, subprocess, sys, time
from failing import ROOT, Drive, case, check, end, forget, run, say, until
from server import Oxhive

BIN, BEFORE = os.path.abspath(sys.argv[1]), "--before" in sys.argv
MIB = 800


def stored(path):
    try:
        return os.stat(path).st_blocks * 512
    except OSError:
        return 0


def arrive(o, id, name, off, spoils, slow=0):
    """Machine `id` from the backup, on a drive of its own. `off`: it is stopped at once, and the disk goes on arriving."""
    d = Drive(name, 6144, slow)
    os.makedirs(f"{d.at}/place")
    o.do("POST", "/storage", {"name": name, "path": f"{d.at}/place"})
    run("sync")
    if spoils:
        # What is free now: so the drive fails for what arrives, and not for the file system. Oxhive holds its locations open.
        o.stop()
        until("it can be unmounted", lambda: subprocess.run(["sudo", "-n", "umount", d.at], stderr=subprocess.DEVNULL).returncode == 0, 20)
        d.mount()
        d.spoil()
        o.start()
    began = time.time()
    o.do("POST", f"/backups/{o.backup}/run", {"id": id, "locations": [name]})
    disk = next(os.path.join(at, f) for at, _, files in os.walk(f"{d.at}/place") for f in files if f.endswith(".qcow2"))
    if off:
        o.do("POST", f"/vms/{id}/power/stop")
        until("the disk goes on arriving with the machine off", lambda: os.path.exists(f"{o.data}/vms/{id}/helper.pid"), 20)
    if spoils:
        before = stored(disk)
        until("the disk grows", lambda: stored(disk) > before + (20 << 20), 60)
        d.turn("bad")
        say(f"       the drive fails with {stored(disk) >> 20} MiB of {MIB} there")
    return d, disk, began


def ends(o, id, limit=240):
    """Whole, or never to be. What it says at the end."""
    last = {}

    def over():
        a = o.vm(id).get("arriving")
        last["a"] = a
        return a is None or a.get("spoiled")

    try:
        until("it arrives", over, limit)
    except SystemExit:
        check("it ends somehow", False, last)
    return last["a"]


def same(o, d, disk):
    """The disk as the drive has it, against the one that the backup was made of."""
    at = d.cut()
    try:
        there = disk.replace(d.at, at, 1)
        r = subprocess.run(["qemu-img", "compare", "-f", "qcow2", "-F", "qcow2", f"{o.data}/vms/100/disk-0.qcow2", there], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return r.returncode == 0, r.stdout.strip()[-300:]
    finally:
        forget(at)


def well(o):
    for id, off in ((101, True), (102, False)):
        d, disk, began = arrive(o, id, f"well-{id}", off, False)
        a = ends(o, id)
        say(f"       {time.time() - began:.1f} s")
        check(f"with a good drive, {'off' if off else 'running'}: it says that it is whole", a is None, a)
        check(f"with a good drive, {'off' if off else 'running'}: it is, on the drive", *same(o, d, disk))


def running(o):
    """QEMU writes past the memory of the system here, so that each piece that fails is told at once, and written again."""
    d, disk, _ = arrive(o, 103, "running", False, True)
    time.sleep(6)
    a = o.vm(103).get("arriving")
    check("running, with a bad drive: it is not whole", a is not None, a)
    d.turn("good")
    a = ends(o, 103)
    good, said = same(o, d, disk)
    check("running, after its drive failed: it is not taken for whole, and it says why", a and a.get("spoiled") and "gave an error" in (a.get("trouble") or ""), a)
    check("running, with the drive well again: it is whole on the drive, or it is not said", good or (a or {}).get("spoiled"), (a, said))
    say("       it ended", "whole" if a is None else a)


def loaded(o):
    """It is the place of the backup that fails, with the node so loaded that what reads it takes long to say so."""
    d, disk, _ = arrive(o, 105, "loaded", False, False, 20)
    chunks, away = f"{ROOT}/backups/chunks", f"{ROOT}/backups/away"
    busy = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(8 * (os.cpu_count() or 1))]
    try:
        for turn in range(3):
            until("the disk grows", lambda: stored(disk) > (20 << 20) * (turn + 1), 120)
            if o.vm(105).get("arriving") is None:
                raise SystemExit(f"it was whole before failure {turn}: the disk is too small for this")
            os.rename(chunks, away)
            until("the reader says that it cannot read", lambda: (o.vm(105).get("arriving") or {}).get("trouble"), 120)
            time.sleep(5)
            os.rename(away, chunks)
            until("it goes on", lambda: not (o.vm(105).get("arriving") or {}).get("trouble"), 120)
        a = ends(o, 105, 900)
    finally:
        for p in busy:
            p.kill()
            p.wait()
    check("loaded, with a backup that fails and a good drive: it is whole in the end", a is None, a)
    check("and it is, on the drive", *same(o, d, disk))


def off(o):
    d, disk, _ = arrive(o, 104, "off", True, True)
    if BEFORE:
        # The QEMU that was told of the error goes on refusing. The next one is told nothing, and writes again in the same blocks.
        def all_there():
            a = o.vm(104).get("arriving")
            return a is None or a["done"] == a["total"]

        until("all of it was copied", all_there, 120)
        time.sleep(5)
        say("       before it is started:", o.vm(104).get("arriving"))
        d.turn("good")
        o.do("POST", "/vms/104/power/start")
        o.do("POST", "/vms/104/power/stop")
    a = ends(o, 104)
    d.turn("good")
    good, said = same(o, d, disk)
    if BEFORE:
        say("       the program from before:", "it says that it is whole" if a is None else a, "and it is" if good else "and it is not", said)
        return
    check("off, with a drive that failed: it is never whole, and it says why", a and a.get("spoiled") and "drive gave an error" in (a.get("trouble") or ""), a)
    check("and it was right: it is not the same", not good, said)
    time.sleep(8)
    a = o.vm(104).get("arriving")
    check("with the drive well again it is still not whole", a and a.get("spoiled"), a)
    status, said, _ = o.call("DELETE", f"/backups/{o.backup}")
    if status == 202:
        until("the answer", lambda: o.call("GET", f"/tasks/{said['task']}")[1]["state"] != "running")
        said = o.call("GET", f"/tasks/{said['task']}")[1]
    check("the backup cannot be deleted meanwhile", "in use by" in json.dumps(said) and "machine 104" in json.dumps(said), (status, said))
    o.do("POST", "/vms/104/power/start")
    check("it can be started: what it lacks comes from the backup", o.vm(104)["status"] == "running", o.vm(104))
    o.do("POST", "/vms/104/power/stop")
    a = ends(o, 104, 20)
    check("started and stopped, it is still not whole", a and a.get("spoiled"), a)


o = None
try:
    o = Oxhive(BIN, 18190)
    o.prepare(MIB)
    if not BEFORE:
        case(well, o)
        case(running, o)
        case(loaded, o)
    case(off, o)
except SystemExit as e:
    check("the trial, to the end", False, e)
finally:
    if o:
        for id in (101, 102, 103, 104, 105):
            o.call("POST", f"/vms/{id}/power/stop")
        time.sleep(2)
        o.p.terminate()
        o.p.wait(60)
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-4000:])
    end()
