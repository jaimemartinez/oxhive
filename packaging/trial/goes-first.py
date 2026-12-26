#!/usr/bin/env python3
"""What the consensus and high availability take to answer in a cluster where every node is full of work: of processor, of
disk and of memory. With the control group `first` and without it, in turns and in the same servers. See docs/RESOURCES.md.

    sudo packaging/trial/goes-first.py --throwaway --image debian-13-generic-amd64.qcow2 --deb FILE [--work DIR] [--rehearse]

Three nodes and a fourth server with the network drive of their machines: see `servers.py`. In each node there is one protected
machine that writes, others that take all the processor, somebody who asks the page without rest, and beside Oxhive a program that writes to
the same drive and another that takes nearly all the memory. Who measures goes before everybody and has its memory locked, so that
what it sees late is late.

With `first`, no machine may end, no node may be taken for lost, and nothing may take longer than what the cluster itself waits.
Without it there are only figures. It takes about 35 minutes, or 14 with --rehearse."""
import argparse, json, os, sys, threading, time, traceback

sys.dont_write_bytecode = True
import servers
from servers import Failed, Servers, check, failed, protect, say, small_machine, until

GROUP = "/sys/fs/cgroup/system.slice/oxhive.service"
SEEN = "/run/of-trial-watch"
FILE = "/etc/systemd/system/oxhive.service.d/of-trial.conf"
LIMIT = 5.0     # What the cluster waits for one of its changes (oxhive-cluster, node.rs), in seconds
STOPS = 3.0     # What a node leaves itself to stop a machine before its lease ends (oxhive-ha, model.rs), in seconds
# It only turns, and lets the BIOS attend to its clock.
TURNS = b"\xfb\xeb\xfe".ljust(510, b"\0") + b"\x55\xaa"

WATCH = r'''
import ctypes, glob, http.client, json, os, socket, sys, threading, time
if ctypes.CDLL(None).mlockall(3): sys.exit("its memory cannot be locked")
token = open("/var/lib/oxhive/cluster/api.token").read().strip()
out, lock = open("/run/of-trial-watch", "w", buffering=1), threading.Lock()

def tell(kind, at, **v):
    with lock:
        out.write(json.dumps({"kind": kind, "at": at, **v}) + "\n")

def ask(port, method, path, body=None):
    began = time.monotonic()
    try:
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
        c.request(method, path, body, {"authorization": "Bearer " + token, "content-type": "application/json"})
        r = c.getresponse()
        text, code = r.read(), r.status
        c.close()
    except (OSError, http.client.HTTPException) as e:
        text, code = str(e).encode(), 0
    return began, time.monotonic() - began, code, text

def state():
    at, took, code, text = ask(8701, "GET", "/v1/state")
    v = json.loads(text) if code == 200 else {}
    tell("state", at, took=took, code=code, quorum=v.get("quorum"), missing=v.get("missing"), **{k: v.get("consensus", {}).get(k) for k in ("term", "leader", "disk_ms")})

def write():
    # Something that is not there is deleted: it is answered once most of them wrote it down, and it leaves nothing.
    at, took, code, text = ask(8701, "PUT", "/v1/records/of-trial", '{"expect":0}')
    tell("write", at, took=took, code=code, why="" if code == 200 else text.decode(errors="replace")[:200])

def ha():
    at, took, code, _ = ask(8095, "GET", "/v1/ha")
    tell("ha", at, took=took, code=code)

def lease(path):
    try:
        s = socket.socket(socket.AF_UNIX); s.settimeout(2)
        s.connect(path); s.sendall(b'{"ask":"status"}\n')
        until = json.loads(s.makefile().readline())["until"]; s.close()
        return until / 1000 - time.clock_gettime(time.CLOCK_BOOTTIME) if until else None
    except (OSError, ValueError, KeyError):
        return None

def module(name):
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            head, _, rest = open(f"/proc/{p}/stat").read().rpartition(")")
            if head.split("(", 1)[1] == name:
                rest = rest.split()
                return {"pid": int(p), "faults": int(rest[9]), "mib": int(rest[21]) * 4 / 1024, "group": open(f"/proc/{p}/cgroup").read().strip().rsplit("/", 1)[1]}
        except (OSError, IndexError):
            pass

def node():
    at = time.monotonic()
    disks = [l.split() for l in open("/proc/diskstats")]
    try:
        first = dict(l.split() for l in open("/sys/fs/cgroup/system.slice/oxhive.service/first/cpu.stat"))
    except OSError:
        first = {}
    tell("node", at, cpu=[int(x) for x in open("/proc/stat").readline().split()[1:9]], free=next(int(l.split()[1]) // 1024 for l in open("/proc/meminfo") if l.startswith("MemAvailable")),
         written=sum(int(d[9]) for d in disks if d[2].startswith("vd") and d[2].isalpha()) * 512, first={k: int(first[k]) for k in ("usage_usec", "nr_throttled", "throttled_usec") if k in first},
         modules={n: module(n) for n in ("oxhive-cluster", "oxhive-ha")}, leases=[x for p in glob.glob("/var/lib/oxhive/vms/*/guard.sock") if (x := lease(p)) is not None])

def over(f, every):
    due = time.monotonic()
    while True:
        due += every
        wait = due - time.monotonic()
        if wait > 0:
            time.sleep(wait)
            # Of whoever measures: this has to be nearly nothing.
            tell("late", due, took=time.monotonic() - due)
        else:
            due = time.monotonic()
        f()

for f, every in ((write, 0.5), (ha, 1), (node, 1)):
    threading.Thread(target=over, args=(f, every), daemon=True).start()
over(state, 0.5)
'''

