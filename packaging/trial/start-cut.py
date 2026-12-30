#!/usr/bin/env python3
"""Oxhive dies just after it starts a QEMU, before it controls it, and comes back.

    CI=true python3 packaging/trial/start-cut.py target/debug/oxhive-vm

A QEMU waits for its control before it opens its disks. If nobody comes it would wait for ever, so the next server has to end it, or go on
with it if it was written down. It is done with a machine, before and after it is written down, and with the auxiliary one of a backup.
Also with the qemu-nbd that gives a copy of a running machine the disk of the original: that one does not wait, but it never ends by itself.
What arrives from another node is tried in the tests of the program. It needs a debug build, the only one that stops where it is told.
"""
import os, signal, subprocess, sys, threading, time
from failing import check, end, until
from server import Oxhive

o = Oxhive(os.path.abspath(sys.argv[1]), 8931)
folder, stop, stopped = f"{o.data}/vms/100", f"{o.data}/stop-at", f"{o.data}/stopped-at"


def those(program="qemu-system", ours=lambda a: a in ("oxhive-100", "oxhive-helper-100")):
    """Every process of that program that is of the machine or of its folder."""
    out = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            args = open(f"/proc/{pid}/cmdline").read().split("\0")
            if program in args[0] and any(map(ours, args)) and open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] != "Z":
                out[int(pid)] = args
        except OSError:
            pass
    return out


def readers():
    return those("qemu-nbd", lambda a: a.startswith("base-"))


def disk_is_free():
    """Whoever writes to a disk needs it for itself."""
    return subprocess.run(["qemu-io", "-f", "qcow2", "-c", "read 0 512", f"{folder}/disk-0.qcow2"], capture_output=True).returncode == 0


def die_at(point, path, body={}):
    if os.path.exists(stopped):
        os.unlink(stopped)
    with open(stop, "w") as f:
        f.write(point)
    threading.Thread(target=o.call, args=("POST", path, body), daemon=True).start()
    until(f"it gets to {point}", lambda: os.path.exists(stopped))
    o.p.send_signal(signal.SIGKILL)
    o.p.wait()
    os.unlink(stop)
    time.sleep(1)


def left_waiting(point, path):
    die_at(point, path)
    left = those()
    check(f"{point}: a QEMU was left waiting, which is what is tried", len(left) == 1, left)
    check(f"{point}: it does not have the disk", disk_is_free())
    return set(left)


o.do("POST", "/vms", {"id": 100, "settings": {"name": "cut", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
o.do("POST", "/vms/100/power/start")
o.do("POST", "/vms/100/power/stop")
until("it is off", lambda: not those())

left = left_waiting("machine spawned", "/vms/100/power/start")
o.start()
check("machine spawned: the next server ends it", not left & set(those()), those())
check("machine spawned: the machine is off", o.vm(100)["status"] == "stopped", o.vm(100)["status"])
o.do("POST", "/vms/100/power/start")
until("it runs", lambda: o.vm(100)["status"] == "running")
check("machine spawned: and it starts, once", len(those()) == 1, those())
o.do("POST", "/vms/100/power/stop")
until("it is off", lambda: not those())

left = left_waiting("machine noted", "/vms/100/power/start")
o.start()
until("machine noted: the next server goes on with it", lambda: o.vm(100)["status"] == "running")
check("machine noted: it is the same one", set(those()) == left, those())
check("machine noted: and it is not written down as half started", not os.path.exists(f"{folder}/starting.pid"))
o.do("POST", "/vms/100/power/stop")
until("it is off", lambda: not those())

left = left_waiting("helper spawned", "/vms/100/backups")
o.start()
check("helper spawned: the next server ends it", not left & set(those()), those())
o.do("POST", "/vms/100/backups", {})
check("helper spawned: and the backup is made", len(o.do("GET", "/backups")["items"]) == 1)

o.do("POST", "/vms/100/power/start")
until("it runs", lambda: o.vm(100)["status"] == "running")
die_at("reader spawned", "/vms/100/copies", {"name": "copy", "start": True})
left = readers()
check("reader spawned: a qemu-nbd was left, which is what is tried", len(left) == 1, left)
o.start()
until("the original goes on", lambda: o.vm(100)["status"] == "running")
copy = next(v["id"] for v in o.do("GET", "/vms") if v["id"] != 100)
if o.vm(copy)["status"] != "running":
    o.do("POST", f"/vms/{copy}/power/start")
until("the copy runs", lambda: o.vm(copy)["status"] == "running")
check("reader spawned: the copy has its disk, from one reader", len(readers()) == 1, readers())
o.do("POST", f"/vms/{copy}/power/stop")
until("the copy is off", lambda: o.vm(copy)["status"] == "stopped")
o.do("DELETE", f"/vms/{copy}")
time.sleep(5)
check("reader spawned: and without the copy there is none", not readers(), readers())
o.do("POST", "/vms/100/power/stop")
until("it is off", lambda: not those())
o.stop()
check("nothing is left", not those() and not readers(), [those(), readers()])
end()
