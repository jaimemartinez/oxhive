"""Real systems that do all the work that they are asked for and say how much of it they got, for the trials of a node that
is short of something. Each one is a cloud image with a small server inside, reached through a port of the node."""
import http.client, json, os, re, subprocess, sys, time

sys.dont_write_bytecode = True
import installed as t
from installed import check, wait

# Inside of the machine. What it counts is what its own programs have done, by its own clock.
GUEST = r'''#!/usr/bin/python3
import hashlib, json, mmap, multiprocessing as mp, os, random, socket, subprocess, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
WHAT = ("work", "bytes", "ops", "waited_ns", "worst_ns", "pieces", "error")
mp.set_start_method("fork")
jobs, got = {}, mp.Array("Q", 1)

def cpu(c):
    data = b"x" * 4096
    while True:
        for _ in range(200):
            hashlib.sha256(data).digest()
        c[0] += 200

def piece(seed, i, size):
    """Tells itself apart from any other one, and from half of itself."""
    return (hashlib.sha256(b"%d %d" % (seed, i)).digest() * (size // 32))[:size]

def disk(c, dev, block=1 << 20, span=512, read=False, spread=False, seed=0):
    """With a seed, numbered pieces from the beginning until the disk ends, each one confirmed before the next."""
    f = os.open(dev, os.O_RDWR | os.O_DIRECT | (os.O_DSYNC if seed else 0))
    room, buf, i = os.lseek(f, 0, os.SEEK_END) if seed else span << 20, mmap.mmap(-1, block), 0
    buf.write(os.urandom(block))
    while not seed or (i + 1) * block <= room:
        if seed:
            buf[:] = piece(seed, i, block)
        at = (random.randrange(room // block) if spread else i % (room // block)) * block
        began = time.monotonic_ns()
        try:
            n = os.preadv(f, [buf], at) if read else os.pwritev(f, [buf], at)
        except OSError as e:
            c[6] = e.errno
            return
        took = time.monotonic_ns() - began
        c[1] += n; c[2] += 1; c[3] += took; c[4] = max(c[4], took); i += 1; c[5] = i

def send(c, to):
    s, data = socket.create_connection((to, 9000)), b"x" * 65536
    while True:
        c[1] += s.send(data)

def memory(c, mib):
    """Has it and goes on using it: nothing of it is free for anybody."""
    m = mmap.mmap(-1, mib << 20)
    while True:
        for at in range(0, len(m), 4096):
            m[at] = (m[at] + 1) & 255
            c[0] += 1

def sink():
    s = socket.create_server(("", 9000))
    def one(c):
        while n := len(c.recv(1 << 18)):
            with got.get_lock():
                got[0] += n
    while True:
        threading.Thread(target=one, args=(s.accept()[0],), daemon=True).start()

def verify(dev, seed, pieces, block=1 << 20):
    f, bad = os.open(dev, os.O_RDONLY | os.O_DIRECT), []
    buf = mmap.mmap(-1, block)
    for i in range(pieces):
        os.preadv(f, [buf], i * block)
        if buf[:] != piece(seed, i, block):
            bad.append(i)
    return bad

class Ask(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def say(self, v):
        b = json.dumps(v).encode()
        self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self):
        mem = {l.split(":")[0]: int(l.split()[1]) for l in open("/proc/meminfo")}
        # With this kind of balloon Linux goes on counting in MemTotal what was asked back from it.
        seen = dict(l.split() for l in open("/proc/vmstat"))
        mem["Has"] = mem["MemTotal"] - (int(seen["balloon_inflate"]) - int(seen["balloon_deflate"])) * 4
        steal = int(open("/proc/stat").readline().split()[8])
        v = {"at": time.monotonic(), "jobs": {n: dict(zip(WHAT, c)) for n, (_, c) in jobs.items()}, "received": got[0], "mem": mem, "steal": steal, "kinds": open("/proc/stat").readline()}
        for _, c in jobs.values():
            c[4] = 0
        self.say(v)
    def do_POST(self):
        b = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if self.path == "/run":
            for j in b:
                c = mp.Array("Q", len(WHAT), lock=False)
                name, of = j.pop("name"), {"cpu": cpu, "disk": disk, "send": send, "memory": memory}[j.pop("of")]
                p = mp.Process(target=of, args=(c,), kwargs=j, daemon=True)
                p.start(); jobs[name] = (p, c)
            return self.say(True)
        if self.path == "/stop":
            for n in [n for n in jobs if not b or n in b]:
                p, _ = jobs.pop(n); p.kill(); p.join()
            return self.say(True)
        if self.path == "/disks":
            # The order in which Linux names them is not the one in which they were added, and one may have the first settings.
            all_ = [l.split() for l in subprocess.run(["lsblk", "-bdno", "NAME,SIZE,RO,TYPE"], stdout=subprocess.PIPE, text=True).stdout.splitlines()]
            system = os.path.basename(os.path.realpath(subprocess.run(["findmnt", "-no", "SOURCE", "/"], stdout=subprocess.PIPE, text=True).stdout.strip()))
            return self.say([["/dev/" + n, int(size)] for n, size, ro, kind in all_ if kind == "disk" and ro == "0" and not system.startswith(n)])
        if self.path == "/verify":
            return self.say(verify(**b))
        r = subprocess.run(["sh", "-c", b], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.say([r.returncode, r.stdout])

if __name__ == "__main__":
    threading.Thread(target=sink, daemon=True).start()
    ThreadingHTTPServer(("", 8000), Ask).serve_forever()
'''
UNIT = """[Unit]
Description=Work for a trial
After=network.target
[Service]
ExecStart=/usr/local/sbin/trial-load
# It answers also when its own work wants everything.
Nice=-10
Restart=on-failure
[Install]
WantedBy=multi-user.target
"""


