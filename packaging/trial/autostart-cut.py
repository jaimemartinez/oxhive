#!/usr/bin/env python3
"""The machines that start with their node, after a real power cut, with the package installed.

    sudo packaging/trial/autostart-cut.py --throwaway --deb oxhive.deb --image debian-13-generic-amd64.qcow2

The node is a virtual server (servers.py) whose drive loses in the cut half of what was not flushed. Its machines have no system: what
counts is which ones start, in which order and when. The database goes first and waits 30 seconds, the web 20, and the mail is after them,
with the numbers of the machines the other way round. Before them there is one whose port is taken when the node starts, and at the end one
that was suspended. Another one ran and does not start with the node. In a second cut somebody cancels one that waits.
It ends with 1 if Oxhive did something wrong (FAIL), and with 2 if the trial could not look (BROKE)."""
import argparse, os, re, sys, time, traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import servers
from servers import Servers, check, running, say, until

PORT = 2299
TAKEN = f"""[Unit]
Before=oxhive.service
[Service]
ExecStart=/usr/bin/python3 -m http.server --directory /srv {PORT}
[Install]
WantedBy=multi-user.target
"""
DATABASE, WEB, MAIL, LATE, ASLEEP, OFF = 105, 104, 103, 102, 101, 100
STARTS = {LATE: (0, 0), DATABASE: (10, 30), WEB: (20, 20), MAIL: (30, 0), ASLEEP: (40, 0), OFF: None}
NAMES = {DATABASE: "database", WEB: "web", MAIL: "mail", LATE: "late", ASLEEP: "asleep", OFF: "by-hand"}
# For each QEMU, when it began in seconds since the server did, and its machine.
BEGAN = r"""
import glob, re
for d in glob.glob('/proc/[0-9]*'):
    try:
        line, stat = open(d + '/cmdline').read(), open(d + '/stat').read()
    except OSError:
        continue
    if 'qemu-system' in line.split('\0')[0] and (m := re.search(r'\0-name\0oxhive-(\d+)[,\0]', line)):
        print(m[1], int(stat.rsplit(')', 1)[1].split()[19]) / 100)
"""


def began(a):
    return {int(i): float(s) for i, s in (l.split() for l in a.sh("python3 -", input=BEGAN).splitlines())}


def view(a, id):
    return a.must("GET", f"/vms/{id}")


def page(a):
    until("the page", lambda: a.api("GET", "/modules")[0] == 200, 180)


def cuts(a):
    return [int(n) for n in re.findall(r"^power cut: (\d+)", a.root.says(), re.M)]


def cut(a):
    # In the memory of the drive, so that every cut has something to lose.
    a.sh("dd if=/dev/urandom of=/root/apart bs=4k count=2000 oflag=direct conv=notrunc status=none")
    before = len(cuts(a))
    a.cut_power()
    a.start()
    now = cuts(a)
    if len(now) != before + 1 or not now[-1]:
        raise RuntimeError(f"the drive lost nothing, so the cut proves nothing: {now}")
    page(a)


def trial(a):
    a.sh("cat >/etc/systemd/system/taken.service && systemctl daemon-reload", input=TAKEN)
    a.sh("fallocate -l 8M /root/apart && sync")
    for id, start in STARTS.items():
        networks = [{"mode": "user", "forwards": [{"host": PORT, "guest": 22}]}] if id == LATE else []
        settings = {"name": NAMES[id], "cores": 1, "memory_mib": 64, "networks": networks, "autostart": start and {"order": start[0], "delay_secs": start[1]}}
        a.must("POST", "/vms", {"id": id, "settings": settings, "disks": [{"size_gib": 1}]})
        a.must("POST", f"/vms/{id}/power/start")
    a.must("POST", f"/vms/{ASLEEP}/power/suspend")
    # The port is taken from the next start of the server. What Oxhive writes is not flushed for it.
    a.sh("systemctl enable -q taken && sync /etc/systemd/system/taken.service /etc/systemd/system/multi-user.target.wants")
    if set(began(a)) != set(STARTS) - {ASLEEP}:
        raise RuntimeError(f"before the cut these run: {began(a)}")

    say("--- the first cut")
    cut(a)
    late = view(a, LATE)
    check(late["waiting"] and late["status"] == "stopped", "the one whose port is taken waits to start:", late["waiting"], late["status"])
    until("the mail and the suspended one", lambda: {DATABASE, WEB, MAIL, ASLEEP} <= set(began(a)), 180, 1)
    at = began(a)
    say("seconds after the server began:", {NAMES[i]: s for i, s in sorted(at.items(), key=lambda x: x[1])})
    check(LATE not in at, "it goes on waiting, and did not hold up the rest")
    # What it takes to start one is not part of its wait.
    check(30 <= at[WEB] - at[DATABASE] < 45, f"the web, {at[WEB] - at[DATABASE]:.1f} s after the database, of the 30 asked for")
    check(20 <= at[MAIL] - at[WEB] < 35, f"the mail, {at[MAIL] - at[WEB]:.1f} s after the web, of the 20 asked for")
    check(at[ASLEEP] >= at[MAIL], "and then the one that was suspended")
    status = until("it is on", lambda: view(a, ASLEEP)["status"] == "running" and "running", 60)
    check(status == "running", "which runs again")
    a.sh("systemctl disable -q --now taken")
    done = until("the one that waited starts by itself", lambda: began(a).get(LATE), 120, 1)
    until("and no longer waits", lambda: not view(a, LATE)["waiting"], 30)
    check(True, f"once its port is free it starts by itself, {done - at[DATABASE]:.0f} s after the database")
    check(running(a, OFF) == 0 and view(a, OFF)["status"] == "stopped", "the one that does not start with the node is off, although it ran before the cut")

    say("--- Oxhive starts again, and the node does not")
    a.must("POST", f"/vms/{MAIL}/power/stop")
    before = began(a)
    a.sh("systemctl restart oxhive")
    page(a)
    time.sleep(90)
    now = began(a)
    check(now == before, "nobody started what a person switched off, nor again what ran:", before, now)

    say("--- the second cut, and somebody cancels")
    cut(a)
    until("the database", lambda: DATABASE in began(a), 120, 0.5)
    check(view(a, WEB)["waiting"], "the web waits for its turn")
    a.must("POST", f"/vms/{WEB}/power/stop")
    until("the mail", lambda: MAIL in began(a), 120, 1)
    time.sleep(20)
    at, web = began(a), view(a, WEB)
    check(WEB not in at and not web["waiting"] and web["status"] == "stopped", "the one that was cancelled stays off")
    check(set(at) == {LATE, DATABASE, MAIL, ASLEEP}, "and the others run:", at)
    check(all(running(a, i) == 1 for i in at), "with one process each")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    A = p.parse_args()
    broke = []
    try:
        with Servers(["a"], image=A.image, root_forgets=0.5) as s:
            s.install(A.deb)
            trial(s["a"])
    except BaseException as e:
        traceback.print_exc()
        broke.append(repr(e)[:1500])
    for x in servers.failed:
        print("FAIL", *x)
    for x in broke:
        print("BROKE", x)
    say(f"{len(servers.failed)} FAIL, {len(broke)} BROKE")
    sys.exit(1 if servers.failed else 2 if broke else 0)
