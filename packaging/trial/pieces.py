#!/usr/bin/env python3
"""The chapter "How it works inside" of the guide: each process of Oxhive is ended, one after another, and it is measured who notices.

    sudo packaging/trial/pieces.py --deb FILE --image DEBIAN [--only services,borrowed,machines,cluster]

Three separate servers of servers.py. In the first one, two machines with Debian that talk to each other all the time through a network of the
node, a container, a machine with a TPM, one that sees a folder of the node, one with its disk in a volume of LVM and one with its disk on a
network drive. Meanwhile the connection, the page, the container, the folder and the disks are used ten times a second. Only processes of those
servers are ended, by their number. It ends with 1 if something was not as the chapter says (FAIL), and with 2 if the trial itself broke
and proves nothing (BROKE)."""
import argparse, base64, json, os, re, socket, sys, time, traceback

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import installed
from inside import OBEYS, Inside, bring, image, machine
from servers import Disk, Servers, check, failed, protect, running, say, small_machine, until

broke, table = [], []
installed.failed = failed
IN = 20000

# In the server: every 0.1 s, whether the page and the container answer. One line for each change.
WATCH = r"""
import socket, time, urllib.request, sys
def page():
    return urllib.request.urlopen("http://127.0.0.1:8080/healthz", timeout=1).status == 200
def box():
    s = socket.create_connection((sys.argv[1], 16379), 1); s.settimeout(1); s.sendall(b"PING\r\n"); return b"PONG" in s.recv(99)
was = {}
while True:
    for name, f in (("page", page), ("container", box)):
        try: now = bool(f())
        except Exception: now = False
        if was.get(name) != now:
            was[name] = now; print(f"{time.time():.2f}", name, int(now), flush=True)
    time.sleep(0.1)
"""
# In a machine: a connection that stays open and is used every 0.1 s, and a new one each time.
TALK = r"""
import socket, sys, time
ip, was, s = sys.argv[1], {}, None
def tell(name, now):
    if was.get(name) != now:
        was[name] = now; print(f"{time.time():.2f}", name, int(now), flush=True)
while True:
    try:
        if s is None:
            s = socket.create_connection((ip, 5432), 1); s.settimeout(1); s.recv(99)
        s.sendall(b"x"); assert s.recv(9); tell("open", True)
    except Exception:
        s = None; tell("open", False)
    try:
        with socket.create_connection((ip, 5433), 1) as n:
            n.settimeout(1); assert n.recv(9); tell("new", True)
    except Exception: tell("new", False)
    time.sleep(0.1)
"""


# In a machine: writes and waits until it is saved, every 0.1 s. What takes more than 3 s counts as a stop.
SAVE = r"""
import os, sys, time
name, path, good = sys.argv[1], sys.argv[2], None
def tell(t, now):
    global good
    if good != now:
        good = now; print(f"{t:.2f}", name, int(now), flush=True)
while True:
    t = time.time()
    try:
        with open(path, "w") as f:
            f.write(str(t)); f.flush(); os.fsync(f.fileno())
        if time.time() - t > 3: tell(t, False)
        tell(time.time(), True)
        with open("/run/beat", "w") as f: f.write(str(time.time()))
    except OSError:
        tell(t, False)
    time.sleep(0.1)
"""
SAVERS = {104: ("folder", "/mnt/steady"), 105: ("volume", "/root/steady"), 106: ("share", "/root/steady")}


def order(s, id, command, limit=60):
    """Inside of a machine that `inside.py` prepared, through its published port."""
    s.sh(f"cat >/root/order-{id}", input=command)
    return s.run(f"curl -sS -m {limit} -D /root/head-{id} --data-binary @/root/order-{id} http://127.0.0.1:{IN + id}/ && grep -qi '^x-code: 0' /root/head-{id}", limit + 10)


def says(s, id):
    """What the machine has written in its serial port, which Oxhive keeps for whoever opens the text console."""
    s.api("GET", "/vms")
    s.page()
    got, text = b"", b""
    with socket.create_connection(("127.0.0.1", s.port), 10) as c:
        c.sendall((f"GET /api/vms/{id}/serial HTTP/1.1\r\nHost: 127.0.0.1:{s.port}\r\nOrigin: http://127.0.0.1:{s.port}\r\nCookie: {s.cookie}\r\nConnection: Upgrade\r\n"
                   f"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\n\r\n").encode())
        c.settimeout(3)
        try:
            while piece := c.recv(65536):
                got += piece
        except TimeoutError:
            pass
    head, _, rest = got.partition(b"\r\n\r\n")
    if b" 101 " not in head.split(b"\r\n")[0]:
        return got[:600].decode(errors="replace")
    while len(rest) >= 2:
        size, at = rest[1] & 127, 2
        if size > 125:
            at = 4 if size == 126 else 10
            size = int.from_bytes(rest[2:at], "big")
        if rest[0] & 15 in (0, 1, 2):
            text += rest[at:at + size]
        rest = rest[at + size:]
    return re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text.decode(errors="replace"))


