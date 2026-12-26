#!/usr/bin/env python3
"""High availability with separate servers: three nodes, each one with its own kernel, drives and network, and a fourth
server with the network drive where their machines are. See `servers.py` for how they are made, and docs/HA.md for
what has to happen.

    sudo packaging/trial/ha.py --throwaway --image debian-13-generic-amd64.qcow2 --deb FILE GROUP [--only CASE ...]

Each machine writes all the time to its disk, notices if somebody else does, and counts how many times it started. From
outside, it is looked at five times a second which processors of which machines run in each server, also while a case
waits: two that run at once are a failure wherever they are seen. At the end there are the figures.

Cutting the power is killing the QEMU of the server. What it had sent to be written is then not lost, as it could be with a real drive.
"""
import argparse, base64, collections, json, os, re, struct, subprocess, sys, threading, time

from servers import HERE, PAIR_PORT, SHARES, Disk, Failed, Servers, check, failed, host, protect, say, small_machine, together, until

figures = []
CGROUP = "/sys/fs/cgroup/system.slice/oxhive.service/manager"


def figure(what, seen, says=""):
    say("     ", what, "|", seen, "|", says)
    figures.append((what, seen, says))


# ---- What is seen from outside ----

# Runs in each server. Its lines: its clocks, and of each machine the process, what its processors worked and its deadline.
AGENT = r"""
import json, os, socket, time
known, turn, until = {}, 0, {}
def ask(id):
    try:
        s = socket.socket(socket.AF_UNIX); s.settimeout(0.5)
        s.connect(f"/var/lib/oxhive/vms/{id}/guard.sock"); s.sendall(b'{"ask":"status"}\n')
        v = json.loads(s.makefile().readline()); s.close()
        return v["pid"], v["until"] / 1000
    except (OSError, ValueError, KeyError):
        return None
while True:
    began, out = time.monotonic(), []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            head, _, rest = open(f"/proc/{p}/stat").read().rpartition(")")
            if "(qemu-system" not in head or rest.split()[0] in "ZX":
                continue
            key = p, rest.split()[19]
            if key not in known:
                c = open(f"/proc/{p}/cmdline").read().split("\0")
                name = c[c.index("-name") + 1] if "-name" in c else ""
                known[key] = (int(name[7:]) if name[:7] == "oxhive-" and name[7:].isdigit() else None, "-incoming" in c)
            id, incoming = known[key]
            if id is None:
                continue
            work = 0
            for t in os.listdir(f"/proc/{p}/task"):
                if open(f"/proc/{p}/task/{t}/comm").read().startswith(("CPU ", "ALL CPUs")):
                    work += int(open(f"/proc/{p}/task/{t}/schedstat").read().split()[0])
            if turn % 5 == 0:
                until[id] = ask(id)
            u = until.get(id)
            out.append([id, int(p), work, incoming, u[1] if u and u[0] == int(p) else None])
        except (OSError, IndexError):
            pass
    turn += 1
    print(json.dumps([began, time.clock_gettime(time.CLOCK_BOOTTIME), out]), flush=True)
    time.sleep(max(0.02, 0.2 - (time.monotonic() - began)))
"""


