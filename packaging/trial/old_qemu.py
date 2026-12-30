"""A machine that runs a real QEMU of those that lose writes, and then the corrected one. The first package is installed already, and
is in OLD; TO_NEW is what installs the other.

    sudo OLD=VERSION TO_NEW=COMMANDS packaging/trial/old_qemu.py IMAGE FOLDER

IMAGE is a Debian for the cloud. Only for a computer that is thrown away after.
"""
import os, sys, time, traceback
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import installed as t
from browser import Browser
from installed import check, sh, wait
from load import Machine, Node, must, prepare
IMAGE, WORK, OLD = *sys.argv[1:3], os.environ["OLD"]
FAST, ID, BLOCK, PAGE = "/srv/fast", 9301, 16384, "http://127.0.0.1:8080"
SIGN = f"Copying the disks of load-{ID} while it runs can lose data"


def alert(node):
    s, v = node.call("GET", "/alerts")
    return next((a for a in (v.get("data") or {}).get("alerts", []) if a["key"] == "qemu:writes"), None) if s == 200 and isinstance(v, dict) else None


def known(node):
    s, v = node.call("GET", "/alerts")
    return s == 200 and isinstance(v, dict) and v.get("state") == "ok" and (v.get("data") or {}).get("fresh")


def writing(m):
    """Or it has already filled the disk."""
    a = m.now()["jobs"]["w"]
    time.sleep(3)
    b = m.now()["jobs"]["w"]
    check(not b["error"] and (b["pieces"] > a["pieces"] or b["pieces"] == (4 << 30) // BLOCK), "it goes on writing", b["pieces"])


def writes(m):
    # Others each time: what was there from the time before must not look like them.
    m.seed = getattr(m, "seed", ID) + 1
    m.run(w={"of": "disk", "dev": m.work(4), "seed": m.seed, "block": BLOCK})
    writing(m)


def service():
    """Another one after each start."""
    return sh("systemctl", "show", "-P", "InvocationID", "oxhive.service")


def whole(m):
    j = m.now()["jobs"]["w"]
    m.stop()
    bad = m.ask("POST", "/verify", {"dev": m.work(4), "seed": m.seed, "pieces": j["pieces"], "block": BLOCK})
    check(j["error"] == 0 and j["pieces"] > 0 and not bad, f"{j['pieces']} pieces were confirmed and all are there", j["error"], bad[:5])


def refused(node, m, when):
    why = node.tried("POST", f"/vms/{ID}/disks/1/move", {"location": "fast"})
    check(why and f"({OLD})" in why and "can lose, without any error" in why and "0ubuntu1.19 or later" in why, when, "it is refused, and why:", why)
    left = [f for _, _, fs in os.walk(FAST) for f in fs if f.endswith(".qcow2")]
    check(not left and not m.view()["disks"][1].get("place"), when, "nothing was copied", left)
    writing(m)


def main():
    os.makedirs(WORK, exist_ok=True), os.makedirs(FAST, exist_ok=True)
    image = prepare(IMAGE, WORK)
    must("chown", "oxhive:oxhive", FAST)
    os.makedirs("/etc/systemd/system/oxhive.service.d", exist_ok=True)
    with open("/etc/systemd/system/oxhive.service.d/trial.conf", "w") as f:
        f.write(f"[Service]\nReadWritePaths={FAST}\n")
    must("systemctl", "daemon-reload")
    must("systemctl", "restart", "oxhive.service")
    node = Node()
    node.login()
    node.do("POST", "/storage", {"name": "fast", "path": FAST})
    check(wait(lambda: known(node), 120) and not alert(node), "without machines there is no alert")
    m = Machine(node, image, ID, 2, disks=[{"size_gib": 4}])
    m.start(), m.ready()
    began = time.time()
    writes(m)
    refused(node, m, "with the QEMU of the release:")
    with Browser(f"{WORK}/browser.log") as web:
        web.enter(PAGE, t.password())
        web.reads(SIGN)
        web.shot(f"{WORK}/first.png")
        check(True, "the first page says it:", SIGN)
        a = wait(lambda: alert(node), 300)
        check(a and f"load-{ID} ({OLD})" in a["detail"], f"the alert comes, {time.time() - began:.0f} s after it started:", a)
        web.go(f"{PAGE}/#/alerts")
        web.reads("Copying the disks of some machines")
        web.shot(f"{WORK}/alert.png")
        whole(m)
        writes(m)
        before = service()
        print(must("bash", "-c", os.environ["TO_NEW"])[-1500:], flush=True)
        print("installed now:", must("dpkg-query", "-W", "-f", "${Version}", "qemu-system-x86"), flush=True)
        if not check(before and service() == before, "the update did not restart Oxhive"):
            node.login()
        # It goes on with the one that it started with.
        refused(node, m, "updated, and not started again:")
        check(m.view().get("copy_flaw"), "and it is still told")
        whole(m)
        node.do("POST", f"/vms/{ID}/power/stop")
        check(wait(lambda: m.view()["status"] == "stopped", 60), "it is off")
        m.start(), m.ready()
        began = time.time()
        writes(m)
        why = node.tried("POST", f"/vms/{ID}/disks/1/move", {"location": "fast"})
        place = m.view()["disks"][1].get("place") or {}
        check(why is None and place.get("location") == "fast", "off and on again: the same move is done", why, place)
        writing(m)
        whole(m)
        check(not m.view().get("copy_flaw"), "nothing is said of its QEMU")
        web.go(f"{PAGE}/#/")
        gone = lambda: "load-" in web.text() and SIGN not in web.text()
        check(wait(gone, 60), "nor on the first page")
        web.shot(f"{WORK}/after.png")
        check(wait(lambda: known(node) and not alert(node), 600), f"the alert ends, {time.time() - began:.0f} s after it started")


try:
    main()
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check(False, "the trial did not get to its end:", e)
print(f"{len(t.failed)} failed")
sys.exit(bool(t.failed))