TAKES = r'''
import mmap, sys, time
least, held = int(sys.argv[1]), []
while True:
    free = next(int(l.split()[1]) // 1024 for l in open("/proc/meminfo") if l.startswith("MemAvailable"))
    if free > least * 1.2:
        held.append(mmap.mmap(-1, max(1, min(64, free - least)) << 20, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS))
    elif free < least * 0.6 and held:
        held.pop().close()
    for m in held:
        for at in range(0, len(m), 4096):
            m[at] = 1
    time.sleep(0.1 if free > least * 1.2 else 0.5)
'''


def turner(server, id, name):
    """A machine that wants all the processor and nothing else."""
    real, servers.sector = servers.sector, lambda work: TURNS
    try:
        small_machine(server, id, name)
    finally:
        servers.sector = real


def qemus(nodes):
    """Of each machine, the server where it is and its process."""
    out = {}
    for s in nodes:
        # From the beginning of the line, or it would find the shell that asks.
        for line in s.run("pgrep -af '^[^ ]*qemu-system[^ ]* .*-name oxhive-[0-9]'", 60)[1].splitlines():
            out.setdefault(int(line.split("-name oxhive-", 1)[1].split()[0]), []).append((s.name, int(line.split()[0])))
    return out


def all_run(nodes, ids):
    """One that ended in the turn before runs again. High availability starts the protected ones by itself."""
    there = qemus(nodes)
    for i in set(ids) - set(there):
        if i >= 200:
            nodes[(i - 200) // 10].api("POST", f"/vms/{i}/power/start")
    return set(there) == set(ids) and all(len(v) == 1 for v in there.values())


class Work:
    """All that each node has to do, until it is over."""

    def __init__(self, nodes, least):
        self.nodes, self.ended, self.pages, self.threads = nodes, False, {s.name: [0, 0, 0.0] for s in nodes}, []
        self.lock = threading.Lock()
        for s in nodes:
            s.sh("""systemd-run -q --collect --unit=of-trial-disk sh -c 'while :; do
                dd if=/dev/zero of=/var/tmp/of-trial bs=1M count=512 oflag=direct conv=notrunc; dd if=/dev/zero of=/var/tmp/of-trial bs=4k count=500 oflag=direct,dsync conv=notrunc; done'""")
            s.sh(f"systemd-run -q --collect --unit=of-trial-memory python3 /root/takes.py {least}")
            for _ in range(4):
                self.threads.append(threading.Thread(target=self.ask, args=(s,), daemon=True))
        for t in self.threads:
            t.start()

    def ask(self, s):
        while not self.ended:
            began = time.time()
            good = s.api("GET", "/vms", limit=60)[0] == 200
            with self.lock:
                p = self.pages[s.name]
                p[0 if good else 1] += 1
                p[2] = max(p[2], time.time() - began)

    def end(self):
        self.ended = True
        dead = [(s.name, u) for s in self.nodes for u in ("disk", "memory") if s.run(f"systemctl is-active of-trial-{u}", 120)[0] != 0]
        for s in self.nodes:
            s.sh("systemctl stop of-trial-disk of-trial-memory; true", 180)
        for t in self.threads:
            t.join(90)
        return dead


def part(values, share):
    v = sorted(values)
    return v[min(len(v) - 1, int(len(v) * share))] if v else 0.0


def read(s, since, seconds):
    """What was seen in a node from then on, for as long as it had work."""
    lines = [json.loads(l) for l in s.sh(f"cat {SEEN}", 120).splitlines() if l.endswith("}")]
    before = [l for l in lines if l["at"] < since and l["kind"] == "state" and l["code"] == 200]
    of = {k: [l for l in lines if l["kind"] == k and since <= l["at"] <= since + seconds] for k in ("state", "write", "ha", "node", "late")}
    if not before or any(len(v) < 5 for v in of.values()):
        raise Failed(f"{s.name}: too little was seen: {len(before)} before, {({k: len(v) for k, v in of.items()})}")
    a, b = of["node"][0], of["node"][-1]
    took, cpu = b["at"] - a["at"], [y - x for x, y in zip(a["cpu"], b["cpu"])]
    out = {k: {"typical": part([l["took"] for l in of[k]], 0.5), "p99": part([l["took"] for l in of[k]], 0.99), "worst": max(l["took"] for l in of[k]), "many": len(of[k]), "bad": [l for l in of[k] if l["code"] != 200]} for k in ("state", "write", "ha")}
    said = [l for l in of["state"] if l["code"] == 200]
    pairs = [(x, y) for x, y in zip(of["node"], of["node"][1:]) if x["first"] and y["first"]]
    each = [(y["first"]["usage_usec"] - x["first"]["usage_usec"]) / 1e6 / (y["at"] - x["at"]) for x, y in pairs]
    faults = {n: b["modules"][n]["faults"] - a["modules"][n]["faults"] for n in a["modules"] if a["modules"][n] and b["modules"][n] and a["modules"][n]["pid"] == b["modules"][n]["pid"]}
    return out | {
        "began": before[-1]["term"], "terms": sorted({l["term"] for l in said}), "missing": sorted({n for l in said for n in l["missing"] or []}), "without": sum(not l["quorum"] for l in said),
        "lease": min((x for l in of["node"] for x in l["leases"]), default=None), "disk_ms": max((l["disk_ms"] or 0 for l in said), default=0),
        "late": max(l["took"] for l in of["late"]), "busy": 1 - (cpu[3] + cpu[4]) / sum(cpu), "steal": cpu[7] / sum(cpu), "free": min(l["free"] for l in of["node"]), "free_typical": part([l["free"] for l in of["node"]], 0.5),
        "written": (b["written"] - a["written"]) / took / (1 << 20), "used": sum(each) / len(each) if each else None, "used_worst": max(each, default=None),
        "held_back": (pairs[-1][1]["first"]["throttled_usec"] - pairs[0][0]["first"]["throttled_usec"]) / 1e6 if pairs else None,
        "faults": faults, "mib": {n: round(m["mib"]) for n, m in b["modules"].items() if m}, "same": len(faults) == 2}


def turn(all_, nodes, ids, first, seconds, least):
    """All of it once, with that group or without it."""
    name = "with `first`" if first else "without it"
    say(f"== {name}")
    for s in nodes:
        s.sh(f"mkdir -p {os.path.dirname(FILE)} && printf '[Service]\\nEnvironment={'' if first else 'OXHIVE_WITHOUT_FIRST=1'}\\n' >{FILE} && systemctl daemon-reload && systemctl restart oxhive", 120)
        all_.wait_cluster(*nodes)
    for s in nodes:
        where = s.sh("for m in oxhive-cluster oxhive-ha; do sed 's,.*/,,' /proc/$(pgrep -xo $m)/cgroup; done").split()
        if where != ["first" if first else "manager"] * 2:
            raise Failed(f"{s.name}: {name} they are in {where}, so nothing would be compared")
    until("all the machines run", lambda: all_run(nodes, ids), 240, 3)
    for s in nodes:
        s.sh(f"systemctl stop of-trial-watch 2>/dev/null; rm -f {SEEN}; systemd-run -q --collect --unit=of-trial-watch -p CPUSchedulingPolicy=fifo -p CPUSchedulingPriority=50 -p LimitMEMLOCK=infinity -p OOMScoreAdjust=-1000 python3 /root/watch.py")
    before = qemus(nodes)
    time.sleep(8)
    since = {s.name: float(s.sh("cut -d' ' -f1 /proc/uptime")) for s in nodes}
    work = Work(nodes, least)
    try:
        time.sleep(seconds)
    finally:
        dead = work.end()
    # What was asked last has the time to be answered, or to be given up: it is told only then.
    time.sleep(20)
    seen = {s.name: read(s, since[s.name], seconds) for s in nodes}
    for s in nodes:
        s.sh("systemctl stop of-trial-watch", 60)
    after = qemus(nodes)
    ended = {i: (before[i], after.get(i)) for i in before if after.get(i) != before[i]}
    killed = {s.name: k for s in nodes if (k := s.run(f"journalctl -k --no-pager -o cat --since '-{int(seconds + 180)} s' | grep -iE 'out of memory|oom-kill' | tail -3", 60)[1].strip())}

    for n, v in seen.items():
        good, bad, worst = work.pages[n]
        say(f"{n}: processor {v['busy'] * 100:.0f} % busy ({v['steal'] * 100:.0f} % taken by the computer), {v['written']:.0f} MiB/s written, {v['free_typical']} MiB of memory left and {v['free']} at the least; the page answered {good} times, {bad} not, the worst in {worst:.1f} s")
        for k, what in (("state", "the cluster says its state"), ("write", "the cluster writes something"), ("ha", "high availability says its state")):
            say(f"     {what:<34} typical {v[k]['typical'] * 1000:7.0f} ms, 99 of 100 {v[k]['p99'] * 1000:7.0f}, worst {v[k]['worst'] * 1000:7.0f}, of {v[k]['many']}, without answer {len(v[k]['bad'])}")
        say(f"     terms {v['began']} then {v['terms']}; missing {v['missing']}; without majority {v['without']}; least that a lease had left {v['lease'] and round(v['lease'], 1)} s; its drive {v['disk_ms']} ms; whoever measures, late by {v['late'] * 1000:.0f} ms at the most")
        used = "" if v["used"] is None else f"the group used {v['used']:.3f} cores, {v['used_worst']:.3f} in its worst second, and was held back {v['held_back']:.2f} s; "
        say(f"     {used}read again from the drive {v['faults']}; memory in MiB {v['mib']}")
    # Without all of this it was not full, and what it answered says nothing.
    for n, v in seen.items():
        lacks = [w for w, bad in (("processor", v["busy"] < 0.9), ("writes", v["written"] < 5), ("memory", v["free_typical"] > least * 2), ("page", not work.pages[n][0]), ("measure", v["late"] > 0.5)) if bad]
        if lacks or dead:
            raise Failed(f"{n} was not full, or whoever measures was late: {lacks}, ended by themselves: {dead}, {killed}")

    end = {
        "no machine ended": (not ended, ended or f"{len(before)} go on", killed or ""),
        "no node was taken for lost": (not any(v["missing"] or v["without"] for v in seen.values()), {n: (v["missing"], v["without"]) for n, v in seen.items()}),
        "nor was there another election": (all(v["terms"] == [v["began"]] for v in seen.values()), {n: (v["began"], v["terms"]) for n, v in seen.items()}),
        "both modules went on": (all(v["same"] for v in seen.values()), {n: v["mib"] for n, v in seen.items()}),
        f"all was answered, in less than {LIMIT:.0f} s": (not any(v[k]["bad"] or v[k]["worst"] >= LIMIT for v in seen.values() for k in ("state", "write", "ha")), {n: {k: (round(v[k]["worst"], 2), [(b["code"], b.get("why")) for b in v[k]["bad"][:2]]) for k in ("state", "write", "ha")} for n, v in seen.items()}),
        f"every lease was renewed with more than {STOPS:.0f} s left": (all(v["lease"] is not None and v["lease"] > STOPS for v in seen.values()), {n: v["lease"] and round(v["lease"], 1) for n, v in seen.items()}),
    }
    for what, (good, *more) in end.items():
        if first:
            check(good, what, *more)
        else:
            say("      without it:", what, "is", bool(good), *more)
    all_.wait_cluster(*nodes, limit=300)
    return first, seen


def main(a):
    with Servers(["a", "b", "c", "store"], image=a.image, cpus=1, memory={"store": 1024, None: 3072}, work=a.work) as all_:
        *nodes, store = all_
        if not nodes[0].kvm:
            raise Failed("the servers have no KVM, and without it the machines are not like the real ones")
        all_.install(a.deb, on=nodes)
        all_.cluster(*nodes)
        all_.pair(*nodes)
        all_.nfs(store, on=nodes)
        ids = []
        for i, s in enumerate(nodes):
            s.sh("cat >/root/watch.py", input=WATCH)
            s.sh("cat >/root/takes.py", input=TAKES)
            small_machine(s, 100 + i, f"kept-{s.name}")
            protect(s, 100 + i)
            for k in range(2):
                turner(s, 200 + 10 * i + k, f"turns-{s.name}{k}")
            ids += [100 + i, 200 + 10 * i, 201 + 10 * i]
        turns = [turn(all_, nodes, ids, first, 60 if a.rehearse else 240, a.least) for first in ((True, False) if a.rehearse else (True, False, False, True))]
        say("== all the turns: the worst of the three nodes, in ms")
        for k, what in (("state", "the cluster says its state"), ("write", "the cluster writes something"), ("ha", "high availability says its state")):
            for first in (True, False):
                mine = [seen for f, seen in turns if f == first]
                say(f"MEASURE {what:<34} {'with `first`' if first else 'without it  '}", "; ".join(f"typical {max(v[k]['typical'] for v in t.values()) * 1000:.0f}, 99 of 100 {max(v[k]['p99'] for v in t.values()) * 1000:.0f}, worst {max(v[k]['worst'] for v in t.values()) * 1000:.0f}" for t in mine))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--work", default="/var/tmp/oxhive-first")
    p.add_argument("--least", type=int, default=150, help="MiB of memory that are left in each node")
    p.add_argument("--rehearse", action="store_true", help="one turn of each, and shorter")
    a = p.parse_args()
    broke = None
    try:
        main(a)
    except (Failed, OSError, KeyError, TypeError, ValueError, IndexError) as e:
        broke = f"{type(e).__name__}: {e}"
        traceback.print_exc()
    for f in failed:
        print("FAIL", *f if isinstance(f, (tuple, list)) else (f,))
    if broke:
        print("BROKE", broke)
    print(f"{len(failed)} failed, {int(broke is not None)} broke")
    sys.exit(1 if failed else 2 if broke else 0)