def obeys(s, id, limit=1200):
    """Waits until the machine does what it is told. A computer that is lent can be slow: in one, the kernel inside took six minutes to begin.
    If it is no longer there, Oxhive lost it, which is a failure. If it runs and has not got there, that proves nothing."""
    began, pid = time.time(), qemu(s, id)
    lost = lambda: s.must("GET", f"/vms/{id}")["status"] != "running" or not qemu(s, id) or qemu(s, id) != pid
    gone = None
    while time.time() - began < limit:
        if order(s, id, "true", 5)[0] == 0:
            return say(f"machine {id} obeys, {time.time() - began:.0f} s after it was waited for")
        if not pid or lost():
            gone = f"machine {id} is lost, {time.time() - began:.0f} s after it was waited for"
            break
        time.sleep(2)
    for what, f in (("Oxhive says", lambda: json.dumps(s.must("GET", f"/vms/{id}"))[:1500]), ("its process was", lambda: f"{pid}, and is {s.run('ps -o pid,etime,time,pcpu,rss,stat,wchan:20 -C qemu-system-x86')[1]}"),
                    ("the server", lambda: s.run("free -m; uptime; journalctl -k --no-pager | grep -iE 'out of memory|oom-kill|segfault' | tail -5")[1]),
                    ("its tasks", lambda: [t for t in s.must("GET", "/tasks") if t.get("vm") == id][:5]), ("its serial port", lambda: says(s, id)[-3000:])):
        try:
            say(f"{what}:", f())
        except Exception as e:
            say(f"{what}: it could not be asked: {e!r}")
    if gone:
        check(False, gone)
        raise RuntimeError(gone)
    raise RuntimeError(f"machine {id} runs, and in {limit} s it did not obey: the computer is slow, or its system does not start. Above is what it says")


def save_always(s, id):
    name, path = SAVERS[id]
    obeys(s, id)
    if name == "folder":
        code, said = order(s, id, "mountpoint -q /mnt || mount -t virtiofs shared /mnt")
        if code:
            raise RuntimeError(f"the folder: {said}")
    code, said = order(s, id, f"cat >/root/save.py <<'END'\n{SAVE}\nEND\nsetsid python3 /root/save.py {name} {path} >/root/save.log 2>&1 &\nsleep 4; cat /root/save.log")
    check(f"{name} 1" in said, f"machine {id} saves all the time in its {name}:", said.strip())


def pids(s, name):
    """Those whose program is that one of Oxhive, with their arguments."""
    rows = s.sh("ps -eo pid=,ppid=,args= ww").splitlines()
    return [(int(r.split()[0]), r.split(None, 2)[2]) for r in rows if r.split(None, 2)[2].split()[0].split("/")[-1] == name]


def the(s, name, word=""):
    """The one that serves, and not one that works for it."""
    found = [p for p, a in pids(s, name) if word in a]
    if len(found) != 1:
        raise RuntimeError(f"{name}: {pids(s, name)}")
    return found[0]


def another(s, name, word, pid):
    """Whether there is one in the place of `pid`. For an instant there is none."""
    found = [p for p, a in pids(s, name) if word in a]
    return len(found) == 1 and found != [pid]


def qemu(s, id):
    return s.sh(f"pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)' | head -1").strip()


def changes(text, since):
    """How long each thing did not answer after `since`, and whether it answers now."""
    down, state, first = {}, {}, {}
    for line in text.splitlines():
        t, name, now = line.split()
        t = float(t)
        if now == "0":
            first[name] = t
        elif name in first and t > since:
            down[name] = down.get(name, 0) + t - max(first.pop(name), since)
        state[name] = now == "1"
    return {n: (round(down.get(n, 0), 1), ok) for n, ok in state.items()}


def write_networks(s, v):
    s.must("PUT", "/networks", {"revision": v["revision"], "intent": v["intent"], "accept_risk": True})
    if p := s.must("GET", "/networks")["data"].get("pending"):
        s.must("POST", "/networks/confirm", {"id": p["id"]})