class Broke(Exception):
    """The trial could not get to where it looks: it says nothing of Oxhive, neither good nor bad."""


def must(*a):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise SystemExit(f"{' '.join(a)}: {r.stdout.strip()}")
    return r.stdout.strip()


def prepare(image, work):
    """The cloud image with the program inside, to be imported."""
    raw, at = f"{work}/disk.raw", f"{work}/mounted"
    must("qemu-img", "convert", "-O", "raw", image, raw)
    loop = must("losetup", "-fP", "--show", raw)
    must("udevadm", "settle")
    os.makedirs(at, exist_ok=True)
    must("mount", loop + "p1", at)
    try:
        for path, text, mode in (("usr/local/sbin/trial-load", GUEST, 0o755), ("etc/systemd/system/trial-load.service", UNIT, 0o644)):
            with open(f"{at}/{path}", "w") as f:
                f.write(text)
            os.chmod(f"{at}/{path}", mode)
        wants = f"{at}/etc/systemd/system/multi-user.target.wants"
        os.makedirs(wants, exist_ok=True)
        os.symlink("/etc/systemd/system/trial-load.service", f"{wants}/trial-load.service")
    finally:
        must("umount", at)
        must("losetup", "-d", loop)
    must("qemu-img", "convert", "-O", "qcow2", raw, f"{work}/ready.qcow2")
    os.remove(raw)
    return f"{work}/ready.qcow2"


