#!/usr/bin/env python3
"""Inside a node that is thrown away and has started systemd: the same with the units of the package, whose limits are the
ones that forbid things. See run.sh.

    units.py USER ASK"""
import atexit, os, subprocess, sys, time

sys.argv[1:1] = ["-"]
from common import *

def memory(which):
    """What its process has taken, the most since before it began, and what the limit did."""
    pid = sh("pgrep", "-n", "qemu-system")
    group = "/sys/fs/cgroup" + open(f"/proc/{pid}/cgroup").read().split("::")[1].strip()
    said = {f: open(f"{group}/{f}").read().split() for f in ("memory.max", "memory.high", "memory.current", "memory.peak", "memory.events") if os.path.exists(f"{group}/{f}")}
    mib = {f: v[0] if v[0] == "max" else int(v[0]) >> 20 for f, v in said.items() if f != "memory.events"}
    events = dict(zip(said["memory.events"][::2], map(int, said["memory.events"][1::2]))) if "memory.events" in said else {}
    stat = dict(l.split() for l in open(f"{group}/memory.stat")) if mib else {}
    print("    ", which, group, "in MiB:", mib, "events:", events, {k: int(stat[k]) >> 10 for k in ("anon", "shmem", "pagetables", "sec_pagetables", "kernel") if k in stat}, "KiB")
    print("    ", *(l.strip() for l in open(f"/proc/{pid}/status") if l.startswith(("VmPin", "VmLck", "VmRSS"))))
    check(mib.get("memory.max", "max") != "max" and mib["memory.peak"] < mib["memory.max"] and not any(events.values()), "it stays under its ceiling, also while it starts:", which)


@atexit.register
def logs():
    print(sh("journalctl", "-u", "oxhive-devices.service", "--no-pager", "-o", "cat")[-2000:])
    if failed or hasattr(sys, "last_value"):
        print(sh("systemctl", "status", "oxhive.service", "--no-pager"), sh("journalctl", "-b", "--no-pager", "-n", "60")[-6000:], open(log).read()[-3000:] if os.path.exists(log) else "", flush=True)


def broken(kind, value, trace):
    sys.last_value = value
    sys.__excepthook__(kind, value, trace)


sys.excepthook = broken
api = Api(8080)
helper = lambda: sh("systemctl", "is-active", "oxhive-devices.service")
for u in ("oxhive-devices.socket", "oxhive.service"):
    subprocess.run(["systemctl", "start", u])
    check(wait(lambda: sh("systemctl", "is-active", u) == "active"), u, "starts")
log = "/var/lib/oxhive/logs/vm.log"
wait(lambda: os.path.exists(log) and "assword" in open(log).read(), 60)
check(wait(lambda: api.login(log), 30), "the page answers")
again = "/var/lib/oxhive/restarted"
if os.path.exists(again):
    print("--- the node was cut off with both given")
    # It is only there if somebody asked: the machine that starts by itself.
    v = wait(lambda: (lambda v: v if v["status"] == "running" else None)(api.call("GET", "/vms/100")[1]), 90) or api.call("GET", "/vms/100")[1]
    check(v["status"] == "running" and [s["state"] for s in v["device_states"]] == ["attached"] * 2, "the machine starts by itself with both", v["status"], v["device_states"], v.get("problem"))
    check(api.task("POST", "/vms/100/power/stop") is None, "off")
    check(wait(lambda: driver("OX1234") == "usb-storage" and os.path.exists("/dev/nvme0n1"), 15), "everything is of the node again")
    # While a machine is set to have one, the page says whether it is there, so somebody asks.
    for slot in (2, 11):
        check(api.task("DELETE", f"/vms/100/devices/{slot}") is None, "taken away:", slot)
    check(wait(lambda: helper() == "inactive", 90), "nothing is given, and the helper ends:", helper())
    check(api.call("GET", "/devices")[1]["state"] == "ok" and helper() == "active", "the next question starts it again:", helper())
    end()
check(helper() == "inactive", "nobody has asked, and the helper is not there:", helper())
found = wait(lambda: (lambda v: v if v["state"] == "ok" else None)(api.call("GET", "/devices")[1]), 20)
if check(found, "the devices are seen", api.call("GET", "/devices")[1] if not found else ""):
    stick = next(d for d in found["data"] if (d["serial"] or "").endswith(":OX1234"))
    nvme = next(d for d in found["data"] if d["what"] == "NVMe drive")
    check(stick["why"] is None and nvme["why"] is None, "both can be given", stick["why"], nvme["why"])
    settings = {"name": "one", "cores": 1, "memory_mib": 1024, "firmware": "bios", "networks": [], "autostart": {}}
    check(api.task("POST", "/vms", {"id": 100, "settings": settings}) is None, "a machine")
    for d in (stick, nvme):
        e = api.task("POST", "/vms/100/devices", {"device": d["serial"] or d["port"]})
        check(e is None, "given:", d["name"], e or "")
    # Its memory takes a while to be set aside: it is said, and switching it off does not wait for it.
    t = api.call("POST", "/vms/100/power/start")[1]["task"]
    said = wait(lambda: (lambda m: m if m and not m.endswith(" 0 %") else None)(api.call("GET", f"/tasks/{t}")[1]["message"]), 60)
    check(said and "of memory aside" in said, "it says how far it is:", said, api.call("GET", "/vms/100")[1].get("aside"))
    began = time.time()
    e = api.task("POST", "/vms/100/power/stop")
    took = time.time() - began
    check(e is None and took < 5 and api.call("GET", "/vms/100")[1]["status"] == "stopped", "switched off meanwhile, in %.1f s:" % took, api.call("GET", f"/tasks/{t}")[1]["message"], e or "")
    began = time.time()
    e = api.task("POST", "/vms/100/power/start")
    print("     %.1f s to start, most of it to keep the memory in its place" % (time.time() - began))
    v = api.call("GET", "/vms/100")[1]
    check(e is None and v["status"] == "running" and [s["state"] for s in v["device_states"]] == ["attached"] * 2, "it starts with both:", e, v.get("device_states"), v.get("confinement"))
    if e is not None:
        end()
    check(wrote("bios", "one", "card"), "it started from one of them, and wrote in it")
    time.sleep(6)
    memory("with a card")
    check(api.call("GET", "/vms/100")[1]["status"] == "running", "it goes on")
    subprocess.run(["systemctl", "restart", "oxhive-devices.service"])
    time.sleep(5)
    check([s["state"] for s in api.call("GET", "/vms/100")[1]["device_states"]] == ["attached"] * 2, "also when the service restarts")
    check(api.task("POST", "/vms/100/power/stop") is None, "off")
    # The same machine without them, to compare.
    check(api.task("POST", "/vms", {"id": 101, "settings": settings | {"name": "two"}}) is None and api.task("POST", "/vms/101/power/start") is None, "one without devices")
    time.sleep(6)
    memory("without")
    check(api.task("POST", "/vms/101/power/stop") is None, "off")
    check(wait(lambda: driver("OX1234") == "usb-storage" and os.path.exists("/dev/nvme0n1"), 15), "everything is of the node again")
if not failed:
    check(api.task("POST", "/vms/100/power/start") is None, "on again")
    # As a cut of the current: nothing is told to stop.
    open(again, "w").close()
    os.sync()
    print("RESTART", flush=True)
    time.sleep(1)
    open("/proc/sysrq-trigger", "w").write("b")
    time.sleep(60)
end()