class Watched:
    """What is asked all the time in the first server."""

    def __init__(self, s, web, data, box):
        self.s, self.web, self.data = s, web, data
        s.sh("cat >/root/watch.py", input=WATCH)
        s.sh(f"systemd-run -q --unit=of-trial-watch -p StandardOutput=append:/root/watch.log python3 /root/watch.py {box}")
        web.run(f"cat >/root/talk.py <<'END'\n{TALK}\nEND\nsetsid python3 /root/talk.py {data.ip} >/root/talk.log 2>&1 &\nsleep 3")
        for id in SAVERS:
            save_always(s, id)
        self.machines = {i: qemu(s, i) for i in (100, 101, *SAVERS)}
        # What did not work before cannot show who notices.
        time.sleep(5)
        now = {n: ok for n, (_, ok) in self.since(0).items()}
        say("before anything is ended:", now)
        if set(now) != {"page", "container", "open", "new", "folder", "volume", "share"} or not all(now.values()):
            raise SystemExit(f"something does not work before anything is ended: {now}; {web.run('cat /root/talk.log')[1]}")

    def since(self, began):
        # The clock of the machine is not the one of its server.
        apart = float(self.web.run("date +%s.%N")[1]) - float(self.s.sh("date +%s.%N"))
        got = changes(self.s.sh("cat /root/watch.log"), began) | changes(self.web.run("cat /root/talk.log")[1], began + apart)
        for id, (name, _) in SAVERS.items():
            # First how long ago it saved for the last time, by its own clock: one that waits for ever writes no line.
            code, text = order(self.s, id, "python3 -c 'import time; print(time.time() - float(open(\"/run/beat\").read()), time.time())'; cat /root/save.log", 20)
            if code != 0:
                got[name] = (0, False)
                continue
            first, rest = text.split("\n", 1)
            old, now = map(float, first.split())
            apart = now - float(self.s.sh("date +%s.%N"))
            down, good = changes(rest, began + apart).get(name, (0, False))
            got[name] = (down, good and old < 5)
        return got

    def same(self):
        return all(qemu(self.s, i) == p for i, p in self.machines.items())


def ended(w, what, name, word="", signal="KILL", limit=120, quiet=20, meanwhile=None):
    """Ends one, waits for another in its place, and tells who noticed."""
    s = w.s
    pid = the(s, name, word)
    began = float(s.sh("date +%s.%N"))
    s.sh(f"kill -{signal} {pid}")
    seen = meanwhile and meanwhile()
    until(f"another {what}", lambda: another(s, name, word, pid), limit, 0.1)
    back = float(s.sh("date +%s.%N")) - began
    time.sleep(quiet)
    until("the page", lambda: s.api("GET", "/modules")[0] == 200, 120)
    got = w.since(began)
    row = {"ended": what, "back_after": round(back, 1), **{k: v[0] for k, v in got.items()}}
    table.append(row)
    say("TABLE", json.dumps(row))
    check(w.same(), what, "is ended: the machines are the same processes")
    check(got["open"] == (0, True) and got["new"][1], "their connection was not cut, and new ones are made:", got)
    check(got["container"][1] and got["page"][1], "and all answers in the end")
    for n, _ in SAVERS.values():
        check(got[n] == (0, True), what, "is ended: a machine goes on saving in its", n, got[n])
    if seen is not None:
        say("meanwhile:", seen)
    return got


# ---- The parts ----

