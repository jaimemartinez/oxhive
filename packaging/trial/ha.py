#!/usr/bin/env python3
"""High availability with separate servers: three nodes, each one with its own kernel, drives and network, and a fourth
server with the network drive where their machines are. See `servers.py` for how they are made, and docs/HA.md for
what has to happen.

    sudo packaging/trial/ha.py --throwaway --image debian-13-generic-amd64.qcow2 --deb FILE GROUP [--only CASE ...] [--rehearse] [--share 1/2]

Each machine writes all the time to its disk, notices if somebody else does, and counts how many times it started. From
outside, it is looked at five times a second which processors of which machines run in each server, also while a case
waits: two that run at once are a failure wherever they are seen. At the end there are the figures.

With `--rehearse` it goes through every step of the group with few machines, one turn and short waits, to try the trial and not the
product: it ends red for a step that breaks or is not reached, a figure without a value, or a watch that sees nothing. What it checks of
the product is told, and is no verdict: the waits are too short for that.

Cutting the power is killing the QEMU of the server. What it had sent to be written is then not lost, as it could be with a real drive.
"""
import argparse, base64, collections, json, os, re, struct, subprocess, sys, threading, time, traceback

from servers import HERE, PAIR_PORT, SHARES, Disk, Failed, Servers, check, failed, host, protect, say, small_machine, together, until

figures, broken = [], []
CGROUP = "/sys/fs/cgroup/system.slice/oxhive.service/manager"


def figure(what, seen, says=""):
    say("     ", what, "|", seen, "|", says)
    figures.append((what, seen, says))
    if A.rehearse and (not seen.strip(" ;,") or re.search(r"\bNone\b|never renewed", seen)):
        breaks("a figure without a value:", what, "|", seen)


def breaks(*what):
    """A fault of the trial itself, and not of what it tries."""
    say("BROKE", *what)
    broken.append(what)


def sure(good, *what):
    """What has to be so for the rest to mean anything."""
    check(good, *what)
    if not good:
        breaks(*what)


def nap(s, least=12):
    """`least` is what the next step needs to have something to look at."""
    time.sleep(min(s, least) if A.rehearse else s)


# ---- What is seen from outside ----