class Watch:
    """Never two that run. The clock of each server is put on the one of the computer by the line that came soonest."""
    BOOTING = 20_000_000    # What the processors of one that waits for a move may work, in ns
    TWO = 0.8               # Seconds in 5. A move that ends between two looks seems to be on both sides for less

    def __init__(self, nodes):
        self.nodes, self.ended, self.two = nodes, False, []
        self.last, self.offset, self.lines = {}, {}, collections.Counter()
        self.spans = collections.defaultdict(lambda: collections.deque(maxlen=60))
        self.both = collections.defaultdict(lambda: collections.deque(maxlen=200))
        self.runs = collections.defaultdict(list)       # id: [server, pid, from, to]
        self.leases = collections.defaultdict(list)     # id: (when, server, pid, deadline, left)
        self.lock = threading.Lock()
        for n in nodes:
            threading.Thread(target=self.follow, args=(n,), daemon=True).start()

    def follow(self, n):
        code = base64.b64encode(AGENT.encode()).decode()
        while not self.ended:
            if n.on:
                p = subprocess.Popen([*n._ssh(), f"exec choom -n -1000 -- python3 -u -c \"$(echo {code} | base64 -d)\""], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
                for line in p.stdout:
                    try:
                        self.take(n, json.loads(line), time.time())
                    except ValueError:
                        break
                p.kill()
                p.wait()
            self.slept(n)
            time.sleep(0.3)

    def slept(self, n):
        """It began again, or its clock stood still: what was known of it does not count any more."""
        with self.lock:
            self.offset.pop(n, None), self.last.pop(n, None)

    def take(self, n, line, now):
        mono, boot, there = line
        with self.lock:
            self.lines[n] += 1
            self.offset[n] = min(self.offset.get(n, 1e18), now - mono)
            at, before = mono + self.offset[n], self.last.get(n)
            self.last[n] = (at, {pid: work for _, pid, work, _, _ in there}, {id: pid for id, pid, *_ in there})
            for id, pid, work, incoming, deadline in there:
                if deadline is not None:
                    l = self.leases[id]
                    if not l or l[-1][1:4] != (n, pid, deadline):
                        l.append((at, n, pid, deadline, deadline - boot))
                if not before or work <= before[1].get(pid, 0) or incoming and work < self.BOOTING:
                    continue
                span = (before[0], at)
                self.spans[id, n].append(span)
                mine = next((r for r in reversed(self.runs[id]) if r[0] is n and r[1] == pid), None)
                if mine and span[0] - mine[3] < 3:
                    mine[3] = at
                else:
                    self.runs[id].append([n, pid, *span])
                both = self.both[id]
                for o in self.nodes:
                    if o is not n:
                        both.extend((at, over) for a, b in self.spans[id, o] if (over := min(b, at) - max(a, span[0])) > 0)
                if (over := sum(o for t, o in both if t > at - 5)) > self.TWO:
                    self.two.append((id, n.name, round(at, 1), round(over, 2)))
                    both.clear()

    def where(self, id, within=1.5):
        """The server where it runs now."""
        with self.lock:
            l = [r for r in self.runs[id] if time.time() - r[3] < within]
        return max(l, key=lambda r: r[3])[0] if l else None

    def pid(self, id, n):
        with self.lock:
            return self.last[n][2].get(id) if n in self.last else None

    def began(self, id, since, not_on=None):
        """When its processors began to run, after that moment."""
        with self.lock:
            return next((r[2] for r in self.runs[id] if r[2] > since and r[0] is not not_on), None)

    def stopped(self, id, n):
        """When they ran there for the last time."""
        with self.lock:
            return max((r[3] for r in self.runs[id] if r[0] is n), default=0)

    def left(self, id, since):
        """The least that was left of its deadline just before it was moved."""
        with self.lock:
            l = [x for x in self.leases[id] if x[0] > since - 15]
        return min((a[3] - (b[3] - b[4]) for a, b in zip(l, l[1:]) if b[0] > since and a[1:3] == b[1:3]), default=None)

    def renewed(self, id, since):
        with self.lock:
            l = self.leases[id][-20:]
        return next((b[0] for a, b in zip(l, l[1:]) if b[0] > since and a[1:3] == b[1:3]), None)

    def fine(self):
        two, self.two = self.two, []
        check(not two, "never two that run at once", *two[:3])


# ---- What a person sees ----

def seconds(v):
    return "never renewed" if v is None else f"{v:.1f} s"


def status(n):
    v = n.must("GET", "/ha")["ha"]
    if v["state"] != "ok":
        raise Failed(f"{n.name}: {v}")
    return v["data"]


def protected(id):
    m = next((m for m in status(next(n for n in nodes if n.on))["machines"] if m["id"] == id), None)
    return m if m and m["armed"] and m["running"] else None


def consensus(n):
    v = n.must("GET", "/cluster")
    return v.get("data", v)


def leader():
    v = consensus(next(n for n in nodes if n.on))
    return S[next(n["name"] for n in v["nodes"] if n["id"] == v["leader"])]


def lead(good):
    """Somebody that is as asked leads: the consensus of the one that does is restarted until then."""
    end = time.time() + 600
    while time.time() < end:
        try:
            if good(l := leader()):
                return l
            l.run("pkill -9 -x oxhive-cluster")
        except (Failed, StopIteration):
            pass
        time.sleep(20)
    raise Failed("nobody else leads")


def services(n):
    """What its supervisor says, also when the page does not answer."""
    return json.loads(n.sh("python3 -c 'import urllib.request as u; print(u.urlopen(\"http://127.0.0.1:8090/status\", timeout=5).read().decode())'", 20))["modules"]


def sectors(id):
    """What its guest wrote, read in the server of the drive: which start this is, its writes, all its starts, and whether
    it noticed another one."""
    out = store.sh(f"qemu-io -r -U -f qcow2 -c 'read -v 512 1536' {disk_of[id]}", 30)
    b = bytes.fromhex("".join(re.findall(r"^[0-9a-f]+: +((?:[0-9a-f]{2} ){16})", out, re.M)).replace(" ", ""))
    if len(b) != 1536:
        raise Failed(out[-500:])
    return (*struct.unpack("<II", b[:8]), struct.unpack("<I", b[512:516])[0], struct.unpack("<I", b[1024:1028])[0])


def starts(id):
    return sectors(id)[2]


def writes(id):
    a = sectors(id)
    time.sleep(1.5)
    return sectors(id) != a


def text(n, content, there):
    n.sh(f"cat >{there}", input=content)


def make(n, id, name, guarded=True):
    small_machine(n, id, name)
    disk_of[id] = store.sh(f"find {SHARES}/nas/ -name '{name}-0-*.qcow2'")
    until(f"{name} writes", lambda: writes(id))
    if guarded:
        protect(n, id, 0)
        until(f"{id} is protected", lambda: protected(id))


def drop(n, id):
    n.must("POST", f"/vms/{id}/power/stop")
    n.must("DELETE", f"/vms/{id}")


def settle(*ids, others=1, limit=1500):
    """Everything is well, and each machine could start on another node. One that was away is given nothing until it has been
    back for a while, longer each time."""
    began = time.time()
    S.wait_cluster(*nodes, limit=300)
    for id in ids or machines:
        until(f"{id} is protected, and could start elsewhere", lambda: (m := protected(id)) and len(m["could_start_on"]) >= others, limit, 2)
        until(f"{id} is on one node only", lambda: [any(v["id"] == id for v in n.must("GET", "/vms")) for n in nodes].count(True) == 1, 120, 2)
        until(f"{id} writes", lambda: writes(id))
    say(f"  all is well after {time.time() - began:.0f} s")


def elsewhere(id, n, since, before, limit=300):
    """It runs on another node, and started once: how long after that moment."""
    at = until(f"{id} runs elsewhere", lambda: watch.began(id, since, n), limit, 0.2) - since
    until(f"{id} writes", lambda: writes(id))
    check(starts(id) == before + 1, f"machine {id} started {starts(id) - before} times")
    return at


def once(expected):
    """Nothing changes later either."""
    time.sleep(20)
    now = {id: starts(id) for id in expected}
    check(now == expected, "none starts again later", expected, now)


# ---- Power ----

def node_power():
    """The node of a machine loses its power."""
    n, before, since = watch.where(100), starts(100), time.time()
    n.cut_power()
    took = elsewhere(100, n, since, before)
    figure("A node loses its power: its machine runs on another", f"{took:.1f} s", "20 to 23 s without a network drive, and the lock of an NFS server lasts 90 s")
    check(20 < took < 130, f"after {took:.1f} s")
    n.start()
    once({100: before + 1})


def leader_power():
    """The leader loses its power, and a machine that runs on another node does not notice."""
    l = lead(lambda l: l is not watch.where(100))
    settle(100)
    n, before = watch.where(100), starts(100)
    pid, since = watch.pid(100, n), time.time()
    l.cut_power()
    time.sleep(45)
    left = watch.left(100, since)
    figure("The leader loses its power: least that was left of a lease on another node", seconds(left), "8.4 s, killing only the consensus")
    check(watch.pid(100, n) == pid and starts(100) == before, "the machine does not notice")
    l.start()


def everything(those, what):
    where, before = {id: watch.where(id) for id in machines}, {id: starts(id) for id in machines}
    S.cut_power(*those)
    time.sleep(5)
    for x in those:
        x.begin()
    on = time.time()
    together(lambda x: x.wait(), those)
    for id in machines:
        at = until(f"{id} runs", lambda: watch.began(id, on), 400) - on
        figure(f"{what}: machine {id}, from {where[id]} to {watch.where(id)}, since it is back", f"{at:.1f} s", "7 to 21 s without a network drive nor booting the servers")
    settle()
    once({id: n + 1 for id, n in before.items()})


def power_of_nodes():
    """The three nodes lose their power at once. The network drive goes on."""
    everything(nodes, "Power is cut in the three nodes")


def power_of_all():
    """Also the network drive."""
    everything([*nodes, store], "Power is cut everywhere")


def servers_closed():
    """Oxhive is closed on a node and stays closed: the guard ends the machine in time, by itself."""
    n, before, since = watch.where(100), starts(100), time.time()
    n.sh("systemctl stop oxhive", 90)
    took = elsewhere(100, n, since, before)
    end = watch.stopped(100, n) - since
    figure("Oxhive is closed on a node: its machine ends", f"{end:.1f} s", "12 to 17 s")
    figure("and runs on another", f"{took:.1f} s", "20.5 s")
    check(10 < end < 21 and took > end, "the first one had ended")
    check(took < 45, "it does not wait for the lock of the drive, which its node gave back")
    n.sh("systemctl start oxhive", 60)
    once({100: before + 1})


def package_again():
    """The package is installed again, as an upgrade does. Later, all the servers of the node are killed at once."""
    for what, command in (("The package is installed again", "DEBIAN_FRONTEND=noninteractive apt-get install -qy --reinstall /root/oxhive.deb"), ("All the servers of a node are killed", f"echo 1 >{CGROUP}/cgroup.kill")):
        settle()
        n, before = watch.where(100), starts(100)
        pid, since = watch.pid(100, n), time.time()
        n.sh(command, 180)
        time.sleep(40)
        figure(f"{what}: least that was left of the lease", seconds(watch.left(100, since)), "11.9 s")
        check(watch.pid(100, n) == pid and starts(100) == before and writes(100), "the machine does not notice")


def in_order():
    """The node is switched off in order."""
    n, before, since = watch.where(100), starts(100), time.time()
    n.shut_down()
    took = elsewhere(100, n, since, before)
    figure("A node is switched off in order: its machine is off", f"{watch.stopped(100, n) - since:.1f} s", "13 s")
    figure("and runs on another", f"{took:.1f} s", "21 s")
    check(took < 60, "it does not wait for the lock of the drive")
    n.start()
    once({100: before + 1})


# ---- Network ----

def pairs(change):
    for i, j in ((0, 1), (0, 2), (1, 2)):
        change(nodes[i], nodes[j])


def cut_from_nodes():
    """A node does not reach the others, but it does reach the drive: only the lease keeps two from running."""
    n, before = watch.where(100), starts(100)
    make(n, 200, "loose", guarded=False)
    loose, others, since = watch.pid(200, n), [o for o in nodes if o is not n], time.time()
    for o in others:
        S.cut_between(n, o)
    took = elsewhere(100, n, since, before)
    end = watch.stopped(100, n) - since
    figure("A node does not reach the others: its machine ends", f"{end:.1f} s", "17 s after its last renewal")
    figure("and runs on another", f"{took:.1f} s", "22 s after it")
    check(10 < end < 19 and took - end > 1, f"{took - end:.1f} s between one and the other")
    check(watch.pid(200, n) == loose and writes(200), "the one without protection goes on there")
    time.sleep(20)
    for o in others:
        S.mend_between(n, o)
    back = time.time()
    until("it is given something again", lambda: n.name in protected(100)["could_start_on"], 1200, 1)
    figure("It is back: until it is given something", f"{time.time() - back:.0f} s", "60 s the first time")
    check(time.time() - back > 55, "not before a minute")
    once({100: before + 1})
    drop(n, 200)


def cut_from_all(cut, mend, what):
    n, before = watch.where(100), starts(100)
    pid, since = watch.pid(100, n), time.time()
    cut(n)
    took = elsewhere(100, n, since, before)
    figure(f"{what}, also from the drive: its machine runs for the last time", f"{watch.stopped(100, n) - since:.1f} s", "17 s after its last renewal")
    figure("Its process, once the other one runs", "is still there" if watch.pid(100, n) == pid else "is gone", "it may not end while the drive does not answer")
    figure("It runs on another", f"{took:.1f} s", "the lock of an NFS server lasts 90 s")
    mend(n)
    once({100: before + 1})
    check(watch.pid(100, n) != pid and not watch.stopped(100, n) > since + 60, "the old one does not run again")


def cut_whole():
    """Nothing goes in or out of a node, and it is not told."""
    cut_from_all(lambda n: n.cut_wire(), lambda n: n.mend_wire(), "A node is cut off")


def cable_out():
    """Its card says that it has no cable."""
    cut_from_all(lambda n: n.pull_cable(), lambda n: n.put_cable(), "The cable of a node is out")


def cut_from_leader():
    """One wire only: the node of the machine and the leader do not reach each other, and the third one reaches both."""
    l = lead(lambda l: l is not watch.where(100))
    settle(100)
    n, before = watch.where(100), starts(100)
    S.cut_between(n, l)
    time.sleep(120)
    now, again = watch.where(100), starts(100) - before
    figure("The node of a machine and the leader do not reach each other", f"after 2 minutes it runs on {'its node' if now is n else now}, and started {again} times", "")
    check(now and again <= 1, "it runs, and started once at the most")
    S.mend_between(n, l)
    once({100: before + again})


def no_majority():
    """No node reaches another, and all of them reach the drive."""
    before, n = {id: starts(id) for id in machines}, watch.where(100)
    make(n, 201, "alone", guarded=False)
    loose, since = watch.pid(201, n), time.time()
    pairs(S.cut_between)
    until("the protected ones end", lambda: not any(watch.where(id) for id in machines), 40, 0.2)
    figure("No node reaches another: the last protected machine ends", f"{max(watch.stopped(id, x) for id in machines for x in nodes) - since:.1f} s", "17 s after its last renewal")
    time.sleep(30)
    check(not any(watch.where(id) for id in machines), "they stay off")
    check(watch.pid(201, n) == loose and writes(201), "the one without protection goes on")
    say("  asked by hand:", n.api("POST", "/vms/100/power/start"))
    time.sleep(5)
    check(not watch.where(100), "nor does it start by hand")
    pairs(S.mend_between)
    back = time.time()
    for id in machines:
        figure(f"The network is back: machine {id} runs", f"{until(f'{id} runs again', lambda: watch.began(id, back), 300) - back:.1f} s", "")
    settle()
    once({id: b + 1 for id, b in before.items()})
    drop(n, 201)


# ---- A node that sleeps ----

def asleep(sleep, wake, what):
    n, before, since = watch.where(100), starts(100), time.time()
    sleep(n)
    took = elsewhere(100, n, since, before)
    figure(f"{what}: its machine runs on another", f"{took:.1f} s", "the lock of an NFS server lasts 90 s")
    watch.slept(n)
    awake = time.time()
    wake(n)
    until("it answers", lambda: n.run("true", 10)[0] == 0, 90)
    time.sleep(25)
    figure("It wakes up: the old one still runs for", f"{max(0, watch.stopped(100, n) - awake):.1f} s", "an instant")
    check(not watch.pid(100, n), "the old one has ended")
    check(sectors(100)[3] == 0, "it did not write on the disk")
    once({100: before + 1})


def suspended():
    """To memory, asked from inside."""
    asleep(lambda n: n.suspend(), lambda n: n.wake(), "A node is suspended")


def frozen():
    """As when a hypervisor pauses a node that is a machine of it: the clocks of the node stand still too."""
    asleep(lambda n: n.freeze(), lambda n: n.thaw(), "A node is paused by its hypervisor")


# ---- What a person does ----

def accepted(p, power=False, **more):
    """What a person who accepts all of a plan sends. The guests of here do not listen to who asks them to shut down."""
    return {"plan": p["id"], "accept_risk": True, "accept_stops": bool(p["stops"]), "accept_power_cut": [m["id"] for m in p["stops"]] if power else [], **more}


def empty(n):
    def begin():
        code, p = n.api("POST", "/ha/plan")
        if code != 200 or p["blockers"] or p["undecided"]:
            raise Failed(str(p if code != 200 else p["blockers"] or p["undecided"]))
        say("  plan:", [x["text"] for x in p["steps"]], p["risks"], p["warnings"])
        return n.api("POST", "/ha/maintenance", accepted(p, power=True))[0] == 204 and p
    p, since = until("maintenance begins", begin, 180, 2), time.time()
    until("the node is empty", lambda: (d := status(n))["maintenance"][str(d["node"])]["phase"] == "ready", 400)
    return p, time.time() - since


def full(n):
    until("maintenance ends", lambda: n.api("DELETE", f"/ha/maintenance/{status(n)['node']}")[0] in (200, 204) and status(n)["maintenance"] == {}, 90)


def maintenance():
    """Its machines move without stopping, the node is switched off as the page says, and it comes back."""
    settle(others=2)
    n, before = watch.where(100), {id: starts(id) for id in machines}
    p, took = empty(n)
    figure("Maintenance: the node is empty, with its machines moved while they run", f"{took:.1f} s", "")
    check(all(x["how"] == "live" for x in p["steps"]), "all of them without stopping")
    check(not any(watch.where(id) in (n, None) for id in machines), "none is left there, and all run")
    n.shut_down()
    n.start()
    S.wait_cluster(*nodes)
    full(n)
    once(before)


def maintenance_off():
    """The nodes do not know each other, so the machines cannot move while they run."""
    n = watch.where(100)
    here = [id for id in machines if watch.where(id) is n]
    before = {id: starts(id) for id in here}
    for o in nodes:
        if o is not n:
            n.must("DELETE", f"/nodes/{o.must('GET', '/nodes')['fingerprint']}")
    try:
        _, took = empty(n)
        for id in here:
            until(f"{id} runs elsewhere", lambda: watch.where(id) not in (None, n))
        figure("Maintenance with machines that are switched off to move", f"{took:.1f} s", "9 s")
        once({id: b + 1 for id, b in before.items()})
        full(n)
    finally:
        S.pair(*nodes)


def upkeep(n):
    d = status(n)
    return d["maintenance"].get(str(d["node"]))


def will_not_shut_down():
    """The machine can only leave by stopping, and its guest does not listen to who asks it to shut down. Its power is cut only
    if somebody says so of it."""
    n, before = watch.where(100), starts(100)
    pid = watch.pid(100, n)
    for o in nodes:
        if o is not n:
            n.must("DELETE", f"/nodes/{o.must('GET', '/nodes')['fingerprint']}")
    try:
        def ask():
            code, p = n.api("POST", "/ha/plan")
            return code == 200 and not p["blockers"] and not p["undecided"] and p
        p = until("a plan", ask, 180, 2)
        say("  plan:", json.dumps(p))
        check([m["id"] for m in p["stops"]] == [100] and p["summary"].startswith("1 machine is shut down") and "(100)" in p["summary"], "the plan says first which one stops:", p["summary"])
        code, v = n.api("POST", "/ha/maintenance", accepted(p, accept_stops=False))
        check(code == 409 and "accept_stops" in str(v) and "(100)" in str(v), "without its own yes it is refused:", code, v)
        since = time.time()
        until("maintenance begins", lambda: n.api("POST", "/ha/maintenance", accepted(ask()))[0] == 204, 90, 2)
        until("it is said that it does not shut down", lambda: (m := upkeep(n))["waits"] == 100 and "has not done it" in m["note"], 180)
        figure("A guest that does not listen is asked to shut down: until it is said that it does not do it", f"{time.time() - since:.0f} s", "90 s after it was asked")
        time.sleep(60)
        check(watch.pid(100, n) == pid and writes(100) and starts(100) == before, "it goes on running, and nobody else starts it:", upkeep(n)["note"])
        full(n)
        until("it is said why it stays", lambda: "accepted to cut its power" in next(m for m in status(n)["machines"] if m["id"] == 100)["record"]["note"], 60)
        check(watch.pid(100, n) == pid and starts(100) == before, "the maintenance ends, and it stays where it was")
        settle(100)
        until("maintenance begins again", lambda: (p := ask()) and n.api("POST", "/ha/maintenance", accepted(p))[0] == 204, 180, 2)
        until("it waits again", lambda: upkeep(n)["waits"] == 100 and "has not done it" in upkeep(n)["note"], 180)
        me = status(n)["node"]
        code, v = n.api("POST", f"/ha/maintenance/{me}/restart", {"machine": 100})
        check(code == 409 and "accept_power_cut" in str(v), "it was already asked:", code, v)
        since = time.time()
        until("its power is cut", lambda: n.api("POST", f"/ha/maintenance/{me}/restart", {"machine": 100, "accept_power_cut": True})[0] in (200, 204), 60)
        figure("Somebody accepts that its power is cut: it runs on another node", f"{elsewhere(100, n, since, before):.1f} s", "")
        full(n)
        once({100: before + 1})
    finally:
        S.pair(*nodes)


def answers_late(n):
    """What it says to the other nodes about moving a machine takes six seconds to leave, always. The cluster and the drive do not notice."""
    n.sh(f"""D=$(ip -o route get {store.ip} | grep -o 'dev [^ ]*' | cut -d' ' -f2)
tc qdisc add dev $D root handle 1: prio && tc qdisc add dev $D parent 1:3 handle 30: netem delay 6000ms limit 100000
tc filter add dev $D parent 1: protocol ip prio 1 u32 match ip sport {PAIR_PORT} 0xffff flowid 1:3""")


def answers_soon(n):
    n.run(f"tc qdisc del dev $(ip -o route get {store.ip} | grep -o 'dev [^ ]*' | cut -d' ' -f2) root")


def late_answers():
    """One node answers late every time, and then all of them: nothing is shut down because of that."""
    settle(others=2)
    n = watch.where(100)
    others, before = [o for o in nodes if o is not n], {id: starts(id) for id in machines}
    pids = {id: watch.pid(id, watch.where(id)) for id in machines}
    try:
        answers_late(others[0])
        for turn in range(5):
            code, p = n.api("POST", "/ha/plan", limit=60)
            say("  plan:", code, json.dumps(p))
            check(code == 200 and not p["stops"] and not p["undecided"] and all(s["how"] == "live" for s in p["steps"]), "one is late: all move without stopping, to the other one")
            time.sleep(10)
        answers_late(others[1])
        time.sleep(70)
        for turn in range(10):
            code, p = n.api("POST", "/ha/plan", limit=60)
            say("  plan:", code, json.dumps(p))
            check(code == 200 and not p["stops"] and any(d["id"] == 100 and "not known since" in d["text"] for d in p["undecided"]), "all are late: it is not known, and nothing stops")
            code, v = n.api("POST", "/ha/maintenance", accepted(p, power=True))
            check(code == 409, "and it does not begin:", code, v)
        def begin():
            code, p = n.api("POST", "/ha/plan", limit=60)
            return code == 200 and p["undecided"] and n.api("POST", "/ha/maintenance", accepted(p, leave=[d["id"] for d in p["undecided"]]))[0] == 204
        until("maintenance begins, and leaves it there", begin, 180, 2)
        time.sleep(120)
        check("go on running here" in upkeep(n)["note"] and upkeep(n)["phase"] == "draining", "it is said that the node is not empty:", upkeep(n)["note"])
        check({id: watch.pid(id, watch.where(id)) for id in machines} == pids, "none moved nor stopped")
        full(n)
    finally:
        for o in others:
            answers_soon(o)
    once(before)
    p, took = empty(n)
    check(all(s["how"] == "live" for s in p["steps"]), "they answer again, and it moves without stopping")
    full(n)
    once(before)


def by_hand():
    """A person switches it off and on. Then its QEMU dies, and later its guard."""
    n, before = watch.where(100), starts(100)
    n.must("POST", "/vms/100/power/stop")
    time.sleep(25)
    check(not watch.where(100), "switched off by a person, it stays off")
    since = time.time()
    until("it is started", lambda: n.api("POST", "/vms/100/power/start")[0] in (200, 202, 204), 60)
    until("it runs", lambda: watch.began(100, since))
    for k, (what, kill) in enumerate((("QEMU dies", "kill -SEGV {}"), ("The guard of a machine dies", "pkill -9 -f '[o]xhive-vm guard oxhive-100 '"))):
        settle(100)
        n = watch.where(100)
        pid, since = watch.pid(100, n), time.time()
        n.sh(kill.format(pid))
        at = until("it runs again", lambda: watch.where(100) and watch.pid(100, watch.where(100)) != pid and watch.began(100, since + 0.5), 180) - since
        until("it writes", lambda: writes(100))
        figure(f"{what}: it runs again", f"{at:.1f} s", "10 s after the first failure")
        check(starts(100) == before + 2 + k, "once")


# ---- Drives ----

def drive_hangs():
    """The server of the network drive stands still for a minute, and later loses its power. The nodes are well."""
    for what, cut, mend in (("stands still for a minute", store.freeze, store.thaw), ("loses its power for a minute", store.cut_power, store.start)):
        settle()
        before, since = {id: starts(id) for id in machines}, time.time()
        pids = {id: (n := watch.where(id), watch.pid(id, n)) for id in machines}
        cut()
        time.sleep(60)
        mend()
        on = time.time()
        for id in machines:
            until(f"{id} writes", lambda: writes(id), 300)
        figure(f"The network drive {what}: until all the machines write again", f"{time.time() - on:.0f} s", "")
        check(all(watch.pid(id, n) == p and starts(id) == before[id] for id, (n, p) in pids.items()), "they wait for it, and none is ended")
        figure("least that was left of a lease meanwhile", seconds(min((v for id in machines if (v := watch.left(id, since)) is not None), default=None)), "")


def drive_hangs_and_node_dies():
    """The drive does not answer, and the node of the machine loses its power."""
    n, before = watch.where(100), starts(100)
    store.freeze()
    time.sleep(5)
    n.cut_power()
    time.sleep(100)
    check(not watch.where(100), "it does not run without its drive")
    store.thaw()
    figure("The drive answers again: a machine whose node died meanwhile runs", f"{elsewhere(100, n, time.time(), before, 400):.1f} s", "it is tried every 10 s")
    n.start()
    once({100: before + 1})


def own_drive_hangs():
    """The drive of the node itself does not answer, with all that Oxhive keeps there."""
    n, before = watch.where(100), starts(100)
    was, seen, since = {m["name"]: m["restarts"] for m in services(n)}, {}, time.time()
    n.sh("dmsetup suspend --nolockfs --noflush oxdata")
    try:
        figure("The drive of a node hangs: its machine runs on another", f"{elsewhere(100, n, since, before):.1f} s", "as with a cut of the network")
        while time.time() - since < 170:
            for m in services(n):
                if m["silent_since"] and m["waits_for_drive"]:
                    seen[m["name"]] = round(time.time() - m["silent_since"])
            time.sleep(5)
        now = services(n)
        for m in now:
            say("   ", m["name"], m["state"], f"healthy={m['healthy']} waits={m['waits_for_drive']} restarts={m['restarts']}", m["last_exit"] or "")
        say("  waiting for a drive:", n.sh("ps -eLo stat,comm,wchan:30 | awk '$1 ~ /^D/' | sort | uniq -c").replace("\n", ";"))
        check(seen, "it is told which one waits for the drive, and for how many seconds:", seen)
        check(all(m["restarts"] == was[m["name"]] for m in now if m["waits_for_drive"]), "and it is not restarted")
    finally:
        n.sh("dmsetup resume oxdata")
    until("all its services answer", lambda: all(m["state"] == "running" and m["healthy"] is not False for m in services(n)), 400)
    once({100: before + 1})


def slow_to(ms):
    """What each flush of the drive of the nodes takes, besides what it took."""
    for n in nodes:
        n.sh(f"D=$(readlink -f /dev/disk/by-id/virtio-data); T=$(blockdev --getsz $D); dmsetup load oxdata --table \"0 $T delay $D 0 0 $D 0 0 $D 0 {ms}\" && dmsetup suspend oxdata && dmsetup resume oxdata", 120)


def slow():
    """The leader goes away while each write takes long: how close the lease of a machine of another node comes to its end."""
    turns = int(os.environ.get("TURNS", 3))
    row = lambda l: ", ".join(map(seconds, l))
    try:
        for ms in (0, 200, 300, 400, 500, 600, 700, 800, 1000):
            calm, out, says, ended = [], [], [], 0
            slow_to(ms)
            for _ in range(turns):
                S.wait_cluster(*nodes, limit=600)
                until("it is protected", lambda: protected(100), 600)
                l = lead(lambda l: watch.where(100) and l is not watch.where(100))
                time.sleep(20)
                since = time.time()
                time.sleep(20)
                calm.append(watch.left(100, since))
                says.append(max(consensus(x)["consensus"]["disk_ms"] for x in nodes))
                n = watch.where(100)
                pid, since = watch.pid(100, n) if n else None, time.time()
                l.sh("pkill -9 -x oxhive-cluster; systemctl stop oxhive", 120)
                time.sleep(45)
                out.append(watch.left(100, since))
                ended += n is None or watch.pid(100, n) != pid
                l.sh("systemctl start oxhive", 120)
            figure(f"{ms} ms more in each flush: what the status says that a write takes", f"{says} ms", "400 or less is what is promised")
            figure("least that was left of the lease with the leader, and once it goes", f"{row(calm)}; {row(out)}", "")
            figure("times that the machine was ended", f"{ended} of {turns}", "")
            if max(says) <= 400:
                check(not ended, f"with {max(says)} ms no machine is ended")
    finally:
        slow_to(0)


# ---- Many ----

# It writes one block every ten seconds, and between them it only sleeps.
QUIET = """
.code16
start: xor %ax,%ax; mov %ax,%ds; mov %ax,%ss; mov $0x7c00,%sp; sti
again: mov $0x4300,%ax; mov $dap,%si; mov $0x80,%dl; int $0x13
       mov $182,%cx
nap:   hlt; loop nap; jmp again
dap: .byte 16,0; .word 1; .word 0x8000,0; .long 2; .long 0
.org 510
.word 0xaa55
"""


def many():
    """Two hundred protected machines."""
    build(QUIET)
    most, done = int(os.environ.get("MANY", 200)), []
    here = lambda id: watch.where(id, 20)
    least = lambda ids, since: seconds(min((v for id in ids if (v := watch.left(id, since)) is not None), default=None))
    armed = lambda: len([m for m in status(nodes[0])["machines"] if m["armed"] and m["running"] and m["could_start_on"]]) == len(done)
    spent = lambda n: int(n.sh(f"awk '/^usage_usec/ {{print $2}}' {CGROUP}/cpu.stat"))

    def memory(n, name):
        v = n.sh(f"grep -hE 'RssAnon|VmHWM' /proc/$(pgrep -xo {name})/status")
        return " and ".join(str(int(re.search(rf"{k}:\s+(\d+)", v).group(1)) // 1024) for k in ("RssAnon", "VmHWM"))
    for step in (50, 100, 150, 200):
        batch = list(range(1000 + len(done), 1000 + min(step, most)))
        if not batch:
            break

        def some(n):
            for id in batch[nodes.index(n)::3]:
                small_machine(n, id, f"m{id}")
                protect(n, id, 0)
        together(some, nodes)
        done += batch
        until(f"{len(done)} are protected, and could start elsewhere", armed, 900, 3)
        cpu, since = [spent(n) for n in nodes], time.time()
        time.sleep(60)
        took = time.time() - since
        figure(f"{len(done)} protected machines: processor of the servers of each node", ", ".join(f"{(spent(n) - c) / 1e4 / took:.0f} %" for n, c in zip(nodes, cpu)), "of one processor")
        figure("least that was left of a lease in a minute", least(done, since), "about 12 s with one")
        for p in ("oxhive-cluster", "oxhive-ha"):
            figure(f"memory of {p} on each node, its own now and the most of all", ", ".join(memory(n, p) for n in nodes), "MiB")
        l, since = leader(), time.time()
        pids = {id: (n, watch.pid(id, n)) for id in done if (n := here(id)) is not l}
        l.sh("pkill -9 -x oxhive-cluster")
        time.sleep(40)
        figure("The consensus of the leader is killed: least that was left on the other nodes", least(pids, since), "8.4 s with one")
        ended = [id for id, (n, p) in pids.items() if n is None or watch.pid(id, n) != p]
        check(not ended, "no machine of another node was ended", ended)
        S.wait_cluster(*nodes, limit=300)
        watch.fine()
    until("all could start elsewhere", armed, 900, 3)
    n = next(x for x in nodes if x is not leader())
    mine, since = [id for id in done if here(id) is n], time.time()
    rest = {id: (x, watch.pid(id, x)) for id in done if (x := here(id)) is not n}
    n.cut_power()
    times = sorted(until(f"{id} runs elsewhere", lambda: watch.began(id, since, n), 1500, 1) - since for id in mine)
    figure(f"The node of {len(mine)} of them loses its power: they run on the others", f"{times[0]:.0f} s the first, {times[len(times) // 2]:.0f} s the median, {times[-1]:.0f} s the last", "")
    ended = [id for id, (x, p) in rest.items() if x is None or watch.pid(id, x) != p]
    check(not ended, "none of the rest was ended", ended)


# ---- No memory left ----

# It writes on all its memory again and again.
GREEDY = "import sys\nm = bytearray(int(sys.argv[1]) << 20)\nwhile True:\n    for i in range(0, len(m), 4096): m[i] = (m[i] + 1) % 256\n"


def shortage():
    """The system ends the whole group of the servers of Oxhive while the node is short of memory: they have to be back
    before the lease of their machines ends."""
    for n in nodes:
        n.sh("test -e /swap || { fallocate -l 1G /swap && chmod 600 /swap && mkswap -q /swap && swapon /swap; }")
        text(n, GREEDY, "/root/greedy.py")
    for more in (0, 300, 600):
        for leads in (True, False):
            for _ in range(3):
                lead(lambda l: (l is watch.where(100)) == leads)
                settle()
                n, before = watch.where(100), starts(100)
                pid = watch.pid(100, n)
                size = int(n.sh("awk '/MemAvailable/ {print int($2 / 1024)}' /proc/meminfo")) + more
                pressure = lambda: float(re.search(r"full avg10=([\d.]+)", n.sh("cat /proc/pressure/memory", 30)).group(1))
                # It is outside of Oxhive, and the kernel leaves it for the last.
                n.sh(f"systemctl reset-failed greedy 2>/dev/null; systemd-run -q --unit=greedy -p OOMScoreAdjust=-900 -p ManagedOOMPreference=omit python3 /root/greedy.py {size}")
                try:
                    try:
                        high = until("the node is short of memory", lambda: (p := pressure()) >= 5 and p, 60, 1)
                    except Failed:
                        high = pressure()
                    since = time.time()
                    n.sh(f"echo 1 >{CGROUP}/cgroup.kill", 60)
                    at = until("it is renewed or ended", lambda: watch.renewed(100, since) or watch.pid(100, n) != pid and -1, 90, 0.2)
                finally:
                    n.run("systemctl stop greedy", 90)
                left = watch.left(100, since)
                what = f"{size} MiB taken, {more} more than there were, with a pressure of {high:.0f} %, on {'the leader' if leads else 'another node'}"
                figure(f"{what}: the lease is renewed", "never, it was ended" if at == -1 else f"after {at - since:.1f} s, with {seconds(left)} left", "within 5.2 s, with 11.9 s left, with memory to spare")
                kernel = n.run("journalctl -k --no-pager -o cat | grep 'Killed process' | tail -n 3", 30)[1].splitlines()
                until("it writes", lambda: writes(100), 200)
                check(at != -1 and starts(100) == before, "the machine does not notice", *kernel)


# ---- All of it ----

GROUPS = {
    "power": [node_power, leader_power, servers_closed, package_again, in_order, power_of_nodes, power_of_all],
    "network": [cut_from_nodes, cut_whole, cable_out, cut_from_leader, no_majority],
    "person": [maintenance, maintenance_off, will_not_shut_down, late_answers, by_hand, suspended, frozen],
    "drives": [drive_hangs, drive_hangs_and_node_dies, own_drive_hangs],
    "slow": [slow],
    "many": [many],
    "memory": [shortage],
}


def build(source):
    """The first sector of the machines, which `small_machine` takes from there."""
    with open(f"{S.work}/w.s", "w") as f:
        f.write(source)
    host("as", "--32", "-o", f"{S.work}/w.o", f"{S.work}/w.s")
    host("ld", "-m", "elf_i386", "-Ttext", "0x7c00", "--oformat", "binary", "-e", "0x7c00", "-o", f"{S.work}/guest", f"{S.work}/w.o")
    assert os.path.getsize(f"{S.work}/guest") == 512


def own_drive(n):
    """What Oxhive keeps goes to a drive that can be stopped and made slow."""
    n.packages("dmsetup")
    text(n, """#!/bin/sh -e
D=$(readlink -f /dev/disk/by-id/virtio-data)
modprobe dm-delay
[ -e /dev/mapper/oxdata ] || dmsetup create oxdata --table "0 $(blockdev --getsz $D) delay $D 0 0 $D 0 0 $D 0 0"
blkid /dev/mapper/oxdata >/dev/null || mkfs.ext4 -q /dev/mapper/oxdata
mkdir -p /var/lib/oxhive
mountpoint -q /var/lib/oxhive || mount /dev/mapper/oxdata /var/lib/oxhive
""", "/usr/local/sbin/trial-data")
    text(n, """[Unit]
After=dev-disk-by\\x2did-virtio\\x2ddata.device
Requires=dev-disk-by\\x2did-virtio\\x2ddata.device
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/trial-data
""", "/etc/systemd/system/trial-data.service")
    # All that is of Oxhive waits for it.
    n.sh("""chmod 755 /usr/local/sbin/trial-data
for u in oxhive oxhive-net oxhive-shares oxhive-node oxhive-volumes oxhive-folders oxhive-machines; do
    mkdir -p /etc/systemd/system/$u.service.d && printf '[Unit]\\nRequires=trial-data.service\\nAfter=trial-data.service\\n' >/etc/systemd/system/$u.service.d/trial.conf
done
systemctl daemon-reload && systemctl start trial-data && mountpoint /var/lib/oxhive""")


def raise_all():
    with open(f"{HERE}/../../crates/oxhive-ha/tests/real/writer.s") as f:
        build(f.read())
    together(own_drive, nodes)
    S.install(A.deb, on=nodes)
    S.need("dmsetup", "blockdev", "tc", "pkill", "awk", "journalctl", on=nodes)
    store.packages("nfs-kernel-server", "qemu-utils")
    S.need("qemu-io", "find", on=[store])
    if A.group == "many":
        for n in nodes:
            n.sh("fallocate -l 8G /swap && chmod 600 /swap && mkswap -q /swap && swapon /swap && echo '/swap none swap sw 0 0' >>/etc/fstab")
    # Theirs is not enough for the memory that so many say that they have, although they use little of it.
    S.cluster(*nodes, told=20000 if A.group == "many" else None)
    S.pair(*nodes)
    S.nfs(store, on=nodes)
    say("three nodes in one cluster, with a network drive. KVM inside:", nodes[0].kvm)


def mend_all():
    """What a case that did not end left cut or stopped would be the failure of the next one."""
    S.cut.clear(), S.pairs.clear(), S.wires()
    for x in S:
        if not x.on:
            x.start()
        elif x.qmp("query-status")["status"] == "paused":
            watch.slept(x)
            x.thaw()
        x.put_cable()
    for n in nodes:
        n.run("systemctl start oxhive", 60)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    p.add_argument("group", choices=GROUPS)
    p.add_argument("--only", nargs="*")
    A = p.parse_args()
    disk_of, machines = {}, []
    with Servers(["a", "b", "c", "store"], image=A.image, disks={n: [Disk("10G", name="data")] for n in "abc"}, memory={"store": 700, None: 4300 if A.group == "many" else 3200}, cpus={"store": 1, None: 2}, work=A.work) as S:
        *nodes, store = S
        raise_all()
        watch = Watch(nodes)
        if A.group != "many":
            for i, n in enumerate(nodes[:1] if A.group in ("slow", "memory") else nodes):
                make(n, 100 + i, f"one{i}")
                machines.append(100 + i)
        for case in GROUPS[A.group]:
            if A.only and case.__name__ not in A.only:
                continue
            say("==", f"{case.__name__}:", case.__doc__.strip().split("\n")[0])
            try:
                if machines:
                    settle()
                case()
            except (Failed, StopIteration, TypeError, KeyError, AttributeError, IndexError, subprocess.TimeoutExpired) as e:
                check(False, case.__name__, "did not end:", type(e).__name__, e)
                for n in nodes:
                    try:
                        say("   ", n, json.dumps(status(n))[:1500] if n.on else "is off")
                    except Exception as e:
                        say("   ", n, e)
                mend_all()
            watch.fine()
            for id in machines:
                check(until("its disk is read", lambda: sectors(id), 200)[3] == 0, f"nobody else wrote on the disk of {id}")
        check(all(watch.lines[n] > 100 for n in nodes), "somebody was looking all the time:", {n.name: watch.lines[n] for n in nodes})
        watch.ended = True
    print("\n| What | Seen | What was known |\n|---|---|---|")
    for f in figures:
        print("|", " | ".join(f), "|")
    for f in failed:
        print("FAILED:", *f)
    say(f"{len(failed)} failed")
    sys.exit(bool(failed))