def services(s, others, w):
    for what, name, word in (("the one that watches", "oxhive-watch", "serve"), ("capacity", "oxhive-advice", "serve"), ("the one that keeps copies of others", "oxhive-far", ""), ("the reader of the node", "oxhive-node", ""), ("the one of updates", "oxhive-update", "serve"), ("network drives", "oxhive-shares", "serve"), ("volumes", "oxhive-volumes", "serve"), ("folders of the node", "oxhive-folders", "serve"), ("networks", "oxhive-net", "serve"), ("containers", "oxhive-box", "serve")):
        got = ended(w, what, name, word)
        check(got["page"][0] == 0, "the page did not notice", what, got["page"])
        check(got["container"][0] == 0, "nor the container:", got["container"])
    got = ended(w, "the one of the machines", "oxhive-vm", "serve")
    check(got["container"][0] == 0, "the container did not notice the end of the one of the machines")
    got = ended(w, "the one that starts the services", "oxhive", "run")
    check(got["container"][0] == 0, "nor that of the one that starts them")
    # One that hangs is not one that ends.
    pid = the(s, "oxhive-vm", "serve")
    began = float(s.sh("date +%s.%N"))
    s.sh(f"kill -STOP {pid}")
    until("another in the place of the one that hangs", lambda: another(s, "oxhive-vm", "serve", pid), 180, 0.5)
    time.sleep(20)
    got = w.since(began)
    say("TABLE", json.dumps({"ended": "the one of the machines hangs", **{k: v[0] for k, v in got.items()}}))
    check(w.same() and got["open"] == (0, True) and got["page"][1], "one that hangs is changed for another, and the machines do not notice:", got)
    # All at once, and they stay closed.
    began = float(s.sh("date +%s.%N"))
    s.sh("systemctl stop oxhive oxhive-net oxhive-node oxhive-shares oxhive-volumes oxhive-folders oxhive-box")
    time.sleep(60)
    got = w.since(began)
    check(w.same() and got["open"] == (0, True), "a minute with everything stopped, and the machines go on talking:", got)
    check(not got["page"][1], "without a page")
    for n, _ in SAVERS.values():
        check(got[n] == (0, True), "and they go on saving in the", n, got[n])
    s.sh("systemctl start oxhive-net oxhive-node oxhive-shares oxhive-volumes oxhive-folders oxhive-box oxhive")
    until("the page", lambda: s.api("GET", "/modules")[0] == 200, 120)
    time.sleep(10)
    check(w.same() and w.since(began)["container"][1], "and it finds all of them again")


def borrowed(s, others, w):
    """What cannot be done while each one is not there, and the process of a folder."""
    s.sh("systemctl stop oxhive-volumes")
    status, v = s.task("POST", "/vms", {"id": 107, "settings": {"name": "no", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1, "location": "fast"}]})
    check(status >= 400 or v["state"] != "ok", "without the one of volumes, no volume is made:", status, str(v)[:300])
    s.sh("systemctl start oxhive-volumes")
    until("volumes are made again", lambda: s.task("POST", "/vms", {"id": 107, "settings": {"name": "yes", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1, "location": "fast"}]})[1].get("state") == "ok", 60, 3)
    s.must("DELETE", "/vms/107")

    # The process that a machine has for its folder.
    was, theirs = qemu(s, 104), pids(s, "virtiofsd")
    check(theirs, "the machine with a folder has a process for it:", theirs)
    began = float(s.sh("date +%s.%N"))
    for p, _ in theirs:
        s.run(f"kill -KILL {p}")
    time.sleep(20)
    got = w.since(began)
    check(not got["folder"][1], "without it, the machine cannot save in the folder:", got["folder"])
    check(qemu(s, 104) == was and order(s, 104, "echo it lives > /root/x && sync /root/x && cat /root/x")[0] == 0, "and it goes on, with its own disk")
    said = json.dumps(s.must("GET", "/vms/104/folders"))
    say("the page is told:", said[:800], json.dumps(s.must("GET", "/vms/104").get("folders"))[:400])
    check(got["open"] == (0, True) and got["volume"] == (0, True) and got["share"] == (0, True), "nobody else notices:", got)
    s.must("POST", "/vms/104/power/stop")
    s.must("POST", "/vms/104/power/start")
    save_always(s, 104)
    w.machines[104] = qemu(s, 104)
    check(True, "shut down and started, it has its folder again")


