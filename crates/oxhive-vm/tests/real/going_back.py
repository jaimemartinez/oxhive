#!/usr/bin/env python3
"""What this version writes is read by an earlier one: nothing is lost but what is new.

sudo unshare -n -m going_back.py NEW OLD USER

NEW and OLD are folders with oxhive-vm and oxhive-net. It runs in a network of its own, so it does not touch the one of
the computer. USER runs the machines and has to be able to open /dev/kvm.
"""
import glob, http.client, json, os, pwd, re, signal, socket, subprocess, sys, tempfile, time
from pathlib import Path

NEW, OLD, USER = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), sys.argv[3]
if os.readlink("/proc/self/ns/net") == os.readlink("/proc/1/ns/net"):
    sys.exit("Only in a network of its own: sudo unshare -n -m")
work, bad = Path(tempfile.mkdtemp(prefix="oxhive-going-back-")), 0
who = pwd.getpwnam(USER)
os.chmod(work, 0o755)
(work / "vm").mkdir(mode=0o700), (work / "net").mkdir(mode=0o700)
os.chown(work / "vm", who.pw_uid, who.pw_gid)
subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
# The one that there is shows the cards of the computer, and not of this network.
subprocess.run(["mount", "-t", "sysfs", "sysfs", "/sys"], check=True)


def say(ok, what, *more):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", what, *more, flush=True)


class Node:
    """Both programs of one version over the same folders."""

    def __init__(self, folder, name):
        self.cookie, self.name = None, name
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.log = open(work / f"{name}.log", "w")
        sock = work / "vm.sock"
        net = [f"{folder}/oxhive-net", "--data", str(work / "net"), "serve", "--listen", "127.0.0.1:0", "--node", "a", "--restore", "--vm-user", USER, "--vm-socket", str(sock)]
        vm = ["setpriv", "--reuid", str(who.pw_uid), "--regid", str(who.pw_gid), "--init-groups", "env", f"HOME={work}", f"OXHIVE_NET={sock}",
              f"{folder}/oxhive-vm", "--data", str(work / "vm"), "serve", "--listen", f"127.0.0.1:{self.port}"]
        self.net = subprocess.Popen(net, stdout=self.log, stderr=subprocess.STDOUT)
        for _ in range(100):
            if sock.exists():
                break
            time.sleep(0.1)
        self.vm = subprocess.Popen(vm, stdout=self.log, stderr=subprocess.STDOUT)
        global password
        for _ in range(200):
            found = re.search(r"Password: (\S+)", self.wrote())
            password = found[1] if found else password
            if password and self.call("POST", "/login", {"user": "admin", "password": password})[0] == 200:
                return
            time.sleep(0.2)
        self.end()
        sys.exit(f"{name} did not start:\n" + self.wrote())

    def wrote(self):
        return (work / f"{self.name}.log").read_text()

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            c.request(method, "/api" + path, body and json.dumps(body), {"x-oxhive": "1", "content-type": "application/json", **({"cookie": self.cookie} if self.cookie else {})})
            r = c.getresponse()
            text = r.read().decode()
        except OSError as e:
            return 0, str(e)
        self.cookie = (r.getheader("set-cookie") or self.cookie or "").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def task(self, method, path, body=None):
        s, v = self.call(method, path, body)
        assert s == 202, (path, s, v)
        while True:
            t = self.call("GET", f"/tasks/{v['task']}")[1]
            if t["state"] != "running":
                assert t["state"] == "ok", t
                return
            time.sleep(0.1)

    def end(self):
        for p in (self.vm, self.net):
            p.terminate()
        for p in (self.vm, self.net):
            p.wait(30)
        (work / "vm.sock").unlink(missing_ok=True)


def runs():
    try:
        os.kill(json.loads((work / "vm/vms/100/runtime.json").read_text())["pid"], 0)
        return True
    except (OSError, ValueError):
        return False


def pid():
    return json.loads((work / "vm/vms/100/runtime.json").read_text())["pid"]


def status(node):
    """Of the machine 100, once the server that has just started has spoken with it: until then it says that it does not know."""
    for i in range(100):
        now = node.call("GET", "/vms/100")[1]["status"]
        if now != "unknown":
            return now, f"after {i / 10:.1f} s"
        time.sleep(0.1)
    return now, "after 10 s"


def links():
    return sorted(l["ifname"] for l in json.loads(subprocess.run(["ip", "-j", "link"], capture_output=True, text=True).stdout or "[]") if l.get("ifname") != "lo")


def declare(node, change):
    state = node.call("GET", "/networks")[1]
    assert state["state"] == "ok", state
    intent = state["data"]["intent"]
    change(intent)
    node.task("PUT", "/networks", {"revision": state["data"]["revision"], "intent": intent, "accept_risk": False})
    waits = node.call("GET", "/networks")[1]["data"].get("pending")
    if waits:
        node.task("POST", "/networks/confirm", {"id": waits["id"]})