# Runs in each server. Its lines: its clocks, and of each machine the process, what its processors worked and its deadline.
# Each second another one, with what the node waits for and what its consensus says. All of it are sums since it is on.
AGENT = r"""
import json, os, pwd, re, socket, threading, time, urllib.request
known, processors, turn, until = {}, {}, 0, {}
OXHIVE, HOME, OURS = pwd.getpwnam("oxhive").pw_uid, "/var/lib/oxhive", "/sys/fs/cgroup/system.slice/oxhive.service/manager"
turns = threading.Lock()
def say(*v):
    with turns:
        print(json.dumps(v), flush=True)
def text(f):
    try:
        with open(f) as o:
            return o.read()
    except OSError:
        return ""
def ask(id):
    # The guard only answers to its own user.
    s = socket.socket(socket.AF_UNIX); s.settimeout(0.5)
    try:
        os.setresuid(-1, OXHIVE, -1)
        try:
            s.connect(f"{HOME}/vms/{id}/guard.sock")
        finally:
            os.setresuid(-1, 0, -1)
        s.sendall(b'{"ask":"status"}\n')
        v = json.loads(s.makefile().readline())
        return v["pid"], v["until"] / 1000
    except (OSError, ValueError, KeyError):
        return None
    finally:
        s.close()
def runs(p, t):
    # QEMU does not name its threads. The one of a processor is the one that is in KVM_RUN when it sleeps. The kernel
    # makes another one from there, which seems to be in the same call.
    if text(f"/proc/{p}/task/{t}/comm").startswith("kvm"):
        return False
    c = text(f"/proc/{p}/task/{t}/syscall").split()
    return len(c) > 2 and c[2] == "0xae80" or text(f"/proc/{p}/task/{t}/wchan").startswith("kvm_vcpu")
def told(c):
    # Each one by itself: another version may not have them all, and the rest still counts.
    wanted, c = ("quorum", "missing", "term", "state", "leader", "disk_ms", "saves"), {**(c.get("consensus") or {}), **{k: c[k] for k in ("quorum", "missing") if k in c}}
    return {**{k: c[k] for k in wanted if k in c}, "lacks": [k for k in wanted if k not in c]}
def waits(f):
    m = re.search(r"some .*total=(\d+)", text(f))
    return int(m[1]) if m else 0
def load():
    while True:
        began = time.monotonic()
        v = {"cpu": waits("/proc/pressure/cpu"), "io": waits("/proc/pressure/io"), "memory": waits("/proc/pressure/memory"), "our_cpu": waits(OURS + "/cpu.pressure"), "our_io": waits(OURS + "/io.pressure")}
        s = [int(x) for x in text("/proc/stat").split("\n")[0].split()[1:9]]
        v["all"], v["idle"], v["steal"] = sum(s), s[3] + s[4], s[7]
        all = os.path.dirname(OURS)
        for g in ("manager", "first"):
            # `first` is only there if the two that decide have a group of their own.
            c = dict(l.split() for l in text(f"{all}/{g}/cpu.stat").splitlines())
            v.update({f"{g}_waited": waits(f"{all}/{g}/cpu.pressure"), f"{g}_used": int(c.get("usage_usec", 0)), f"{g}_held": int(c.get("throttled_usec", 0)), f"{g}_stops": int(c.get("nr_throttled", 0))})
            for p in text(f"{all}/{g}/cgroup.procs").split():
                name = text(f"/proc/{p}/comm").strip()
                if name in ("oxhive-cluster", "oxhive-ha", "oxhive-vm"):
                    times = [text(f"/proc/{p}/task/{t}/schedstat").split() or [0, 0] for t in (os.listdir(f"/proc/{p}/task") if os.path.exists(f"/proc/{p}/task") else [])]
                    v[name[7:]], v[name[7:] + "_used"] = sum(int(t[1]) for t in times), sum(int(t[0]) for t in times)
        v["guests_used"] = sum(int((text(f"{all}/{g}/cpu.stat").split() or [0, 0])[1]) for g in (os.listdir(all) if os.path.isdir(all) else []) if g.startswith("machine-"))
        for l in text("/proc/diskstats").splitlines():
            c = l.split()
            if c[2] == DATA:
                v["writes"], v["writing"], v["flushes"], v["flushing"], v["busy"] = int(c[7]), int(c[10]), int(c[18]), int(c[19]), int(c[12])
        t = [l.split() for l in text("/proc/net/snmp").splitlines() if l.startswith("Tcp:")]
        v["again"] = int(dict(zip(*t))["RetransSegs"]) if t else 0
        try:
            q = urllib.request.Request("http://127.0.0.1:8701/v1/cluster", headers={"Authorization": "Bearer " + text(HOME + "/cluster/api.token").strip()})
            c = json.loads(urllib.request.urlopen(q, timeout=3).read())
            v["says"] = told(c)
        except Exception as e:
            v["says"] = {"error": f"{type(e).__name__}: {e}"[:200]}
        v["took"] = time.monotonic() - began
        say("load", began, v)
        time.sleep(max(0.1, 1 - (time.monotonic() - began)))
DATA = os.path.basename(os.path.realpath("/dev/disk/by-id/virtio-data"))
threading.Thread(target=load, daemon=True).start()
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
            if key not in processors:
                # All of them have one processor.
                mine = next((t for t in os.listdir(f"/proc/{p}/task") if runs(p, t)), None)
                if mine:
                    processors[key] = mine
            work = int(open(f"/proc/{p}/task/{processors[key]}/schedstat").read().split()[0]) if key in processors else 0
            if turn % 5 == 0:
                until[id] = ask(id)
            u = until.get(id)
            out.append([id, int(p), work, incoming, u[1] if u and u[0] == int(p) else None])
        except (OSError, IndexError):
            pass
    turn += 1
    say(began, time.clock_gettime(time.CLOCK_BOOTTIME), out)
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
        self.loads = {n: [] for n in nodes}             # (when, its sums, least that is left of a lease there, renewals)
        self.least, self.renewals = {}, collections.Counter()
        self.lock = threading.Lock()
        for n in nodes:
            threading.Thread(target=self.follow, args=(n,), daemon=True).start()

    def follow(self, n):
        code = base64.b64encode(AGENT.encode()).decode()
        while not self.ended:
            if n.on:
                with open(f"{S.work}/watch-{n.name}.log", "w+") as wrong:
                    p = subprocess.Popen([*n._ssh(), f"exec choom -n -1000 -- python3 -u -c \"$(echo {code} | base64 -d)\""], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=wrong, text=True)
                    try:
                        for line in p.stdout:
                            try:
                                line = json.loads(line)
                            except ValueError:
                                break
                            (self.weigh if line[0] == "load" else self.take)(n, line, time.time())
                    except Exception:
                        breaks(f"what looks at {n.name}:", traceback.format_exc())
                    p.kill()
                    p.wait()
                    wrong.seek(0)
                    if "Traceback" in (v := wrong.read()):
                        breaks(f"what looks inside {n.name}:", v[-2000:])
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
            self.least[n] = min((d - boot for *_, d in there if d is not None), default=None)
            for id, pid, work, incoming, deadline in there:
                if deadline is not None:
                    l = self.leases[id]
                    if not l or l[-1][1:4] != (n, pid, deadline):
                        self.renewals[n] += 1
                        l.append((at, n, pid, deadline, deadline - boot))
                if not before or work <= before[1].get(pid, 0) or incoming and work < self.BOOTING:
                    continue
                span = (before[0], at)
                self.spans[id, n].append(span)
                mine = next((r for r in reversed(self.runs[id]) if r[0] is n and r[1] == pid), None)
                if mine and span[0] - mine[3] < 3:
                    mine[3] = at
                else:
                    # From when it was seen: the look before was of when it did not run yet.
                    self.runs[id].append([n, pid, at, at])
                both = self.both[id]
                for o in self.nodes:
                    if o is not n:
                        both.extend((at, over) for a, b in self.spans[id, o] if (over := min(b, at) - max(a, span[0])) > 0)
                if (over := sum(o for t, o in both if t > at - 5)) > self.TWO:
                    self.two.append((id, n.name, round(at, 1), round(over, 2)))
                    both.clear()

    def weigh(self, n, line, now):
        with self.lock:
            if n in self.offset:
                self.loads[n].append((line[1] + self.offset[n], line[2], self.least.get(n), self.renewals[n]))

    def rows(self, n, since=0):
        """Second by second, what it waited for and how its leases were."""
        with self.lock:
            l = [x for x in self.loads[n] if x[0] >= since - 2]
        for (t, a, _, before), (at, b, left, renewed) in zip(l, l[1:]):
            each = lambda k, by: (b.get(k, 0) - a.get(k, 0)) / by if b.get(k, 0) >= a.get(k, 0) else 0
            took, ticks, c = max(at - t, 0.1), max(b["all"] - a["all"], 1), b["says"]
            yield {
                "at": at, "gap": took, "left": left, "renewed": renewed - before, "leader": c.get("leader"), "term": c.get("term"), "quorum": c.get("quorum"), "state": c.get("state", c.get("error")),
                "saves": c.get("saves"), "disk": c.get("disk_ms"), "answer": b["took"] * 1000, "idle": each("idle", ticks / 100), "steal": each("steal", ticks / 100),
                **{k: each(k, took * 1e4) for k in ("cpu", "io", "memory", "our_cpu", "our_io")}, **{k: each(k, took * 1e6) for k in ("cluster", "ha", "vm", "cluster_used", "ha_used", "vm_used")},
                **{k: each(k, took * 1e3) for k in ("guests_used", *(f"{g}_{x}" for g in ("manager", "first") for x in ("waited", "used", "held")))}, "stops": each("first_stops", took), "lacks": c.get("lacks", []),
                "writes": each("writes", took), "write": each("writing", 1) / max(each("writes", 1), 1), "flush": each("flushing", 1) / max(each("flushes", 1), 1), "busy": each("busy", took * 10), "again": each("again", 1),
            }

    def tell(self, since, what):
        """What each node waited for, and the seconds before each time that a lease was near its end, a majority was missed or
        another one led."""
        shown = (("cpu", "waited for the processor, % of the time"), ("steal", "processor that its host did not give, %"), ("our_cpu", "Oxhive waited for the processor, %"), ("our_io", "Oxhive waited for a drive, %"), ("cluster", "consensus waited for the processor, ms each second"), ("cluster_used", "and used"), ("ha", "high availability waited"), ("ha_used", "and used"), ("vm", "the manager waited"), ("vm_used", "and used"), ("guests_used", "the machines used"), ("first_held", "the first two were held by their limit"), ("write", "ms for each write"), ("flush", "ms for each flush"), ("busy", "drive of Oxhive busy, %"), ("disk", "ms that consensus says of its drive"), ("again", "segments sent again each second"))
        for n in self.nodes:
            l = list(self.rows(n, since))
            if not l:
                continue
            nth = lambda k, p: (v := sorted(x[k] or 0 for x in l))[int((len(v) - 1) * p)]
            figure(f"{what}: {n.name}, half of the seconds and the worst of a hundred", "; ".join(f"{name} {nth(k, 0.5):.0f} and {nth(k, 0.99):.0f}" for k, name in shown), "")
            bad = [b["at"] for a, b in zip([l[0], *l], l) if b["quorum"] is not True or b["left"] is not None and b["left"] < 7 or b["leader"] != a["leader"] or b["gap"] > 4]
            say(f"  {n.name}: {len(bad)} of {len(l)} seconds with a lease near its end, no majority or another leader")
            rows = [x for x in l if any(b - 20 <= x["at"] <= b + 3 for b in bad)]
            for x in rows[:150]:
                num = lambda k: "-" if x[k] is None else f"{x[k]:.0f}"
                say("   ", n.name, f"{x['at'] - since:.0f} s", f"least left {num('left')}, renewed {num('renewed')} |", x["state"], "of", x["leader"], "term", x["term"], "majority" if x["quorum"] else "NO MAJORITY", "" if x["saves"] else "does not save", "|", ", ".join(f"{k} {num(k)}" for k in ("gap", "answer", "disk", "cpu", "idle", "steal", "io", "memory", "our_cpu", "our_io", "cluster", "cluster_used", "ha", "ha_used", "vm_used", "guests_used", "writes", "write", "flush", "busy", "again")))

    def keep(self, file):
        with open(file, "w") as f:
            for n in self.nodes:
                for x in self.rows(n):
                    f.write(json.dumps({"node": n.name, **x}) + "\n")

    def has(self, id):
        """The server that has its process, also if its guest does nothing."""
        with self.lock:
            return next((n for n, (at, _, pids) in self.last.items() if id in pids and time.time() - at < 20), None)

    def sees(self, *ids):
        """Without this, whatever it says of them means nothing."""
        with self.lock:
            return not (blind := [id for id in ids if not self.runs[id] or len(self.leases[id]) < 2]) or say("  not seen yet:", blind[:10])

    def where(self, id, within=1.5):
        """The server where it runs now."""
        with self.lock:
            l = [r for r in self.runs[id] if time.time() - r[3] < within]
        return max(l, key=lambda r: r[3])[0] if l else None

    def home(self, id):
        """The same, of one that has to run."""
        return until(f"{id} is seen running", lambda: self.where(id), 30, 0.5)

    def pid(self, id, n):
        with self.lock:
            return self.last[n][2].get(id) if n in self.last else None

    def began(self, id, since, not_on=None):
        """When its processors began to run, after that moment. Each look takes a while, and is dated by its beginning."""
        with self.lock:
            return next((max(r[2], since) for r in self.runs[id] if r[2] > since - 0.5 and r[0] is not not_on), None)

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

    def proves(self):
        """That it would see two, and would not take one that moves for two."""
        class Of:
            def __init__(self, name):
                self.name = name
        a, b = Of("one"), Of("another")
        for overlap, two in ((0.4, False), (3, True)):
            w = Watch([])
            w.nodes = [a, b]
            for i in range(100):
                at = i / 5
                for n, runs in ((a, at < 10), (b, at > 10 - overlap)):
                    w.take(n, [at, at, [[1, 7, int(at * 1e8), False, at + 17]] if runs else []], 1000 + at)
            sure(bool(w.two) == two and w.runs[1] and w.leases[1], f"two that run at once for {overlap} s are {'seen' if two else 'a move'}:", w.two[:2])

    def awake(self):
        """That each thing it says of a node was seen some time."""
        for n in self.nodes:
            l = list(self.rows(n))
            gone = [k for k in ("leader", "term", "quorum", "state", "saves", "disk", "answer", "idle", "cpu", "our_cpu", "our_io", "cluster", "ha", "cluster_used", "ha_used", "vm_used", "guests_used", "writes", "write", "flush", "busy") if not any(x[k] for x in l)]
            say(f"  {n.name} does not say:", sorted({k for x in l for k in x["lacks"]}), "| errors:", sorted({x["state"] for x in l if "Error" in (x["state"] or "")})[:3])
            # A drive or a processor that nobody had to wait for is well too.
            sure(l and not set(gone) - {"cpu", "our_cpu", "our_io", "flush", "disk"}, f"what {n.name} waits for is seen, in {len(l)} seconds; always zero:", gone)
        every = [x for n in self.nodes for x in self.rows(n)]
        sure(any(x["left"] for x in every) and any(x["renewed"] for x in every), "and what is left of the leases, and their renewals")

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
    v = v.get("data", v)
    if "consensus" not in v:
        raise Failed(f"{n.name}: the cluster does not say how it is: {str(v)[:300]}")
    return v


def leader():
    v = consensus(next(n for n in nodes if n.on))
    return S[next(n["name"] for n in v["nodes"] if n["id"] == v["leader"])]


def lead(good):
    """Somebody that is as asked leads: the consensus of the one that does is restarted until then."""
    end, seen = time.time() + (240 if A.rehearse else 600), []
    while time.time() < end:
        try:
            l = leader()
        except (Failed, StopIteration) as e:
            seen.append(str(e)[:200])
        else:
            if good(l):
                return l
            seen.append(l.name)
            l.run("pkill -9 -x oxhive-cluster")
        time.sleep(20)
    raise Failed(f"nobody else leads. Seen each time: {seen}, and machine 100 runs in {watch.where(100)}")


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
        until(f"the processor and the renewals of {id} are seen", lambda: watch.sees(id), 60, 1)


def drop(n, id):
    n.must("POST", f"/vms/{id}/power/stop")
    n.must("DELETE", f"/vms/{id}")


def settle(*ids, others=1, limit=None):
    """Everything is well, and each machine could start on another node. One that was away is given nothing until it has been
    back for a while, longer each time."""
    began, limit = time.time(), limit or (420 if A.rehearse else 1500)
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
    nap(20, 5)
    now = {id: starts(id) for id in expected}
    check(now == expected, "none starts again later", expected, now)


# ---- Power ----

def node_power():
    """The node of a machine loses its power."""
    n, before, since = watch.home(100), starts(100), time.time()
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
    n, before = watch.home(100), starts(100)
    pid, since = watch.pid(100, n), time.time()
    l.cut_power()
    nap(45, 25)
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
    n, before, since = watch.home(100), starts(100), time.time()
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
        n, before = watch.home(100), starts(100)
        pid, since = watch.pid(100, n), time.time()
        n.sh(command, 180)
        nap(40, 25)
        figure(f"{what}: least that was left of the lease", seconds(watch.left(100, since)), "11.9 s")
        check(watch.pid(100, n) == pid and starts(100) == before and writes(100), "the machine does not notice")


def in_order():
    """The node is switched off in order."""
    n, before, since = watch.home(100), starts(100), time.time()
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
    n, before = watch.home(100), starts(100)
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
    nap(20)
    for o in others:
        S.mend_between(n, o)
    back = time.time()
    until("it is given something again", lambda: n.name in protected(100)["could_start_on"], 1200, 1)
    figure("It is back: until it is given something", f"{time.time() - back:.0f} s", "60 s the first time")
    check(time.time() - back > 55, "not before a minute")
    once({100: before + 1})
    drop(n, 200)


def cut_from_all(cut, mend, what):
    n, before = watch.home(100), starts(100)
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
    n, before = watch.home(100), starts(100)
    S.cut_between(n, l)
    nap(120, 30)
    now, again = watch.where(100), starts(100) - before
    figure("The node of a machine and the leader do not reach each other", f"after 2 minutes it runs on {'its node' if now is n else now}, and started {again} times", "")
    check(now and again <= 1, "it runs, and started once at the most")
    S.mend_between(n, l)
    once({100: before + again})


def no_majority():
    """No node reaches another, and all of them reach the drive."""
    before, n = {id: starts(id) for id in machines}, watch.home(100)
    make(n, 201, "alone", guarded=False)
    loose, since = watch.pid(201, n), time.time()
    pairs(S.cut_between)
    until("the protected ones end", lambda: not any(watch.where(id) for id in machines), 40, 0.2)
    figure("No node reaches another: the last protected machine ends", f"{max(watch.stopped(id, x) for id in machines for x in nodes) - since:.1f} s", "17 s after its last renewal")
    nap(30)
    check(not any(watch.where(id) for id in machines), "they stay off")
    check(watch.pid(201, n) == loose and writes(201), "the one without protection goes on")
    say("  asked by hand:", n.api("POST", "/vms/100/power/start"))
    time.sleep(5)
    check(not watch.where(100), "nor does it start by hand")
    back = time.time()
    pairs(S.mend_between)
    for id in machines:
        figure(f"The network is back: machine {id} runs", f"{until(f'{id} runs again', lambda: watch.began(id, back), 300) - back:.1f} s", "")
    settle()
    once({id: b + 1 for id, b in before.items()})
    drop(n, 201)


# ---- A node that sleeps ----

def asleep(sleep, wake, what):
    n, before, since = watch.home(100), starts(100), time.time()
    sleep(n)
    took = elsewhere(100, n, since, before)
    figure(f"{what}: its machine runs on another", f"{took:.1f} s", "the lock of an NFS server lasts 90 s")
    watch.slept(n)
    awake = time.time()
    wake(n)
    until("it answers", lambda: n.run("true", 10)[0] == 0, 90)
    nap(25)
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
    n, before = watch.home(100), {id: starts(id) for id in machines}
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
    n = watch.home(100)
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


def alone():
    """A machine that has its node for itself: what was tried before may have left several together."""
    def one():
        homes = {id: watch.home(id) for id in machines}
        return next((id for id, n in homes.items() if list(homes.values()).count(n) == 1), None)
    if not one():
        n = watch.home(machines[0])
        empty(n), full(n)
    return until("some machine is alone in its node", one, 60, 1)


def will_not_shut_down():
    """The machine can only leave by stopping, and its guest does not listen to who asks it to shut down. Its power is cut only
    if somebody says so of it."""
    it = alone()
    n, before = watch.home(it), starts(it)
    pid = watch.pid(it, n)
    for o in nodes:
        if o is not n:
            n.must("DELETE", f"/nodes/{o.must('GET', '/nodes')['fingerprint']}")
    try:
        def ask():
            code, p = n.api("POST", "/ha/plan")
            return code == 200 and not p["blockers"] and not p["undecided"] and p
        p = until("a plan", ask, 180, 2)
        say("  plan:", json.dumps(p))
        check([m["id"] for m in p["stops"]] == [it] and p["summary"].startswith("1 machine is shut down") and f"({it})" in p["summary"], "the plan says first which one stops:", p["summary"])
        code, v = n.api("POST", "/ha/maintenance", accepted(p, accept_stops=False))
        check(code == 409 and "accept_stops" in str(v) and f"({it})" in str(v), "without its own yes it is refused:", code, v)
        since = time.time()
        until("maintenance begins", lambda: n.api("POST", "/ha/maintenance", accepted(ask()))[0] == 204, 90, 2)
        until("it is said that it does not shut down", lambda: (m := upkeep(n))["waits"] == it and "has not done it" in m["note"], 180)
        figure("A guest that does not listen is asked to shut down: until it is said that it does not do it", f"{time.time() - since:.0f} s", "90 s after it was asked")
        nap(60)
        check(watch.pid(it, n) == pid and writes(it) and starts(it) == before, "it goes on running, and nobody else starts it:", upkeep(n)["note"])
        full(n)
        until("it is said why it stays", lambda: "accepted to cut its power" in next(m for m in status(n)["machines"] if m["id"] == it)["record"]["note"], 60)
        check(watch.pid(it, n) == pid and starts(it) == before, "the maintenance ends, and it stays where it was")
        settle(it)
        until("maintenance begins again", lambda: (p := ask()) and n.api("POST", "/ha/maintenance", accepted(p))[0] == 204, 180, 2)
        until("it waits again", lambda: upkeep(n)["waits"] == it and "has not done it" in upkeep(n)["note"], 180)
        me = status(n)["node"]
        code, v = n.api("POST", f"/ha/maintenance/{me}/restart", {"machine": it})
        check(code == 409 and "accept_power_cut" in str(v), "it was already asked:", code, v)
        since = time.time()
        until("its power is cut", lambda: n.api("POST", f"/ha/maintenance/{me}/restart", {"machine": it, "accept_power_cut": True})[0] in (200, 204), 60)
        figure("Somebody accepts that its power is cut: it runs on another node", f"{elsewhere(it, n, since, before):.1f} s", "")
        full(n)
        once({it: before + 1})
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
    n = watch.home(100)
    others, before = [o for o in nodes if o is not n], {id: starts(id) for id in machines}
    pids = {id: watch.pid(id, watch.where(id)) for id in machines}
    try:
        answers_late(others[0])
        for turn in range(1 if A.rehearse else 5):
            code, p = n.api("POST", "/ha/plan", limit=60)
            say("  plan:", code, json.dumps(p))
            check(code == 200 and not p["stops"] and not p["undecided"] and all(s["how"] == "live" for s in p["steps"]), "one is late: all move without stopping, to the other one")
            time.sleep(10)
        answers_late(others[1])
        time.sleep(70)
        for turn in range(1 if A.rehearse else 10):
            code, p = n.api("POST", "/ha/plan", limit=60)
            say("  plan:", code, json.dumps(p))
            check(code == 200 and not p["stops"] and any(d["id"] == 100 and "not known since" in d["text"] for d in p["undecided"]), "all are late: it is not known, and nothing stops")
            code, v = n.api("POST", "/ha/maintenance", accepted(p, power=True))
            check(code == 409, "and it does not begin:", code, v)
        def begin():
            code, p = n.api("POST", "/ha/plan", limit=60)
            return code == 200 and p["undecided"] and n.api("POST", "/ha/maintenance", accepted(p, leave=[d["id"] for d in p["undecided"]]))[0] == 204
        until("maintenance begins, and leaves it there", begin, 180, 2)
        nap(120, 20)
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
    n, before = watch.home(100), starts(100)
    n.must("POST", "/vms/100/power/stop")
    nap(25, 20)
    check(not watch.where(100), "switched off by a person, it stays off")
    since = time.time()
    until("it is started", lambda: n.api("POST", "/vms/100/power/start")[0] in (200, 202, 204), 60)
    until("it runs", lambda: watch.began(100, since))
    for k, (what, kill) in enumerate((("QEMU dies", "kill -SEGV {}"), ("The guard of a machine dies", "pkill -9 -f '[o]xhive-vm guard oxhive-100 '"))):
        settle(100)
        n = watch.home(100)
        pid, since = watch.pid(100, n), time.time()
        n.sh(kill.format(pid))
        at = until("it runs again", lambda: watch.where(100) and watch.pid(100, watch.where(100)) != pid and watch.began(100, since + 0.6), 180) - since
        until("it writes", lambda: writes(100))
        figure(f"{what}: it runs again", f"{at:.1f} s", "10 s after the first failure")
        check(starts(100) == before + 2 + k, "once")


# ---- Drives ----

def drive_hangs():
    """The server of the network drive stands still for a minute, and later loses its power. The nodes are well."""
    for what, cut, mend in (("stands still for a minute", store.freeze, store.thaw), ("loses its power for a minute", store.cut_power, store.start)):
        settle()
        before, since = {id: starts(id) for id in machines}, time.time()
        pids = {id: (n := watch.home(id), watch.pid(id, n)) for id in machines}
        cut()
        nap(60, 20)
        mend()
        on = time.time()
        for id in machines:
            until(f"{id} writes", lambda: writes(id), 300)
        figure(f"The network drive {what}: until all the machines write again", f"{time.time() - on:.0f} s", "")
        check(all(watch.pid(id, n) == p and starts(id) == before[id] for id, (n, p) in pids.items()), "they wait for it, and none is ended")
        figure("least that was left of a lease meanwhile", seconds(min((v for id in machines if (v := watch.left(id, since)) is not None), default=None)), "")


def drive_hangs_and_node_dies():
    """The drive does not answer, and the node of the machine loses its power."""
    n, before = watch.home(100), starts(100)
    store.freeze()
    time.sleep(5)
    n.cut_power()
    nap(100, 30)
    check(not watch.where(100), "it does not run without its drive")
    since = time.time()
    store.thaw()
    figure("The drive answers again: a machine whose node died meanwhile runs", f"{elsewhere(100, n, since, before, 400):.1f} s", "it is tried every 10 s")
    n.start()
    once({100: before + 1})


def own_drive_hangs():
    """The drive of the node itself does not answer, with all that Oxhive keeps there."""
    n, before = watch.home(100), starts(100)
    was, seen, since = {m["name"]: m["restarts"] for m in services(n)}, {}, time.time()
    n.sh("dmsetup suspend --nolockfs --noflush oxdata")
    try:
        figure("The drive of a node hangs: its machine runs on another", f"{elsewhere(100, n, since, before):.1f} s", "as with a cut of the network")
        while time.time() - since < (75 if A.rehearse else 170):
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
    turns = 1 if A.rehearse else int(os.environ.get("TURNS", 3))
    row = lambda l: ", ".join(map(seconds, l))
    try:
        for ms in (0, 300) if A.rehearse else (0, 200, 300, 400, 500, 600, 700, 800, 1000):
            calm, out, says, ended = [], [], [], 0
            slow_to(ms)
            for _ in range(turns):
                S.wait_cluster(*nodes, limit=600)
                until("it is protected", lambda: protected(100), 600)
                l = lead(lambda l: watch.where(100) and l is not watch.where(100))
                nap(20, 5)
                since = time.time()
                time.sleep(20)
                calm.append(watch.left(100, since))
                says.append(max(consensus(x)["consensus"]["disk_ms"] for x in nodes))
                n = watch.home(100)
                pid, since = watch.pid(100, n) if n else None, time.time()
                l.sh("pkill -9 -x oxhive-cluster; systemctl stop oxhive", 120)
                nap(45, 25)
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


# After its first instructions it does nothing at all.
IDLE = """
.code16
start: cli; hlt; jmp start
.org 510
.word 0xaa55
"""


def idle():
    """The same ones, and none of them does anything."""
    many(IDLE)


def by_itself(n):
    """What high availability says that it stopped without anybody asking for it."""
    found = collections.defaultdict(list)
    for m in status(n)["machines"]:
        if s := m.get("stopped"):
            found[s["node"], s["why"], s["at"]].append(m["id"])
    return [f"{len(ids)} of {node} at {time.strftime('%X', time.gmtime(at))}: {why} {ids[:5]}" for (node, why, at), ids in found.items()]


def many(source=QUIET):
    """Two hundred protected machines, each one with some work."""
    build(source)
    whole = time.time()
    try:
        many_of_them()
    finally:
        watch.keep(f"{S.work}/load.jsonl")
        watch.tell(whole, "All the time")


def many_of_them():
    most, done = 12 if A.rehearse else int(os.environ.get("MANY", 200)), []
    here = watch.has
    least = lambda ids, since: seconds(min((v for id in ids if (v := watch.left(id, since)) is not None), default=None))
    armed = lambda: len([m for m in status(nodes[0])["machines"] if m["armed"] and m["running"] and m["could_start_on"]]) == len(done)
    spent = lambda n: int(n.sh(f"awk '/^usage_usec/ {{print $2}}' {CGROUP}/cpu.stat"))

    def memory(n, name):
        v = n.sh(f"grep -hE 'RssAnon|VmHWM' /proc/$(pgrep -xo {name})/status")
        return " and ".join(str(int(re.search(rf"{k}:\s+(\d+)", v).group(1)) // 1024) for k in ("RssAnon", "VmHWM"))
    for step in (6, 12) if A.rehearse else (50, 100, 150, 200):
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
        until("the processors and the renewals of all of them are seen", lambda: watch.sees(*done), 60, 5)
        check(not (gone := by_itself(leader())), f"none of {len(done)} was stopped", gone)
        cpu, since = [spent(n) for n in nodes], time.time()
        nap(60, 20)
        took = time.time() - since
        figure(f"{len(done)} protected machines: processor of the servers of each node", ", ".join(f"{(spent(n) - c) / 1e4 / took:.0f} %" for n, c in zip(nodes, cpu)), "of one processor")
        figure("least that was left of a lease in a minute", least(done, since), "about 12 s with one")
        for p in ("oxhive-cluster", "oxhive-ha"):
            figure(f"memory of {p} on each node, its own now and the most of all", ", ".join(memory(n, p) for n in nodes), "MiB")
        l, since = leader(), time.time()
        at = {id: here(id) for id in done}
        sure(all(at.values()), "each one has its process in some node", [id for id in done if not at[id]])
        pids = {id: (n, watch.pid(id, n)) for id, n in at.items() if n and n is not l}
        l.sh("pkill -9 -x oxhive-cluster")
        nap(40, 25)
        figure("The consensus of the leader is killed: least that was left on the other nodes", least(pids, since), "8.4 s with one")
        ended = [(id, n.name) for id, (n, p) in pids.items() if watch.pid(id, n) != p]
        check(pids and not ended, f"no machine of another node was ended, of {len(pids)}", ended)
        S.wait_cluster(*nodes, limit=300)
        check(not (gone := by_itself(leader())), "nor was any stopped later", gone)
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
    for more in (300,) if A.rehearse else (0, 300, 600):
        for leads in (True, False):
            for _ in range(1 if A.rehearse else 3):
                lead(lambda l: (l is watch.where(100)) == leads)
                settle()
                n, before = watch.home(100), starts(100)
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
    "idle": [idle],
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
    if A.group in ("many", "idle"):
        for n in nodes:
            n.sh("fallocate -l 8G /swap && chmod 600 /swap && mkswap -q /swap && swapon /swap && echo '/swap none swap sw 0 0' >>/etc/fstab")
    # Theirs is not enough for the memory that so many say that they have, although they use little of it.
    S.cluster(*nodes, told=20000 if A.group in ("many", "idle") else None)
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
    p.add_argument("--rehearse", action="store_true")
    p.add_argument("--share", default="1/1", help="the cases of the group are dealt among so many, and which one this is")
    A = p.parse_args()
    share, of = map(int, A.share.split("/"))
    disk_of, machines = {}, []
    with Servers(["a", "b", "c", "store"], image=A.image, disks={n: [Disk("10G", name="data")] for n in "abc"}, memory={"store": 700, None: 4300 if A.group in ("many", "idle") else 3200}, cpus={"store": 1, None: 2}, work=A.work) as S:
        *nodes, store = S
        raise_all()
        watch = Watch(nodes)
        if A.group not in ("many", "idle"):
            for i, n in enumerate(nodes[:1] if A.group in ("slow", "memory") else nodes):
                make(n, 100 + i, f"one{i}")
                machines.append(100 + i)
        watch.proves()
        whole = time.time()

        def attempt(case):
            """What broke it, if it did not go through all of its steps."""
            say("==", f"{case.__name__}:", case.__doc__.strip().split("\n")[0])
            why = None
            try:
                if machines:
                    settle()
                case()
            except Exception as e:
                why = e
                say(f"{case.__name__} did not end:", traceback.format_exc())
                for n in nodes:
                    try:
                        if n.on:
                            say("   ", n, "stopped:", by_itself(n))
                        say("   ", n, json.dumps(status(n))[:1500] if n.on else "is off")
                    except Failed as e:
                        say("   ", n, e)
                    except Exception:
                        breaks(f"to say how {n} is:", traceback.format_exc())
                mend_all()
            watch.fine()
            for id in machines:
                check(until("its disk is read", lambda: sectors(id), 200)[3] == 0, f"nobody else wrote on the disk of {id}")
            return why

        def stumbles():
            """What a case leaves cut and stopped when it breaks is put right, and it is said how all was."""
            n = nodes[2]
            n.pull_cable(), S.cut_between(nodes[0], nodes[1]), n.freeze()
            raise KeyError("on purpose")
        for case in GROUPS[A.group][share - 1::of]:
            if A.only and case.__name__ not in A.only:
                continue
            if why := attempt(case):
                check(False, case.__name__, "did not end:", type(why).__name__, why)
                # What is not reached is not rehearsed. And only a trial that is wrong gives another kind than this one.
                if A.rehearse or not isinstance(why, (Failed, subprocess.TimeoutExpired)):
                    breaks(case.__name__, "did not end:", type(why).__name__, why)
        if A.rehearse:
            why = attempt(stumbles)
            sure(isinstance(why, KeyError), "it stumbles as it was asked to:", repr(why))
            S.wait_cluster(*nodes, limit=300)
            if A.group not in ("many", "idle"):
                watch.keep(f"{S.work}/load.jsonl")
                watch.tell(whole, "All the time")
        watch.awake()
        sure(all(watch.lines[n] > 100 for n in nodes), "somebody was looking all the time:", {n.name: watch.lines[n] for n in nodes})
        watch.ended = True
    print("\n| What | Seen | What was known |\n|---|---|---|")
    for f in figures:
        print("|", " | ".join(f), "|")
    for f in failed:
        print("FAILED:", *f)
    for b in broken:
        print("BROKE:", *b)
    say(f"{len(failed)} failed, {len(broken)} faults of the trial itself")
    sys.exit(bool(broken) if A.rehearse else bool(failed or broken))