def machines(s, others, w):
    """The processes that belong to one machine."""
    say("those of a machine:", s.sh("ps -eo user:12=,args= ww | grep -E '[q]emu-system|[s]wtpm|[k]eep' | cut -c1-170"))
    # Its QEMU: that machine is off, and nobody else notices.
    before = {i: qemu(s, i) for i in (100, 101)}
    s.sh(f"kill -KILL {qemu(s, 103)}")
    until("it is off", lambda: s.must("GET", "/vms/103")["status"] != "running", 60)
    v = s.must("GET", "/vms/103")
    say("a machine whose QEMU ended:", v["status"], json.dumps({k: v[k] for k in v if "end" in k or "why" in k or "last" in k})[:600])
    check({i: qemu(s, i) for i in before} == before, "the others are as they were")
    time.sleep(10)
    check(running(s, 103) == 0, "and nobody starts it again: it was not protected")
    s.must("POST", "/vms/103/power/start")
    # It works in the folder of its machine, and says nothing of it in its arguments.
    pid = [p for p, _ in pids(s, "swtpm") if s.run(f"readlink /proc/{p}/cwd")[1].strip().endswith("/103")]
    check(len(pid) == 1, "it has a process for its TPM:", pid)
    s.sh(f"kill -KILL {pid[0]}")
    time.sleep(15)
    v = s.must("GET", "/vms/103")
    say("without the process of its TPM:", v["status"], "QEMUs:", running(s, 103), json.dumps(s.must("GET", "/vms/103").get("problems", ""))[:400])
    # What stays with a container.
    keep = [p for p, a in pids(s, "oxhive-box") if "keep" in a]
    check(keep, "the container has a small process of its own:", keep)
    began = float(s.sh("date +%s.%N"))
    s.sh(f"kill -KILL {keep[0]}")
    until("another one stays with it", lambda: [p for p, a in pids(s, "oxhive-box") if "keep" in a and p not in keep], 60)
    time.sleep(5)
    check(w.since(began)["container"] == (0, True), "and the container did not notice:", w.since(began)["container"])


def cluster(s, others, w):
    """With high availability it is not the same: whoever closes it for long ends the machines."""
    a, (b, c) = s, others
    a.all.cluster(a, b, c)
    a.all.pair(a, b, c)
    small_machine(a, 110, "protected")
    protect(a, 110)

    def armed():
        m = next((m for m in a.must("GET", "/ha")["ha"]["data"]["machines"] if m["id"] == 110), None)
        return m and m["could_start_on"]
    until("it is protected", armed, 200, 1)
    pid = qemu(a, 110)
    for name in ("oxhive-cluster", "oxhive-ha"):
        ended(w, name, name, "serve")
        check(qemu(a, 110) == pid, name, "is ended: the protected machine goes on, because another comes in time")
    until("it is protected again", armed, 120, 1)
    guard = [p for p, x in pids(a, "oxhive-vm") if " guard" in x and "110" in x] or [p for p, x in pids(a, "oxhive-vm") if " guard" in x]
    check(len(guard) == 1, "it has a guard:", guard, pids(a, "oxhive-vm"))
    a.sh(f"kill -KILL {guard[0]}")
    until("its machine ends with it", lambda: qemu(a, 110) != pid, 10, 0.1)
    check(True, "without its guard, a protected machine ends at once")
    began = time.time()
    until("somebody starts it again", lambda: sum(running(x, 110) for x in (a, b, c)) == 1, 120, 0.3)
    say(f"and it runs again after {time.time() - began:.0f} s in", [x.name for x in (a, b, c) if running(x, 110)])
    at = next(x for x in (a, b, c) if running(x, 110))
    until("it is protected again", armed, 120, 1)
    time.sleep(35)
    # Closed for good.
    began = time.time()
    at.sh("systemctl stop oxhive")
    until("it ends here", lambda: not running(at, 110), 60, 0.2)
    took = time.time() - began
    check(5 < took < 20, f"Oxhive is closed in its node, and it is ended after {took:.1f} s")
    until("and starts in another", lambda: any(running(x, 110) for x in (a, b, c) if x is not at), 90, 0.2)
    say(f"in another node after {time.time() - began:.1f} s")
    if at is a:
        check(w.same(), "the machines that are not protected went on")
    at.sh("systemctl start oxhive")