password = None
FIRST = {"importance": "background", "cpu_limit": 150}
WEB = {"name": "web", "address": "198.51.100.50", "port": 80, "to_port": 8080, "to": "webs"}
RUNS = {"disk_limit": 200, "disk_operations": 5000, "network_limit": 100}
# With a guarantee it does not start here, where nobody hands over a control group.
LATER = {**RUNS, "cpu_guaranteed": 10, "memory_guaranteed": 32, "connection_limit": 5000}
new = Node(NEW, "new")
try:
    declare(new, lambda i: i.update(networks=[{"name": "lan", "kind": {"local": {"node": "a"}}, "cidrs": ["198.51.100.0/24"], "dhcp": {}}]))
    card = {"mode": "named", "network": "lan", "addresses": [], "any_address": False, "dhcp_server": False}
    settings = {"name": "limited", "cores": 1, "memory_mib": 64, "networks": [card], "resources": {**FIRST, **RUNS}}
    new.task("POST", "/vms", {"id": 100, "settings": settings, "disks": [{"size_gib": 1}]})
    # Another one, that only has what is new, and has more waiting for its next start.
    new.task("POST", "/vms", {"id": 101, "settings": {**settings, "name": "only-new", "networks": [], "resources": LATER}, "disks": []})
    # And a service among several machines, that no earlier version knows either.
    def share(intent):
        intent["groups"] = [{"name": "webs", "vms": ["vm-100"]}]
        intent["networks"][0]["fronts"] = [WEB]
    declare(new, share)
    new.task("POST", "/vms/100/power/start")
    time.sleep(3)
    made = links()
    print("made", made, flush=True)
    say(len(made) >= 2, "its network and its card are there")
    first = pid()
    new.end()
    text = (work / "net/applied.json").read_text()
    say('"limits"' in text, "the limit of the card was written")
    say((work / "net/fronts.json").exists() and '"fronts"' not in text, "and the service in a file of its own")

    old = Node(OLD, "old")
    try:
        s, all_ = old.call("GET", "/vms")
        got = {v["id"]: v for v in all_} if s == 200 else {}
        say(set(got) == {100, 101}, "the earlier version has the machines", s, sorted(got) or all_)
        if set(got) == {100, 101}:
            now = status(old)
            say(now[0] == "running" and runs() and pid() == first, "the one that ran goes on, and it is the same", *now)
            mine = {k: v for k, v in (got[100]["settings"].get("resources") or {}).items() if v is not None}
            say(mine == FIRST, "with what that version knows of its limits", mine)
        net = old.call("GET", "/networks")[1]
        say(net["state"] == "ok" and [n["name"] for n in net["data"]["intent"]["networks"]] == ["lan"], "and the networks", net if net["state"] != "ok" else "")
        old.task("POST", "/vms/100/power/stop")
    finally:
        old.end()
    # The node starts again: there is nothing of what was made.
    for l in links():
        subprocess.run(["ip", "link", "del", l], capture_output=True)
    subprocess.run(["nft", "flush", "ruleset"])
    say(links() == [], "nothing is left before it starts again", links())
    old = Node(OLD, "old-again")
    try:
        time.sleep(1)
        say(any(l in made for l in links()), "the earlier version puts the network back", links())
        old.task("POST", "/vms/100/power/start")
        time.sleep(2)
        say(old.call("GET", "/vms/100")[1]["status"] == "running", "and its machine starts")
        s = old.call("GET", "/vms/100")[1]["settings"]
        old.task("PUT", "/vms/100", {**s, "note": "written by the earlier version"})
        first = pid()
    finally:
        old.end()
    new = Node(NEW, "new-again")
    a, b = (new.call("GET", f"/vms/{i}")[1]["settings"].get("resources") or {} for i in (100, 101))
    clean = lambda r: {k: v for k, v in r.items() if v is not None and (k, v) != ("importance", "normal")}
    say(clean(a) == FIRST, "forward again: the one that the earlier version wrote has lost only what is new", clean(a))
    say(clean(b) == LATER, "and the one that it did not touch has everything", clean(b))
    now = status(new)
    say(now[0] == "running" and pid() == first, "nothing was stopped", *now)
    net = new.call("GET", "/networks")[1]
    intent = net["data"]["intent"] if net["state"] == "ok" else {}
    back = [{k: f.get(k) for k in WEB} for n in intent.get("networks", []) for f in n.get("fronts", [])]
    say(back == [WEB] and not intent.get("broken"), "and the service is back whole", back, intent.get("broken") or net if back != [WEB] else "")
finally:
    try:
        new.call("POST", "/vms/100/power/stop")
        time.sleep(2)
    finally:
        new.end()
        if runs():
            os.kill(json.loads((work / "vm/vms/100/runtime.json").read_text())["pid"], signal.SIGKILL)
for f in sorted(glob.glob(str(work / "*.log"))):
    lines = [l for l in Path(f).read_text().splitlines() if l.strip() and "Password" not in l]
    print("==", os.path.basename(f), *lines[-6:], sep="\n   ")
subprocess.run(["rm", "-rf", str(work)])
print(bad, "failed")
sys.exit(1 if bad else 0)