class Node(t.Api):
    def login(self):
        first = wait(t.password)
        if not wait(lambda: self.call("POST", "/login", {"user": "admin", "password": first})[0] == 200):
            raise SystemExit("the page does not let the administrator in")

    def get(self, path):
        s, v = self.call("GET", path)
        if s != 200:
            raise SystemExit(f"GET {path}: {s} {v}")
        return v

    def tried(self, method, path, body=None):
        """How it ended: nothing if it went well, or the reason."""
        s, v = self.call(method, path, body)
        if s == 202:
            def ended():
                x = self.call("GET", f"/tasks/{v['task']}")[1]
                return x if isinstance(x, dict) and x.get("state") in ("ok", "error") else None
            v = wait(ended, 900)
            return None if v and v["state"] == "ok" else (v or {}).get("message") or "it did not end"
        return None if s < 300 else (v.get("message") if isinstance(v, dict) else v) or str(s)

    def do(self, method, path, body=None):
        why = self.tried(method, path, body)
        if why:
            raise SystemExit(f"{method} {path}: {why}")

    def upload(self, name, path):
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=600)
        with open(path, "rb") as f:
            c.request("PUT", f"/api/imports/{name}", f, {"x-oxhive": "1", "cookie": self.cookie, "content-length": str(os.path.getsize(path))})
            r = c.getresponse()
        if r.status >= 300:
            raise SystemExit(f"the image is not taken: {r.status} {r.read()[:500]}")

    def change(self, change):
        """What the networks have to be, as the page asks for it."""
        def there():
            s, v = self.call("GET", "/networks")
            return v["data"] if s == 200 and v["state"] == "ok" else None
        now = wait(there)
        if not now:
            raise SystemExit(f"no networks: {self.call('GET', '/networks')}")
        intent = now["intent"]
        change(now["node"], intent)
        self.do("PUT", "/networks", {"revision": now["revision"], "intent": intent})
        pending = there()["pending"]
        if pending:
            self.do("POST", "/networks/confirm", {"id": pending["id"]})

    def network(self, name, cidr, gateway):
        self.change(lambda node, intent: intent.update(networks=[{"name": name, "kind": {"local": {"node": node}}, "cidrs": [cidr], "gateway": gateway}]))

    def allow(self, name, sources, targets, *services):
        """Machines do not reach each other, not even in the same network, until a rule says so."""
        groups = [{"name": f"{name}-{end}", "vms": [f"vm-{m.id}" for m in all_]} for end, all_ in (("from", sources), ("to", targets))]
        rule = {"name": name, "from": {"group": f"{name}-from"}, "to": f"{name}-to", "services": list(services)}
        self.change(lambda _, intent: (intent["groups"].extend(groups), intent["rules"].append(rule)))


class Machine:
    def __init__(self, node, image, id, cores, memory=1536, disks=(), cards=(), **resources):
        """Its first disk is the system, and the ones of `disks` are for the work: see `work`."""
        self.node, self.id, self.port, self.cores = node, id, 20000 + id, cores
        name = f"load-{id}.qcow2"
        node.upload(name, image)
        node.do("POST", f"/imports/{name}", {"id": id, "name": f"load-{id}", "cores": cores, "memory_mib": memory, "bus": "virtio",
                "guest": {"hostname": f"load-{id}", "user": "trial", "agent": False, "network": {"mode": "dhcp"}}})
        first = {"mode": "user", "forwards": [{"host": self.port, "guest": 8000}]}
        self.settings(lambda s: s.update(networks=[{**first, "slot": s["networks"][0]["slot"]}, *cards]))
        for d in disks:
            node.do("POST", f"/vms/{id}/disks", {"bus": "virtio", **d})
        if resources:
            self.gets(**resources)

    def settings(self, change):
        s = self.node.get(f"/vms/{self.id}")["settings"]
        change(s)
        self.node.do("PUT", f"/vms/{self.id}", s)

    def gets(self, **resources):
        """What it is given of the node, instead of what it had."""
        self.settings(lambda s: s.update(resources={"importance": "normal", **resources}))

    def start(self):
        self.node.do("POST", f"/vms/{self.id}/power/start")

    def ready(self):
        began = time.monotonic()
        if not wait(lambda: self.answers(), 300):
            from inside import CONSOLE
            print(subprocess.run([sys.executable, "-c", CONSOLE, str(self.id), self.node.cookie], stdout=subprocess.PIPE, text=True).stdout[-6000:], flush=True)
            raise SystemExit(f"machine {self.id} does not answer: {self.node.get(f'/vms/{self.id}')}")
        print(f"machine {self.id} answers after {time.monotonic() - began:.0f} s", flush=True)
        # What the first start of a system does is not what is measured.
        self.sh("cloud-init status --wait")
        return self

    def answers(self):
        try:
            return self.ask("GET", "/", limit=5)
        except (OSError, http.client.HTTPException, ValueError):
            return None

    def work(self, gib):
        """The device of the disk for the work that has that size."""
        found = [d for d, size in self.ask("POST", "/disks", {}) if size == gib << 30]
        if len(found) != 1:
            raise Broke(f"machine {self.id} has {len(found)} disks of {gib} GiB for the work: {self.sh('lsblk -b')}")
        return found[0]

    def join(self, address):
        """Gives its address to the card that does not go out through the node."""
        self.sh(f"out=$(ip -o route show default | sed 's/.* dev \\([^ ]*\\).*/\\1/' | head -1); for d in /sys/class/net/*; do d=${{d##*/}}; [ $d = lo ] || [ $d = $out ] || {{ ip link set $d up; ip addr replace {address} dev $d; }}; done")

    def works(self, *names):
        """What was asked of it is really being done, or what is measured says nothing."""
        a = self.now()["jobs"]
        time.sleep(5)
        b = self.now()["jobs"]
        for n in names:
            if b[n]["error"] or b[n]["bytes"] <= a[n]["bytes"]:
                raise Broke(f"machine {self.id} does not do its work {n}: {b[n]}")

    def connects(self, address, port=9000):
        """Nothing if it does, or why not."""
        said = self.sh(f"python3 -c 'import socket; socket.create_connection((\"{address}\", {port}), 3)' 2>&1 | tail -1")
        return said or None

    def ask(self, method, path, body=None, limit=600):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=limit)
        c.request(method, path, None if body is None else json.dumps(body))
        return json.loads(c.getresponse().read())

    def sh(self, text):
        return self.ask("POST", "/sh", text)[1].strip()

    def run(self, **jobs):
        """By name: {"of": what it does, …}."""
        self.ask("POST", "/run", [{"name": n, **j} for n, j in jobs.items()])

    def busy(self):
        """All the processor that it can use."""
        self.run(**{f"cpu{i}": {"of": "cpu"} for i in range(self.cores)})

    def stop(self, *names):
        self.ask("POST", "/stop", names)

    def now(self):
        return self.ask("GET", "/")

    def view(self):
        return self.node.get(f"/vms/{self.id}")

    def gives(self):
        """Without this nobody can ask it for memory, and that nothing is asked of it says nothing."""
        there = wait(lambda: (self.view()["share"] or {}).get("memory_available") is not None, 60)
        return check(there, "a machine made from an image can be asked for its memory", self.id, self.view()["settings"].get("give_back"), self.view()["share"])