PARTS = [services, borrowed, machines, cluster]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    try:
        with Servers(["north", "south", "east"], image=A.image, disks={"north": [Disk("12G", name="pool")]}, memory={"north": 8192, None: 2048}, cpus={"north": 4, None: 1}, root_size="24G", work=A.work) as S:
            north, south, east = S
            S.install(A.deb)
            north.packages("nftables", "curl", "swtpm", "runc", "ovmf", "virtiofsd", "lvm2", "thin-provisioning-tools")
            S.need("curl", "ping", "nft", "swtpm", "runc", "lvcreate", "python3", "pgrep", on=[north], system=A.image)
            north.sh("systemctl enable --now oxhive-net oxhive-node oxhive-shares oxhive-box oxhive-update")
            until("its networks", lambda: north.must("GET", "/networks")["state"] == "ok", 90)
            until("its containers", lambda: north.must("GET", "/containers")["state"] == "ok", 90)
            v = north.must("GET", "/networks")["data"]
            v["intent"]["networks"].append({"name": "office", "kind": {"local": {"node": v["node"]}}, "cidrs": ["10.8.0.0/24"], "dhcp": {}})
            write_networks(north, v)
            image(north, A.image, OBEYS, f"{A.work}/inside")
            web, data = Inside(north, 100, "web", "office"), Inside(north, 101, "data", "office")
            for m in (web, data):
                m.start()
            for m in (web, data):
                if not m.ready():
                    raise SystemExit(f"{m.name} did not start")
            # Not before: a group forgets the machines that do not exist.
            v = north.must("GET", "/networks")["data"]
            v["intent"]["groups"] += [{"name": "callers", "vms": ["vm-100"]}, {"name": "data", "vms": ["vm-101"]}]
            v["intent"]["rules"] += [{"name": "sql", "from": {"group": "callers"}, "to": "data", "services": ["tcp/5432", "tcp/5433"]}]
            write_networks(north, v)
            for m in (web, data):
                m.serve()
            # A folder of the node, as in its chapter, a pool of LVM and a network drive.
            S.nfs(south, on=[north, south, east])
            north.sh(r"""mkdir -p /srv/shared && chown oxhive-folders /srv/shared
                cp /usr/share/doc/oxhive/folders.example.toml /etc/oxhive/folders.toml
                printf '\n[[folders]]\nname = "shared"\npath = "/srv/shared"\nwrite = true\n' >>/etc/oxhive/folders.toml
                /usr/lib/oxhive/oxhive-folders check
                pvcreate -qy /dev/disk/by-id/virtio-pool; vgcreate -q vg0 /dev/disk/by-id/virtio-pool; lvcreate -qy --type thin-pool -l 90%FREE -n thin vg0
                printf 'user = "oxhive"\n[[pools]]\nname = "fast"\nlvm = "vg0/thin"\n' >/etc/oxhive/volumes.toml
                /usr/lib/oxhive/oxhive-volumes check
                systemctl enable --now oxhive-folders oxhive-volumes""", 120)
            until("the pool is a location", lambda: north.task("POST", "/storage", {"name": "fast", "pool": "fast"})[0] in (202, 409), 90, 3)
            way = lambda id: [{"mode": "user", "forwards": [{"host": IN + id, "guest": 99}]}]
            machine(north, 104, "gallery", way(104), 384)
            north.must("PUT", "/vms/104/folders", {"folders": [{"name": "shared", "write": True}]})
            for id, name, location in ((105, "on-lvm", "fast"), (106, "on-nas", "nas")):
                bring(north, id, name, 384, locations=[location])
                north.must("PUT", f"/vms/{id}", north.must("GET", f"/vms/{id}")["settings"] | {"networks": way(id), "autostart": {}})
            for id in SAVERS:
                north.must("POST", f"/vms/{id}/power/start")
            # Before the others: one without a system takes a whole processor, and those three need it to start.
            for id in SAVERS:
                obeys(north, id)
            north.must("POST", "/vms", {"id": 103, "settings": {"name": "chip", "cores": 1, "memory_mib": 256, "firmware": "uefi", "tpm": True, "networks": []}, "disks": [{"size_gib": 1}]})
            north.must("POST", "/vms/103/power/start")
            north.must("POST", "/containers/images", {"reference": "docker.io/library/redis:7-alpine"}, 400)
            north.must("POST", "/containers", {"image": "docker.io/library/redis:7-alpine", "settings": {"name": "cache", "cpu": 50, "memory_mib": 128, "disk_gib": 1, "networks": [{"mode": "nat", "ports": [{"host": 16379, "guest": 6379}]}]}}, 200)
            (one,) = north.must("GET", "/containers")["data"]
            north.must("POST", f"/containers/{one['id']}/power/start")
            ping = lambda ip: north.run(f"timeout 3 bash -c 'exec 3<>/dev/tcp/{ip}/16379; printf \"PING\\r\\n\" >&3; head -c 5 <&3'", 10)[1]
            at = until("the container answers at its published port", lambda: next((i for i in ("127.0.0.1", north.ip) if "PONG" in ping(i)), None), 60)
            w = Watched(north, web, data, at)
            for part in PARTS:
                if part.__name__ not in only:
                    continue
                say(f"== {part.__name__}")
                try:
                    part(north, (south, east), w)
                except (Exception, SystemExit):
                    broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                    say("BROKE", broke[-1])
    except (Exception, SystemExit):
        broke.append(f"what the parts need was not ready, or the servers did not end: {traceback.format_exc()}")
        say("BROKE", broke[-1])
    for r in table:
        say("TABLE", json.dumps(r))
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
