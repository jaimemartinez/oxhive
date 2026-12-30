#!/usr/bin/env python3
"""Three machines in one plan: their backups are made one after another, and only then is each one read back, one at a time. The plan comes round
again while the first ones wait, and the node is killed and comes back with some waiting: none is lost and none is read twice.

    CI=true python3 packaging/trial/plan-checks.py target/debug [FOLDER FOR THE PICTURES]

It needs oxhive-vm in that folder, Chrome with chromedriver, qemu-system-x86, qemu-utils, e2fsprogs, dmsetup and the modules dm_mod and
dm_delay. The drive of the backups takes long to read, so that the checks last more than what is tried: the plan takes up to
two minutes to come round again, and by then at least two of the first three have to wait.
"""
import os, sys, time, traceback
from browser import Browser
from failing import BLOCK, ROOT, Drive, check, end, failures, run, say, until
from server import Oxhive

BIN, SHOTS = os.path.abspath(sys.argv[1]), sys.argv[2] if len(sys.argv) > 2 else ROOT
MACHINES, MIB, MADE, READ = [100, 101, 102], 64, "automatic backup", "check backup"


def tasks(o, action):
    return sorted((t for t in o.do("GET", "/tasks") if t["action"] == action), key=lambda t: t["id"])


def made(o, n):
    """The first `n` that the plan made, when all have ended."""
    until(f"{n} automatic backups", lambda: sum(t["state"] != "running" for t in tasks(o, MADE)) >= n, 400)
    return tasks(o, MADE)


def items(o):
    return sorted(o.do("GET", "/backups")["items"], key=lambda b: (b["created"], b["id"]))


def waiting(o):
    return [b["id"] for b in items(o) if b["check"]]


running = []
try:
    os.makedirs(SHOTS, exist_ok=True)
    under = Drive("backups", 2048)
    run("sudo", "-n", "rmdir", f"{under.at}/lost+found")
    size = under.blocks * BLOCK // 512
    under.tables["slow to read"] = f"0 {size} delay {under.loop} 0 1000 {under.loop} 0 0"
    under.turn("slow to read")
    o = Oxhive(f"{BIN}/oxhive-vm", 8945)
    running.append(o)
    for id in MACHINES:
        with open(f"{ROOT}/disk.raw", "wb") as f:
            for _ in range(MIB):
                f.write(os.urandom(1 << 20))
        with open(f"{ROOT}/disk.raw", "rb") as f:
            o.do("PUT", f"/imports/disk{id}.raw", f)
        o.do("POST", f"/imports/disk{id}.raw", {"id": id, "name": f"shop-{id}", "memory_mib": 128, "cores": 1})
    o.do("PUT", "/backups/policy", {"every_hours": 24, "keep": 7})

    first = made(o, 3)
    check("the plan makes one of each", [t["vm"] for t in first] == MACHINES and all(t["state"] == "ok" for t in first), first)
    check("each one begins when the one before ends", all(b["started"] >= a["ended"] for a, b in zip(first, first[1:])), first)
    # Its task is in the list an instant before the backup says that it is being read.
    until("the first check begins", lambda: any(b["check"] == "running" for b in items(o)), 90)
    check("and none is read until the three are made", tasks(o, READ)[0]["id"] > first[-1]["id"], (first, tasks(o, READ)))
    now = items(o)
    check("the three wait, or one is being read", sorted(b["check"] or "" for b in now) == ["running", "waiting", "waiting"] and not any(b["verified"] for b in now), now)
    with Browser(f"{ROOT}/chromedriver.log") as b:
        b.enter(f"http://127.0.0.1:{o.port}/", o.secret)
        b.go(f"http://127.0.0.1:{o.port}/#/backups")
        b.until("the page says it", lambda: "Not checked yet" in b.text() and "Being checked" in b.text())
        b.shot(f"{SHOTS}/not-checked-yet.png")

    # Somebody chooses an hour, and it comes before they have been read. Not the minute that begins now: one that had begun when it is saved is of tomorrow.
    o.do("PUT", "/backups/policy", {"every_hours": 24, "keep": 7, "hours": {"from": time.strftime("%H:%M", time.localtime(time.time() + 70)), "until": None, "missed": "now"}})
    until("the plan begins again", lambda: len(tasks(o, MADE)) > 3, 200)
    before = [b["id"] for b in now if b["id"] in waiting(o)]
    say(f"{len(before)} of the first three still wait")
    check("the plan comes round again while some wait", len(before) > 0)
    second = made(o, 6)[3:]
    check("and makes one more of each", sorted(t["vm"] for t in second) == MACHINES and all(t["state"] == "ok" for t in second), second)
    between = [t for t in tasks(o, READ) if second[0]["id"] < t["id"] < second[-1]["id"]]
    check("no check begins meanwhile", not between, between)
    left = waiting(o)
    check("those of before are still in the line, with the new ones", set(b["id"] for b in items(o)[3:]) <= set(left) and len(left) > 3, left)

    o.p.kill()
    o.p.wait(30)
    o.start()
    now = items(o)
    after = [b["id"] for b in now if b["check"]]
    # One may have been read to the end between looking and killing it, and then it is good.
    whole = [b["id"] for b in now if b["verified"] and b["verified"]["damaged"] == 0]
    check("after the node is killed the same ones wait", after == [b for b in left if b not in whole] and len(left) - len(after) <= 1, (left, after, whole))
    under.turn("good")
    until("nobody waits", lambda: not waiting(o), 400)
    six = items(o)
    check("the six are there and are good", len(six) == 6 and [b["verified"] and b["verified"]["damaged"] for b in six] == [0] * 6, six)
    until("the last check ends", lambda: all(t["state"] != "running" for t in tasks(o, READ)), 60)
    read = [t for t in tasks(o, READ) if t["state"] == "ok"]
    check("each one was read to the end once", sorted(t["vm"] for t in read) == sorted(MACHINES * 2), read)
    check("one at a time", all(b["started"] >= a["ended"] for a, b in zip(read, read[1:])), read)
    time.sleep(70)
    check("and the plan does not make them again", len(tasks(o, MADE)) == 6, tasks(o, MADE))
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for x in reversed(running):
    x.stop()
if failures:
    print(f"==== oxhive.log\n{run('tail', '-n', '80', f'{ROOT}/oxhive.log')}")
end()