GIB = 1 << 30
TAKE = """import ctypes, mmap, sys
if ctypes.CDLL(None).mlockall(3): sys.exit('its memory cannot be kept out of the swap')
held = []
for line in sys.stdin:
    m = mmap.mmap(-1, int(line) << 20, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
    for at in range(0, len(m), 4096): m[at] = 1
    held.append(m)
    print('held', flush=True)"""


def meminfo(name):
    return int(next(l for l in open("/proc/meminfo") if l.startswith(name + ":")).split()[1]) << 10


def gib(v):
    return f"{v / GIB:.1f} GiB"


class Taker:
    """Something else of the node that wants memory, a part each time, and keeps it: it cannot go to the swap."""
    def __init__(self):
        self.p, self.taken = subprocess.Popen([sys.executable, "-c", TAKE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True), 0
        # If there is not enough after all, it is this one that ends and not a machine.
        with open(f"/proc/{self.p.pid}/oom_score_adj", "w") as f:
            f.write("1000")

    def take(self, mib):
        try:
            print(mib, file=self.p.stdin, flush=True)
            said = self.p.stdout.readline().strip()
        except BrokenPipeError:
            said = ""
        if said != "held":
            raise Broke(f"what takes the memory ended with {self.taken} MiB: {said}")
        self.taken += mib

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.p.kill()
        self.p.wait()


def machines_in_swap():
    kib = 0
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            of = dict(l.split(":", 1) for l in open(f"/proc/{pid}/status"))
        except OSError:
            continue
        if of["Name"].strip().startswith("qemu-system"):
            kib += int(of.get("VmSwap", "0").split()[0])
    return kib << 10


class Pressed:
    """What was seen in `press`. `now` is what each machine had in the end, and `early` that somebody was asked before it was needed."""
    given = early = False
    when, after, now = "nobody was asked", "", []


def press(other, total, can, has, enough, more=lambda: "", seconds=180):
    """Takes the memory of the node until less than what makes Oxhive ask for it, a tenth, `can` be had, and keeps it like that
    until what the machines `has` is `enough`. That nobody is asked only says something if it was short for long enough to be seen,
    and it does not stay so by itself: guests go on giving back what they have free, and others go to the swap."""
    tenth, aim, p, begun, had = total * 0.1, total * 0.07, Pressed(), time.time(), has()
    lowest, since, longest, first, told = can(), None, 0, None, None
    p.now = had

    def tell(when):
        left = can()
        print(f"   {when}: {other.taken} MiB taken; {gib(meminfo('MemFree'))} free, {gib(meminfo('MemAvailable'))} available{more()}: {left * 100 / total:.1f} % can be had. "
              f"In swap {gib(meminfo('SwapTotal') - meminfo('SwapFree'))}, of machines {gib(machines_in_swap())}. The machines have {' '.join(str(round(v)) for v in p.now)} MiB", flush=True)

    tell("before")
    while not enough(p.now):
        left = can()
        lowest = min(lowest, left)
        if left < tenth * 0.95:
            since = since or time.time()
            first = first or since
            longest = max(longest, time.time() - since)
        else:
            since = None
        if time.time() - (first or begun) > (seconds if first else 300):
            break
        if left > aim:
            # Less each time that it is near, to see when it is asked.
            other.take(256 if left > tenth * 1.5 else 64)
            lowest = min(lowest, can())
        else:
            time.sleep(1)
        p.now = has()
        if p.when == Pressed.when and any(n < h - 1 for n, h in zip(p.now, had)):
            p.early, p.when = lowest > tenth * 1.1, f"{lowest * 100 / total:.1f} % could be had at the least before the first was asked"
            tell(f"{time.time() - begun:.0f} s, asked for the first time")
        if told is None or time.time() - told[0] >= 15 or other.taken - told[1] >= 1024:
            told = time.time(), other.taken
            tell(f"{time.time() - begun:.0f} s")
    tell("at the end")
    p.given = enough(p.now)
    p.after = f"{time.time() - first:.0f} s after it was short, {longest:.0f} of them in a row" if first else "and it was never short"
    if not p.given and longest < 60:
        raise Broke(f"the node was not short for a minute, only {longest:.0f} s, so nobody had to be asked: {other.taken} MiB were taken, and {lowest * 100 / total:.1f} % could be had at the least")
    return p


def between(a, b):
    """What each job of a machine did for each second of its own clock."""
    took, out = b["at"] - a["at"], {"received": (b["received"] - a["received"]) / (b["at"] - a["at"])}
    for n, j in b["jobs"].items():
        before = a["jobs"].get(n, dict.fromkeys(j, 0))
        d = {k: j[k] - before[k] for k in j}
        out[n] = {"work": d["work"] / took, "bytes": d["bytes"] / took, "ops": d["ops"] / took, "ms": d["waited_ns"] / 1e6 / max(d["ops"], 1), "worst_ms": j["worst_ns"] / 1e6}
    return out


def measure(machines, seconds):
    """All of them at the same time."""
    a = [m.now() for m in machines]
    time.sleep(seconds)
    return [between(x, m.now()) for x, m in zip(a, machines)]


def processor(r):
    return sum(j["work"] for n, j in r.items() if n.startswith("cpu"))


KINDS = ("user", "nice", "system", "idle", "iowait", "irq", "softirq", "steal")


def kinds(line):
    """Seconds of processor of each kind since it started, of all its processors together."""
    v = dict(zip(KINDS, (int(x) / os.sysconf("SC_CLK_TCK") for x in line.split()[1:9])))
    v["idle"] += v.pop("iowait")
    return v


def threads(pid):
    """Of each thread, its name, the seconds that it ran and that it waited for a processor although it could run, and those inside a guest."""
    out = {}
    for tid in os.listdir(f"/proc/{pid}/task"):
        try:
            with open(f"/proc/{pid}/task/{tid}/stat") as c, open(f"/proc/{pid}/task/{tid}/schedstat") as s:
                (name, rest), (ran, waited, _) = c.read().split("(", 1)[1].rsplit(")", 1), s.read().split()
        except (OSError, ValueError):
            continue
        # The field 43, and here the first one is the third.
        out[int(tid)] = name, int(ran) / 1e9, int(waited) / 1e9, int(rest.split()[40]) / os.sysconf("SC_CLK_TCK")
    return out


class Group:
    """What the kernel counts of a machine, which is also what Oxhive looks at to keep what it was guaranteed."""
    def __init__(self, id):
        found = [d for d, _, _ in os.walk("/sys/fs/cgroup") if os.path.basename(d) == f"machine-{id}"]
        if len(found) != 1:
            raise Broke(f"machine {id} has {len(found)} control groups: {found}")
        [self.dir] = found

    def read(self, file):
        with open(f"{self.dir}/{file}") as f:
            return f.read()

    def now(self):
        pids = self.read("cgroup.procs").split()
        if not pids:
            raise Broke(f"nothing runs in {self.dir}")
        used = int(self.read("cpu.stat").split("usage_usec ")[1].split()[0]) / 1e6
        some = int(self.read("cpu.pressure").split("total=")[1].split()[0]) / 1e6
        return {"used": used, "waited": some, "weight": int(self.read("cpu.weight")), "threads": {k: v for p in pids for k, v in threads(p).items()}}


def kernel():
    """Seconds of processor of the threads of the kernel, by the beginning of their names."""
    out = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{pid}/stat") as f:
                parent = f.read().rsplit(")", 1)[1].split()[1]
            if parent != "2":
                continue
            for name, ran, *_ in threads(pid).values():
                name = re.split(r"[/:-]", name)[0]
                out[name] = out.get(name, 0) + ran
        except OSError:
            continue
    return out


def look(machines):
    with open("/proc/stat") as f:
        node = kinds(f.readline())
    return {"at": time.monotonic(), "node": node, "kernel": kernel(), "machines": {m.id: (Group(m.id).now(), kinds(m.now()["kinds"])) for m in machines}}


def account(machines, seconds):
    """`measure`, and where the time of the processors went meanwhile: printed in cores, and returned for each machine."""
    a, rs, b = look(machines), measure(machines, seconds), look(machines)
    took = b["at"] - a["at"]
    less = lambda x, y: {k: (v - y.get(k, 0)) / took for k, v in x.items()}
    said = lambda d: ", ".join(f"{k} {v:.2f}" for k, v in sorted(d.items(), key=lambda x: -x[1]) if v >= 0.005) or "nothing"
    node = less(b["node"], a["node"])
    print(f"   the node, in cores of its {os.cpu_count()}: {said(node)}\n   threads of the kernel: {said(less(b['kernel'], a['kernel']))}", flush=True)
    out = {"node": node}
    for m in machines:
        (g, inside), (was, before) = b["machines"][m.id], a["machines"][m.id]
        cpu, rest, waited = 0, {}, 0
        # QEMU does not name its threads: only those of the processors have been inside the guest.
        if not any(guest for *_, guest in g["threads"].values()):
            raise Broke(f"no thread of machine {m.id} has been inside its guest: {g['threads']}")
        for tid, (name, ran, w, guest) in g["threads"].items():
            _, r0, w0, _ = was["threads"].get(tid, (name, 0, 0, 0))
            if guest:
                cpu, waited = cpu + (ran - r0) / took, waited + (w - w0) / took
            else:
                name = re.sub(r"[-/ ]?[0-9]+$", "", name)
                rest[name] = rest.get(name, 0) + (ran - r0) / took
        used, wanted, inside = (g["used"] - was["used"]) / took, (g["waited"] - was["waited"]) / took * 100, less(inside, before)
        if used < 0.01:
            raise Broke(f"the group of machine {m.id} did not advance: {used}")
        out[m.id] = {"used": used, "cpu": cpu, "waited": waited, "rest": sum(rest.values()), "inside": inside}
        print(f"   machine {m.id}, weight {g['weight']}: its group had {used:.2f} cores and something of it waited {wanted:.0f} % of the time; its processors ran {cpu:.2f} and waited {waited:.2f}; "
              f"the rest of QEMU: {said(rest)}\n      inside of it: {said(inside)}", flush=True)
    return rs, out
