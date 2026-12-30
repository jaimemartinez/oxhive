#!/usr/bin/env python3
"""Three nodes as they are started in production, on one Linux computer: their consensus, their VM
manager and their high availability, with real machines whose disks are in a folder they share.

    cargo build -p oxhive-vm -p oxhive-cluster -p oxhive-ha
    python3 crates/oxhive-ha/tests/real/run.py target/debug [scenario ...]

It needs QEMU, KVM, binutils, OVMF and swtpm, and takes about half an hour. It asks for sudo: the last two cases need it, and without it the
consensus does not have the priority that it has in a node. Each guest writes to its disk all the
time and would notice another one doing it; besides, the processes are counted from outside. What
this cannot try is what a disk loses in a power cut, a network drive, or a host that is suspended.
"""
import base64, collections, glob, http.client, json, os, re, shutil, signal, socket, struct, subprocess, sys, tempfile, threading, time, uuid

BIN = os.path.abspath(sys.argv[1])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = tempfile.mkdtemp(prefix="oxhive-real-")
SHARED = os.environ.get("SHARED") or f"{ROOT}/shared"
MARK = os.path.basename(ROOT)
BEGAN = time.time()


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def until(what, f, limit=120, every=0.1):
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except (OSError, http.client.HTTPException, KeyError, TypeError, AssertionError, ValueError) as e:
            last = e
        time.sleep(every)
    raise SystemExit(f"FAILED, never: {what} ({last})")


def processes(strangers=None):
    """What belongs to this trial: pid, folder of its node and command. `strangers`: those of other users that whoever asks all the time knows
    already, and that are not looked at again. A number that is free may be given to another one, so those that are gone are taken out."""
    there = [p for p in os.listdir("/proc") if p.isdigit()]
    if strangers is not None:
        strangers.intersection_update(there)
        there = [p for p in there if p not in strangers]
    for p in there:
        try:
            if os.stat(f"/proc/{p}").st_uid != os.getuid():
                if strangers is not None:
                    strangers.add(p)
                continue
            cmd = open(f"/proc/{p}/cmdline", "rb").read().decode(errors="replace").split("\0")
            cwd = os.readlink(f"/proc/{p}/cwd")
            stat = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[0]
        except OSError:
            continue
        if stat not in "ZX" and (MARK in cwd or any(MARK in c for c in cmd)):
            yield int(p), cwd, cmd


def qemus(vm):
    return [(p, cwd) for p, cwd, cmd in processes() if "qemu-system" in cmd[0] and f"oxhive-{vm}" in cmd]


def machine(cmd):
    """Name of the machine that this process is, if it is one. A QEMU of a node that only opens disks or says what it knows is not: it is
    called so, and it is made without any machine inside. All the rest count, also what this trial does not know."""
    if not cmd or "qemu-system" not in cmd[0] or "-name" not in cmd[:-1]:
        return None
    name = cmd[cmd.index("-name") + 1]
    kind = cmd[cmd.index("-machine") + 1] if "-machine" in cmd[:-1] else ""
    return None if name.startswith("oxhive-helper-") and kind.split(",")[0] == "none" else name


def worked(pid):
    """Time that the processors of a guest have run, which stands still while it is paused."""
    times = []
    for t in os.listdir(f"/proc/{pid}/task"):
        # With KVM and TCG, one for each. With `tcg,thread=single`, one for all.
        if open(f"/proc/{pid}/task/{t}/comm").read().startswith(("CPU ", "ALL CPUs")):
            times.append(int(open(f"/proc/{pid}/task/{t}/schedstat").read().split()[0]))
    if not times:
        raise OSError(f"{pid} has no processor to look at yet")
    return sum(times)


class Watch(threading.Thread):
    """From outside: never two processes of the same machine. During a live move there are two for a
    while, the second one with `-incoming`, as the first if it had moved before: then, never two that
    make progress. There may be a third one, that a move cut before has left waiting on a node whose
    manager was dead: from then on it is followed by itself. It must never run, and has to go alone."""
    # What a processor of a guest that waits may work: to begin, and to answer its manager.
    WAITING, LEAVES = 20_000_000, 120

    def __init__(self):
        super().__init__(daemon=True)
        self.two, self.end, self.looks, self.moves, self.before, self.left = [], False, 0, 0, {}, {}
        self.names = set()

    def leftover(self, l):
        """The newest one is the target of the new move. Of the others, the one that waits is the one
        that has worked less."""
        try:
            began = lambda p: int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[19])
            old = [x for x in sorted(l, key=lambda x: began(x[0]))[:-1] if x[2]]
            p, cwd, _ = min(old, key=lambda x: worked(x[0]))
            self.left[p] = (time.time(), cwd, worked(p))
            say(f"  (a third process, {p} in {cwd}: its guest has worked {self.left[p][2] / 1e6:.1f} ms)")
        except (OSError, ValueError, IndexError):
            pass

    def follow(self, there):
        for p, (since, cwd, _) in list(self.left.items()):
            took = time.time() - since
            try:
                work = worked(p)
            except OSError:
                work = 0  # It is ending: the next look tells.
            if p not in there:
                say(f"  (the third process, {p}, went by itself after {took:.1f} s, and never ran)")
                del self.left[p]
            elif work > self.WAITING or took > self.LEAVES:
                self.two.append((time.time() - BEGAN, f"third process {p}: worked {work / 1e6:.1f} ms, there for {took:.1f} s", cwd))
                del self.left[p]

    def pair(self, l):
        now = {}
        for p, _, _ in l:
            try:
                now[p] = worked(p)
            except OSError:
                return False
        moved = [p for p in now if p in self.before and now[p] > self.before[p]]
        self.before = now
        self.moves += 1
        return len(moved) > 1

    def check(self):
        """If it had stopped looking, what it did not see would mean nothing."""
        assert self.is_alive(), "nobody was watching"
        assert not self.two, self.two[:3]
        missed = {f"oxhive-{vm}" for vm in disk_of} - self.names
        assert not missed, f"it never saw {missed}"

    def run(self):
        # A server of a node with another boot begins as root, so all are looked at again each second. No machine is seen late by that: whoever
        # starts one is of this user already.
        strangers, again = set(), 0
        while not self.end:
            count = {}
            if time.monotonic() > again:
                again = time.monotonic() + 1
                strangers.clear()
            for p, cwd, cmd in processes(strangers):
                load.saw(p, cwd, cmd)
                if name := machine(cmd):
                    count.setdefault(name, []).append((p, cwd, "-incoming" in cmd))
            self.names |= count.keys()
            for name, l in count.items():
                # What is not `-incoming` runs, or did: two of those are never right.
                if len(l) > 1 and (sum(not i for _, _, i in l) > 1 or len(l) > 3 or self.pair(l)):
                    self.two.append((time.time() - BEGAN, name, l))
                if len(l) > 2 and not any(p in self.left for p, _, _ in l):
                    self.leftover(l)
            self.follow({p for l in count.values() for p, _, _ in l})
            self.looks += 1
            time.sleep(0.03)


def consensus():
    """What the consensus of each node says of itself: leader, how many vote and what it warns of."""
    told = {}
    for n in list(nodes):
        try:
            with open(f"{n.dir}/cluster/api.token") as f:
                token = f.read().strip()
            c = http.client.HTTPConnection("127.0.0.1", n.api, timeout=2)
            c.request("GET", "/v1/cluster", headers={"authorization": f"Bearer {token}"})
            v = json.loads(c.getresponse().read())
            c.close()
            told[n.name] = (v["id"], v["quorum"], v["leader"], v["voters"], v["warnings"])
        except Exception as e:
            told[n.name] = repr(e)
    return told


class Quorum(threading.Thread):
    """When each node says that there is no quorum: a computer with too much work loses it by itself."""
    def __init__(self):
        super().__init__(daemon=True)

    def run(self):
        lost = {}
        while True:
            for n in list(nodes):
                try:
                    now = any("quorum" in p for p in ha(n)["problems"])
                except Exception:
                    continue
                if now and n.name not in lost:
                    lost[n.name] = time.time()
                    say(f"  ({n.name} has no quorum; the consensus says {consensus()})")
                elif not now and n.name in lost:
                    began = lost.pop(n.name)
                    say(f"  ({n.name} had no quorum for {time.time() - began:.1f} s until now)")
            time.sleep(0.5)


class Disk(threading.Thread):
    """The nodes share the disk of this computer, and the consensus waits for it at each step: with more
    than a second for each write there is no agreement, and it is not the product that is measured."""
    def __init__(self):
        super().__init__(daemon=True)

    def run(self):
        with open(f"{ROOT}/disk", "wb") as f:
            while True:
                t = time.time()
                f.write(b"x")
                f.flush()
                os.fsync(f.fileno())
                if time.time() - t > 0.5:
                    say(f"  (the disk took {time.time() - t:.1f} s for one write)")
                time.sleep(0.2)


# In a process of its own: in this one it would also wait for the other threads. How long each turn took, and of processor.
PACE = """
import time
while True:
    began, mine = time.perf_counter(), time.process_time()
    sum(range(200_000))
    print(time.perf_counter() - began, time.process_time() - mine, flush=True)
    time.sleep(0.5)
"""


class Load(threading.Thread):
    """What this computer had to do, to tell apart a product that is slow from a computer that is. A fixed piece of work is timed all the
    time: how much longer it takes than at its best is what any program waits here for the processor."""
    TICKS = os.sysconf("SC_CLK_TCK")
    # With the same programs, in the computers where all goes well it is between 1 and 1.6, and where the leases run out, from 5 to 10.
    TOO_SLOW = 3

    def __init__(self):
        super().__init__(daemon=True)
        self.lock, self.of, self.helpers = threading.Lock(), {}, {}
        self.best, self.late, self.slow, self.mine, self.pace = None, [], [], 0, None
        self.unfit = []
        self.last = self.now()

    def saw(self, p, cwd, cmd):
        """Each time that the processes are looked at: what each one is, and how long the helpers live."""
        what = os.path.basename(cmd[0])
        if "qemu-system" in what:
            what = "machine" if machine(cmd) else "helper" if "-name" in cmd else "question to QEMU"
        node = next((n.name for n in list(nodes) if (cwd + "/").startswith(n.dir + "/")), "")
        with self.lock:
            # One that is about to become another has the number of that one.
            self.of.setdefault(p, ["", 0, 0])[0] = f"{node} {what}"
            if what == "helper" and "-name" in cmd:
                self.helpers.setdefault((p, node, cmd[cmd.index("-name") + 1].removeprefix("oxhive-helper-")), [time.time(), 0])[1] = time.time()

    @staticmethod
    def now():
        """Of all the processors: total, idle and what the computer below kept for others. In ticks."""
        with open("/proc/stat") as f:
            v = [int(x) for x in f.readline().split()[1:9]]
        return time.time(), sum(v), v[3] + v[4], v[7]

    @staticmethod
    def pressure():
        try:
            with open("/proc/pressure/cpu") as f:
                return re.search(r"avg60=(\S+)", f.read()).group(1)
        except OSError:
            return "?"

    def run(self):
        self.pace = pace = subprocess.Popen([sys.executable, "-I", "-c", PACE], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
        for line in pace.stdout:
            whole, own = map(float, line.split())
            with self.lock:
                self.best = min(self.best or own, own)
                self.late.append(whole / self.best)
                self.slow.append(own / self.best)
                known = list(self.of)
            for p in known:
                try:
                    v = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
                    used = int(v[11]) + int(v[12])
                except (OSError, IndexError):
                    continue
                with self.lock:
                    self.of[p][2] = used

    def told(self, what):
        """Since the last time that it was asked."""
        with self.lock:
            (t, whole, idle, stolen), self.last = self.last, self.now()
            took, whole, idle, stolen = self.last[0] - t, max(self.last[1] - whole, 1), self.last[2] - idle, self.last[3] - stolen
            by = collections.Counter()
            for v in self.of.values():
                by[v[0]] += (v[2] - v[1]) / self.TICKS
                v[1] = v[2]
            late, slow = sorted(self.late), sorted(self.slow)
            self.late, self.slow = [], []
            # Those that ended, or that are still there.
            lived = sorted((began, p, node, name, seen - began) for (p, node, name), (began, seen) in self.helpers.items())
            self.helpers = {k: v for k, v in self.helpers.items() if time.time() - v[1] < 1}
        at = lambda l, part: l[min(int(len(l) * part), len(l) - 1)] if l else 0
        me, self.mine = time.process_time() - self.mine, time.process_time()
        say(f"  load of {what}, {took:.0f} s with {os.cpu_count()} processors: {100 - 100 * idle / whole:.0f} % busy, {100 * stolen / whole:.0f} % kept by the computer below,",
            f"queue {os.getloadavg()[0]:.1f}, waited for in the last minute {self.pressure()} %")
        say(f"    the same work took {at(late, .5):.1f} times its best half of the times and {at(late, .95):.1f} in the worst 5 %; the processor itself was {at(slow, .5):.1f} and {at(slow, .95):.1f} times slower")
        say("    processor, in seconds:", ", ".join(f"{k.strip()} {v:.0f}" for k, v in by.most_common(12) if v >= 1), f"and this trial {me:.0f}")
        if at(late, .5) >= self.TOO_SLOW:
            self.unfit.append(what)
        if lived:
            say("    helpers, and how long they lived:", ", ".join(f"{node} {name} at {b - BEGAN:.1f} for {s:.1f} s" for b, _, node, name, s in lived))


# As root: a program that sees another boot and clocks that far behind, and runs as who asked for it.
ANOTHER_BOOT = """
import os, resource, subprocess, sys
resource.setrlimit(resource.RLIMIT_NICE, (30, 30))
name, boottime, monotonic, uid, gid, *program = sys.argv[1:]
os.unshare(os.CLONE_NEWNS | os.CLONE_NEWTIME)
with open("/proc/self/timens_offsets", "w") as f:
    f.write(f"monotonic -{monotonic} 0\\nboottime -{boottime} 0\\n")
if child := os.fork():
    sys.exit(os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]) & 255)
subprocess.run(["mount", "--make-rprivate", "/"], check=True)
subprocess.run(["mount", "--bind", name, "/proc/sys/kernel/random/boot_id"], check=True)
os.execvp("setpriv", ["setpriv", "--reuid", uid, "--regid", gid, "--init-groups", "--", *program])
"""


# In production the consensus and the high availability go before the rest (`Nice=-10` in oxhive.service, which the supervisor leaves only to
# them). Without it, here they would compete as equals with the guests, which never rest, and lose their leases where the product does not.
# The kernel may share the processor out by sessions first: then it is also told to that of this process.
BEFORE_THE_REST = """
import os, sys, time
os.setpriority(os.PRIO_PROCESS, 0, -10)
for _ in range(100):
    try:
        with open("/proc/self/autogroup", "w") as f:
            f.write("-10")
        break
    except BlockingIOError:
        time.sleep(0.05)
    except OSError:
        break
os.execv(sys.argv[1], sys.argv[1:])
"""


def may_give_priority():
    """Only root may allow it."""
    done = subprocess.run(["sudo", "-n", "prlimit", "--pid", str(os.getpid()), "--nice=30:30"], stdin=subprocess.DEVNULL, capture_output=True, text=True)
    if done.returncode:
        say("without sudo, the consensus and the high availability do not have here the priority that they have in a node:", done.stderr.strip())
    return done.returncode == 0


class Node:
    def __init__(self, n, first=None):
        self.name, self.dir, self.n = f"n{n}", f"{ROOT}/n{n}", n
        self.api, self.peers, self.vm, self.nodes, self.ha = (port() for _ in range(5))
        os.makedirs(self.dir)
        new = ["--name", self.name, "--address", f"127.0.0.1:{self.peers}", "--cpus", "4", "--memory-mib", os.environ.get("NODE_MIB", "2048")]
        base = [f"{BIN}/oxhive-cluster", "--data", f"{self.dir}/cluster"]
        if first is None:
            subprocess.run([*base, "init", *new], check=True, stdout=subprocess.DEVNULL)
        else:
            def invite():
                r = subprocess.run([f"{BIN}/oxhive-cluster", "--data", f"{first.dir}/cluster", "invite"], capture_output=True, text=True)
                return r.returncode == 0 and max(r.stdout.split(), key=len)
            code = until("an invite", invite)
            subprocess.run([*base, "join", "-", *new], input=code + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
        self.cookie = None
        self.started = {}
        self.boots = 0
        self.start()

    def run(self, what, *args):
        log = open(f"{self.dir}/{what}.log", "ab")
        env = {k: v for k, v in os.environ.items() if not k.startswith("OXHIVE")}
        first = [sys.executable, "-I", "-c", BEFORE_THE_REST] if priority and what in ("oxhive-cluster", "oxhive-ha") else []
        self.started[what] = subprocess.Popen([*self.booted(), *first, f"{BIN}/{what}", *args], cwd=self.dir, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)

    def booted(self):
        """After a power cut: another boot, whose clocks start again. Until then, those of this computer."""
        if not self.boots:
            return []
        name = f"{self.dir}/boot-{self.boots}"
        if not os.path.exists(name):
            with open(name, "w") as f:
                f.write(f"{uuid.uuid4()}\n")
            # Not at the same time in all of them, and a little after zero.
            self.back = [int(time.clock_gettime(c)) - 20 - 7 * self.n for c in (time.CLOCK_BOOTTIME, time.CLOCK_MONOTONIC)]
        return ["sudo", "-n", sys.executable, "-I", "-c", ANOTHER_BOOT, name, *map(str, self.back), str(os.getuid()), str(os.getgid())]

    def start(self):
        d = self.dir
        self.run("oxhive-cluster", "--data", f"{d}/cluster", "serve", "--api", f"127.0.0.1:{self.api}")
        self.run("oxhive-vm", "--data", d, "serve", "--listen", f"127.0.0.1:{self.vm}", "--node-listen", f"127.0.0.1:{self.nodes}", "--accel", "kvm")
        self.run("oxhive-ha", "serve", "--data", d, "--listen", f"127.0.0.1:{self.ha}", "--vm", f"127.0.0.1:{self.vm}", "--stable-secs", "5", "--shutdown-secs", "5")
        until(f"{self.name} answers", lambda: self.raw("GET", "/healthz")[0] == 200)
        if not self.cookie:
            self.password = until("a password", lambda: re.search(r"Password: (\S+)", open(f"{d}/oxhive-vm.log").read())).group(1)
        self.login()

    def raw(self, *a):
        return self.answer(*a)[:2]

    def answer(self, method, path, body=None, headers=()):
        """Status, body and cookie. Nothing is kept in the node: several threads ask it at once."""
        c = http.client.HTTPConnection("127.0.0.1", self.vm, timeout=60)
        c.request(method, path, json.dumps(body) if body is not None else None, {"content-type": "application/json", "x-oxhive": "1", **dict(headers)})
        r = c.getresponse()
        text = r.read()
        cookie = r.getheader("set-cookie")
        try:
            return r.status, json.loads(text), cookie
        except ValueError:
            return r.status, text.decode(errors="replace"), cookie

    def login(self):
        status, _, cookie = self.answer("POST", "/api/login", {"user": "admin", "password": self.password})
        assert status == 200 and cookie, f"{self.name} does not let in: {status}"
        self.cookie = cookie.split(";")[0]

    def call(self, method, path, body=None):
        return self.raw(method, f"/api{path}", body, {"cookie": self.cookie})

    def get(self, path):
        s, v = self.call("GET", path)
        assert s == 200, (path, s, v)
        return v

    def do(self, method, path, body=None):
        s, v = self.call(method, path, body)
        if s == 202:
            t = until(path, lambda: (lambda t: t["state"] != "running" and t)(self.get(f"/tasks/{v['task']}")))
            return t["state"] == "ok", t.get("message")
        return s < 300, v

    def must(self, *a):
        ok, v = self.do(*a)
        assert ok, (self.name, a, v)
        return v

    def insist(self, *a):
        """The cluster may be settling."""
        def one():
            ok, v = self.do(*a)
            if not ok:
                say("  again:", v)
                time.sleep(1)
            return ok
        until(a, one)

    def has(self, vm):
        return any(v["id"] == vm for v in self.get("/vms"))

    def mine(self, what=lambda cwd, cmd: True):
        return [p for p, cwd, cmd in processes() if (cwd == self.dir or cwd.startswith(self.dir + "/") or any(self.dir + "/" in c or c == self.dir for c in cmd)) and what(cwd, cmd)]

    def signal(self, s, what=lambda cwd, cmd: True):
        for p in self.mine(what):
            try:
                os.kill(p, s)
            except ProcessLookupError:
                pass

    def servers(self, s, *what):
        """To the servers themselves: after another boot, what this program started is `sudo`, and
        ending that one leaves the server running."""
        those = lambda cwd, cmd: os.path.basename(cmd[0]) in (what or self.started) and "serve" in cmd
        # What one of them starts has its name for an instant.
        pids = until(f"{self.name} runs {what or list(self.started)}", lambda: (lambda p: len(p) == len(what or self.started) and p)(self.mine(those)), 10)
        self.signal(s, those)
        if s == signal.SIGSTOP:
            until(f"{self.name} has them stopped", lambda: all(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[0] == "T" for p in pids), 10)
        if s == signal.SIGKILL:
            until(f"{self.name} has them ended", lambda: not self.mine(those), 10)
            for w in what or self.started:
                self.started[w].wait()
        return pids

    def power_cut(self):
        """Everything of the node, also what it was starting at that moment."""
        pids = self.mine()
        assert len(pids) >= len(self.started), f"{self.name} runs only {pids}"
        def gone():
            self.signal(signal.SIGKILL)
            return not self.mine()
        until(f"nothing of {self.name} is left", gone, 10)
        for p in self.started.values():
            p.wait()
        return pids

    def holders(self):
        """Who has the lock of its data folder: its manager, or what was left of another one."""
        try:
            lock = os.stat(f"{self.dir}/lock")
        except OSError:
            return []
        out = []
        for p in filter(str.isdigit, os.listdir("/proc")):
            try:
                if any(os.path.samestat(os.stat(f"/proc/{p}/fd/{f}"), lock) for f in os.listdir(f"/proc/{p}/fd")):
                    out.append((int(p), open(f"/proc/{p}/cmdline").read().split("\0")[:4]))
            except OSError:
                pass
        return out


def as_module(n, vm, what, order):
    """What the high availability of a node asks its VM manager."""
    with open(f"{n.dir}/ha/api.token") as f:
        return n.raw("POST", f"/ha/machines/{vm}/{what}", order, {"authorization": f"Bearer {f.read().strip()}"})


def questions():
    """How long the manager of the machine takes to know whether it can be moved: a plan is made of these answers."""
    if (n := where(100)) is None:
        return
    try:
        for x in nodes:
            if x is not n:
                began = time.time()
                s, v = as_module(n, 100, "can-move", {"identity": n.get("/ha")["here"]["100"]["identity"], "to": {"id": 0, "name": x.name}})
                say(f"    whether 100 can go from {n.name} to {x.name} took {time.time() - began:.1f} s: {s} {v}")
    except Exception as e:
        say("    whether 100 can be moved could not be asked:", repr(e))


def where(vm):
    l = qemus(vm)
    return next((n for n in nodes if l and (l[0][1] + "/").startswith(n.dir + "/")), None)


def sector(disk, n):
    r = subprocess.run(["qemu-io", "-r", "-U", "-f", "qcow2", "-c", f"read -v {n * 512} 16", disk], capture_output=True, text=True)
    h = re.search(r"^[0-9a-f]+: +((?:[0-9a-f]{2} ){16})", r.stdout, re.M)
    assert h, r.stdout + r.stderr
    return struct.unpack("<II", bytes.fromhex(h.group(1))[:8])


def starts(vm):
    return sector(disk_of[vm], 2)[0]


def writes(vm):
    a = sector(disk_of[vm], 1)
    time.sleep(1.5)
    return sector(disk_of[vm], 1) != a


def ha(n):
    v = n.get("/ha")["ha"]
    assert v["state"] == "ok", v
    return v["data"]


def protected(vm, by=None):
    m = next((m for m in ha(by or nodes[2])["machines"] if m["id"] == vm), None)
    return m if m and m["armed"] and m["running"] else None


def create(n, vm, name, shared=True):
    settings = {"name": name, "cores": 1, "memory_mib": 64, "networks": []}
    disk = {"size_gib": 1, **({"location": "nas"} if shared else {})}
    n.must("POST", "/vms", {"id": vm, "settings": settings, "disks": [disk]})
    root = SHARED if shared else f"{n.dir}/vms/{vm}"
    before = set(disk_of.values())
    disk = next(p for p in (os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs if f.endswith(".qcow2")) if p not in before)
    subprocess.run(["qemu-io", "-f", "qcow2", "-c", f"write -s {ROOT}/writer.bin 0 512", disk], check=True, stdout=subprocess.DEVNULL)
    disk_of[vm] = disk
    n.must("POST", f"/vms/{vm}/power/start")
    until(f"{name} writes", lambda: starts(vm) == 1 and writes(vm))


def protect(n, vm):
    n.insist("PUT", f"/ha/machines/{vm}", {"order": 0})
    until(f"{vm} is protected", lambda: protected(vm))


def elsewhere(vm, names):
    until(f"{vm} could start on {names}", lambda: set(protected(vm)["could_start_on"]) == set(names))


def moved_once(vm, old, before, since, least=0):
    new = until(f"{vm} runs elsewhere", lambda: (lambda w: w not in (None, old) and w)(where(vm)))
    took = time.time() - since
    until(f"{vm} writes", lambda: writes(vm))
    assert starts(vm) == before + 1, f"started {starts(vm) - before} times"
    assert took >= least, took
    say(f"  machine {vm} started once on {new.name} after {took:.1f} s")
    return new


def signals(command):
    """Who sends to whom a signal that ends a program is kept by the kernel, and only root may ask for it."""
    r = subprocess.run(["sudo", "-n", "sh", "-c", "cd /sys/kernel/tracing && " + command], stdin=subprocess.DEVNULL, capture_output=True, text=True)
    return r.stdout or r.stderr


def would_notice():
    """Two guests on the same disk, on purpose: if they did not notice, the rest would prove nothing."""
    disk = f"{ROOT}/two.raw"
    with open(disk, "wb") as f:
        f.write(open(f"{ROOT}/writer.bin", "rb").read())
        f.truncate(1 << 20)
    drive = f"file={disk},format=raw,if=virtio,file.locking=off"
    both = [subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-m", "64", "-display", "none", "-nodefaults", "-drive", drive]) for _ in range(2)]
    try:
        until("two guests on a disk notice it", lambda: open(disk, "rb").read()[1536:1540] == struct.pack("<I", 0x4F575421), 30)
    finally:
        for p in both:
            p.kill()
            p.wait()


def guard(n, vm, pid):
    """What the guard of a machine says, asked as the server does: until when, on the clock of this trial."""
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(5)
    s.connect(f"{n.dir}/vms/{vm}/guard.sock")
    s.sendall(b'{"ask":"status"}\n')
    told = json.loads(s.makefile().readline())
    assert told["pid"] == pid, told
    # On a node that was cut off, that clock began again.
    return told["until"] / 1000 + (n.back[0] if n.boots else 0)


def boot():
    return time.clock_gettime(time.CLOCK_BOOTTIME)


def alive(pid):
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] not in "ZX"
    except (FileNotFoundError, ProcessLookupError):
        return False


# ---- What is tried ----

def node_killed():
    """Everything of a node dies at once, as with a power cut; then it comes back."""
    n = where(100)
    before, since = starts(100), time.time()
    n.power_cut()
    new = moved_once(100, n, before, since, 15)
    ok, why = new.do("DELETE", "/vms/100")
    assert not ok, why
    n.start()
    until("the old copy is given up", lambda: not n.has(100))
    assert os.path.exists(disk_of[100]) and where(100) is new and starts(100) == before + 1
    elsewhere(100, [x.name for x in nodes if x is not new])


def servers_killed():
    """Only the servers die: the guard ends the machine in time by itself."""
    n = where(100)
    [(pid, _)] = qemus(100)
    before, since = starts(100), time.time()
    n.servers(signal.SIGKILL)
    # Nobody can move it any more.
    deadline = guard(n, 100, pid)
    left = deadline - boot()
    while alive(pid):
        assert boot() < deadline + 3, "it goes on after its deadline"
        time.sleep(0.01)
    late = boot() - deadline
    say(f"  it had {left:.1f} s left, and ended {late * 1000:.0f} ms after its deadline")
    assert late > -0.02, "it ended too early"
    new = moved_once(100, n, before, since, left)
    n.start()
    until("the old copy is given up", lambda: not n.has(100))
    # It is told on both nodes, as done by nobody.
    told = lambda x: [e for e in x.get("/audit?vm=100")["items"] if "High availability" in json.dumps(e)]
    until("it is told where it ran", lambda: any(e["action"] == "ha.taken" for e in told(n)))
    assert any("started" in e["text"] for e in told(new)), told(new)


def node_frozen():
    """A node stops completely, guard and machine included, and wakes up when it has lost it."""
    n = where(100)
    [(pid, _)] = qemus(100)
    before, since = starts(100), time.time()
    n.signal(signal.SIGSTOP)
    until("the kernel ends it", lambda: all(p != pid for p, _ in qemus(100)), 25)
    say(f"  it ended after {time.time() - since:.1f} s, frozen")
    new = moved_once(100, n, before, since, 15)
    n.signal(signal.SIGCONT)
    time.sleep(10)
    assert where(100) is new and starts(100) == before + 1 and writes(100)
    until("the old copy is given up", lambda: not n.has(100))


def servers_frozen():
    """The same, but only with the servers stopped."""
    n = where(100)
    before, since = starts(100), time.time()
    n.servers(signal.SIGSTOP)
    new = moved_once(100, n, before, since, 15)
    n.servers(signal.SIGCONT)
    time.sleep(10)
    assert where(100) is new and starts(100) == before + 1
    until("the old copy is given up", lambda: not n.has(100))


def server_restarted():
    """A new version of the VM manager: the machine does not notice."""
    n = where(100)
    before, pid = starts(100), qemus(100)[0][0]
    n.servers(signal.SIGKILL, "oxhive-vm")
    time.sleep(3)
    n.run("oxhive-vm", "--data", n.dir, "serve", "--listen", f"127.0.0.1:{n.vm}", "--node-listen", f"127.0.0.1:{n.nodes}", "--accel", "kvm")
    until("it answers", lambda: n.raw("GET", "/healthz")[0] == 200)
    n.login()
    time.sleep(25)
    assert qemus(100)[0][0] == pid and starts(100) == before and writes(100)


def node_upgraded():
    """All the servers of a node are replaced at once, as an upgrade does: the machine does not notice."""
    n = where(100)
    before, pid = starts(100), qemus(100)[0][0]
    n.servers(signal.SIGKILL)
    deadline, since = guard(n, 100, pid), boot()
    n.start()
    while boot() < deadline + 2 and guard(n, 100, pid) == deadline:
        time.sleep(0.02)
    say(f"  it had {deadline - since:.1f} s left, and was renewed after {boot() - since:.1f} s")
    time.sleep(25)
    assert qemus(100)[0][0] == pid and starts(100) == before and writes(100)


def cut_everything():
    """Power goes everywhere at once and comes back: each machine starts once, and nobody has to do anything."""
    assert subprocess.run(["sudo", "-n", "true"]).returncode == 0, "giving each node another boot needs root"
    vms = {100: where(100), 105: nodes[1], 106: nodes[2]}
    for vm in (105, 106):
        create(vms[vm], vm, f"other{vm}")
        protect(vms[vm], vm)
    def cut():
        before = {vm: starts(vm) for vm in vms}
        for _ in range(3):
            for p, _, _ in processes():
                try:
                    os.kill(p, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            time.sleep(0.2)
        assert not list(processes())
        for n in nodes:
            for p in n.started.values():
                p.wait()
            n.boots += 1
        time.sleep(3)
        return before, time.time()
    def all_back(before, since, alive):
        for vm in vms:
            until(f"{vm} starts", lambda: qemus(vm) and starts(vm) > before[vm] and writes(vm), 300)
            say(f"  machine {vm} runs on {where(vm).name}, {time.time() - since:.1f} s after the power came back")
        until("all are protected", lambda: all(protected(vm, alive[0]) for vm in vms), 180)
        time.sleep(30)
        assert {vm: starts(vm) for vm in vms} == {vm: n + 1 for vm, n in before.items()}, "one did not start exactly once"
        for vm in vms:
            assert len(qemus(vm)) == 1, f"{vm} runs {len(qemus(vm))} times"
            # In a busy computer a guest may not get to write in the time of one look.
            until(f"{vm} still writes", lambda: writes(vm), 30)
    say("  all the nodes come back")
    before, since = cut()
    for n in nodes:
        n.start()
    all_back(before, since, nodes)
    say("  two come back, and the third one much later")
    late = where(106)
    before, since = cut()
    here = [n for n in nodes if n is not late]
    for n in here:
        n.start()
    all_back(before, since, here)
    assert where(106) is not late
    late.start()
    until("the old copy is given up", lambda: not late.has(106))
    time.sleep(10)
    assert {vm: starts(vm) for vm in vms} == {vm: n + 1 for vm, n in before.items()}
    until("the cluster is well", lambda: all(ha(n)["problems"] == [] for n in nodes))


def no_quorum():
    """Two nodes of three disappear: the protected machine ends, and the other one goes on."""
    n = where(100)
    others = [x for x in nodes if x is not n]
    create(n, 102, "loose")
    before, loose = starts(100), qemus(102)[0][0]
    for x in others:
        x.servers(signal.SIGSTOP, "oxhive-cluster")
    until("the protected one ends", lambda: not qemus(100), 40)
    time.sleep(15)
    assert not qemus(100) and starts(100) == before and qemus(102)[0][0] == loose and writes(102)
    ok, why = n.do("POST", "/vms/100/power/start")
    say("  asked by hand without quorum:", why)
    assert not qemus(100)
    for x in others:
        x.servers(signal.SIGCONT, "oxhive-cluster")
    until("it starts again", lambda: qemus(100))
    until("it writes", lambda: writes(100))
    assert starts(100) == before + 1
    until("it is protected", lambda: protected(100))


def by_hand():
    """What people do with a protected machine."""
    n = where(100)
    before = starts(100)
    n.must("POST", "/vms/100/power/stop")
    time.sleep(25)
    assert not qemus(100), "it was switched off by a person"
    for path, method, body in [("/vms/100", "DELETE", None), ("/vms/100/snapshots", "POST", {"name": "x"})]:
        ok, why = n.do(method, path, body)
        assert not ok and "protected" in str(why), (path, why)
    until("started by the button", lambda: n.do("POST", "/vms/100/power/start")[0])
    until("it runs", lambda: qemus(100) and writes(100))
    assert starts(100) == before + 1
    # It crashes: it comes back.
    os.kill(qemus(100)[0][0], signal.SIGSEGV)
    until("it comes back", lambda: starts(100) == before + 2 and writes(100))
    until("it is protected", lambda: protected(100))
    # And without a guard it does not go on.
    guard = next(p for p, cwd, cmd in processes() if "guard" in cmd[1:2] and "oxhive-100" in cmd)
    [(pid, _)] = qemus(100)
    os.kill(guard, signal.SIGKILL)
    until("it ends with its guard", lambda: all(p != pid for p, _ in qemus(100)), 5)
    until("it comes back", lambda: starts(100) == before + 3 and writes(100))
    until("it is protected", lambda: protected(100))


def refused_move():
    """A move that is refused because the guard was stopped just when it had to let go. It is still stopped at the end, and the order still waits
    for it. Its node, the other one, the guard, the QEMU, and how many times it had started."""
    wish = lambda x: next(m for m in ha(x)["machines"] if m["id"] == 100).get("wish") or {}
    for t in range(30):
        n = where(100)
        to = next(x for x in nodes if x is not n)
        until("it is protected", lambda: protected(100, n))
        before, pid = starts(100), qemus(100)[0][0]
        guards = [p for p, cwd, cmd in processes() if len(cmd) > 1 and cmd[1] == "guard" and cwd == f"{n.dir}/vms/100"]
        assert len(guards) == 1, guards
        # The one before is still told for a moment.
        old = wish(n)
        until("the move is accepted", lambda: ask_a_move(n, to))
        until("the move is told", lambda: wish(n) != old)
        # When it is asked to let go depends on how fast this computer is. So it is stopped most of the time, less than its deadline, and in
        # between it can be moved, or the machine would end, and it would have to.
        end, how, gone = time.time() + 300, wish(n), False
        while how["state"] in ("waiting", "moving") and not gone and time.time() < end:
            try:
                os.kill(guards[0], signal.SIGSTOP)
                since = time.time()
                while time.time() < since + 6 and (how := wish(n))["state"] in ("waiting", "moving") and alive(guards[0]):
                    time.sleep(0.05)
                if how["state"] == "failed" and "did not answer in time" in how["why"] and alive(guards[0]):
                    say(f"  refused: {how['why']}")
                    assert where(100) is n, how
                    assert starts(100) == before and [p for p, _ in qemus(100)] == [pid], "it was only asked to move, and it was ended"
                    return n, to, guards[0], pid, before
                os.kill(guards[0], signal.SIGCONT)
            except ProcessLookupError:
                gone = True
            time.sleep(0.5)
            how = wish(n)
        go_on(guards[0])
        until("the move has ended", lambda: wish(n).get("state") in ("failed", "done"))
        say(f"  (its guard had let go already: {wish(n)['state']}, {wish(n).get('why')})")
        assert starts(100) == before and len(qemus(100)) >= 1, "it was only asked to move, and it was ended"
    raise SystemExit("FAILED: its guard always let go in time: it proves nothing")


def ask_a_move(n, to):
    return n.call("POST", "/ha/machines/100/move", {"to": ha(to)["node"]})[0] in (200, 204)


def go_on(pid):
    try:
        os.kill(pid, signal.SIGCONT)
    except ProcessLookupError:
        pass


def not_let_go():
    """Asked to move a machine whose guard does not answer in time: it is not moved and it goes on protected, and asked again it moves."""
    n, to, held, pid, before = refused_move()
    go_on(held)
    until("it is in the list of tasks", lambda: any(t["action"] == "move by high availability" and "did not answer in time" in (t["message"] or "") for t in n.get("/tasks")), 10)
    end = time.time() + 25
    while time.time() < end:
        assert starts(100) == before and [p for p, _ in qemus(100)] == [pid], "it was not moved, and it was ended"
        time.sleep(0.5)
    until("it is protected again", lambda: protected(100, n))
    until("the move is accepted again", lambda: ask_a_move(n, to))
    until("it is moved", lambda: where(100) is to and len(qemus(100)) == 1, 300)
    until("it is protected there", lambda: protected(100, to))
    assert starts(100) == before
    until("it writes", lambda: writes(100))


def let_go_late():
    """The guard lets go after its move was refused, and at that moment its node stops answering: there is never a second copy."""
    for wait in (0, 0.2, 1, 2.5, 5):
        n, _, held, pid, before = refused_move()
        go_on(held)
        time.sleep(wait)
        n.servers(signal.SIGSTOP)
        # From outside it is looked at all the time that there are never two. A lease and what the others wait take about 20 s.
        time.sleep(50)
        on = where(100)
        say(f"  its node stopped answering {wait} s after its guard went on: " + ("nobody else may start it, and it goes on" if on is n else f"started on {on.name}" if on else "it is off"))
        told = next(m for m in ha(next(x for x in nodes if x is not n))["machines"] if m["id"] == 100)
        say("  the others say:", {k: told.get(k) for k in ("armed", "running", "target", "text")})
        # Off is right only if the others were not told yet that they may start it.
        assert on or not told["armed"], told
        assert on is not n or starts(100) == before and [p for p, _ in qemus(100)] == [pid]
        watch.check()
        n.servers(signal.SIGCONT)
        until("it is protected", lambda: protected(100) and len(qemus(100)) == 1)
        watch.check()
        until("it writes", lambda: writes(100))


def only_here():
    """A machine whose disk is only on its node: it is said, and it is not started elsewhere."""
    n = nodes[0]
    create(n, 103, "local", shared=False)
    alone = n.get("/ha")["here"]["103"]["alone"]
    assert "data folder of this node" in alone, alone
    protect(n, 103)
    m = until("others say no", lambda: (lambda m: len(m["cannot"]) == 2 and m)(protected(103)))
    assert not m["could_start_on"], m
    say("  ", m["cannot"])
    n.insist("DELETE", "/ha/machines/103")
    until("it is free", lambda: not next(v for v in n.get("/vms") if v["id"] == 103)["protected"])
    n.must("POST", "/vms/103/power/stop")


def with_uefi():
    """Machines with UEFI, one of them with Secure Boot: they start elsewhere with their variables, and one of them with its TPM."""
    n = next(x for x in nodes if x is not where(100))
    file = lambda x, vm: f"{x.dir}/vms/{vm}/efi-vars.fd"
    # The last byte of the variables, which the firmware does not use: the other node has to have it.
    last = 0x83fff
    def make(vm, **more):
        n.must("POST", "/vms", {"id": vm, "settings": {"name": f"uefi{vm}", "cores": 1, "memory_mib": 128, "networks": [], "firmware": "uefi", **more}, "disks": [{"size_gib": 1, "location": "nas"}]})
    make(111)
    make(112, secure_boot=True)
    make(113, tpm=True)
    for vm in (111, 112, 113):
        n.must("POST", f"/vms/{vm}/power/start")
        until(f"{vm} runs", lambda: qemus(vm))
        with open(file(n, vm), "r+b") as f:
            f.seek(last)
            f.write(b"\x07")
        if vm == 113:
            # Its keys go beside its disks when it starts, so not until then.
            n.insist("PUT", f"/ha/machines/{vm}", {"order": 0})
            until("it is said that it has to start again", lambda: "shut it down and start it" in str(n.get("/ha")["here"][str(vm)]["alone"]))
            assert not protected(vm)
            n.must("POST", f"/vms/{vm}/power/stop")
            # High availability starts it by itself too.
            until("it is on again", lambda: n.call("POST", f"/vms/{vm}/power/start")[0] and qemus(vm))
        protect(n, vm)
        elsewhere(vm, [x.name for x in nodes if x is not n])
    since = time.time()
    n.power_cut()
    for vm in (111, 112, 113):
        new = until(f"{vm} runs elsewhere", lambda: (lambda w: w not in (None, n) and w)(where(vm)))
        until(f"{vm} is protected there", lambda: protected(vm, new))
        with open(file(new, vm), "rb") as f:
            has = f.read()
        assert len(has) == 4 << 20 and has[last] == 7, (len(has), has[last])
        say(f"  machine {vm} runs on {new.name}, protected and with its variables, {time.time() - since:.1f} s after the cut")
    n.start()
    for vm in (111, 112, 113):
        until("the old copy is given up", lambda: not n.has(vm))
        x = where(vm)
        assert len(qemus(vm)) == 1
        x.insist("DELETE", f"/ha/machines/{vm}")
        until("it is free", lambda: not next(v for v in x.get("/vms") if v["id"] == vm)["protected"])
        x.must("POST", f"/vms/{vm}/power/stop")
        x.must("DELETE", f"/vms/{vm}")


def arriving():
    """A machine that runs from a backup, and whose disks are not whole yet, is not protected, whoever asks, and no other node starts it."""
    n = next(x for x in nodes if x is not where(100))
    others = [x for x in nodes if x is not n]
    create(n, 107, "source")
    n.must("POST", "/vms/107/power/stop")
    fill, at, mib = f"{ROOT}/fill", 64 << 20, 200
    with open(fill, "wb") as f:
        for _ in range(mib):
            f.write(os.urandom(1 << 20))
    chunks = f"{n.dir}/backups/chunks"
    found = lambda root: {os.path.relpath(os.path.join(d, f), root) for d, _, fs in os.walk(root) for f in fs}
    n.must("POST", "/vms/107/backups")
    first = found(chunks)
    known = {b["id"] for b in n.get("/backups")["items"]}
    subprocess.run(["qemu-io", "-f", "qcow2", "-c", f"write -s {fill} {at} {mib}M", disk_of[107]], check=True, stdout=subprocess.DEVNULL)
    n.must("POST", "/vms/107/backups")
    [backup] = [b["id"] for b in n.get("/backups")["items"] if b["id"] not in known]
    before = found(SHARED)
    n.must("POST", f"/backups/{backup}/run", {"id": 108, "new_address": True, "locations": ["nas"]})
    # What was not in the first backup cannot be read for now: its system starts, and its disk does not end arriving.
    away = found(chunks) - first
    assert away, "nothing would be missing"
    def carry(a, b):
        for f in away:
            os.makedirs(os.path.dirname(f"{b}/{f}"), exist_ok=True)
            os.rename(f"{a}/{f}", f"{b}/{f}")
    carry(chunks, f"{ROOT}/away")
    [disk] = [f"{SHARED}/{f}" for f in found(SHARED) - before if f.endswith(".qcow2")]
    view = lambda: next(v for v in n.get("/vms") if v["id"] == 108)
    on = lambda x: x.get("/ha")["here"].get("108")
    mine = on(n)
    assert view()["arriving"] and "still arriving" in mine["alone"], (view(), mine)

    def order(x, what):
        return as_module(x, 108, what, {"identity": mine["identity"], "epoch": 1 << 40, "until": int(time.clock_gettime(time.CLOCK_BOOTTIME) * 1000) + 60000})
    # As the page does. It is written down, and its node refuses it, which is told.
    n.insist("PUT", "/ha/machines/108", {"order": 0})
    listed = lambda x: next((m for m in ha(x)["machines"] if m["id"] == 108), None)
    told = until("it says why not", lambda: (lambda m: m and "still arriving" in m["text"] and m["text"])(listed(n)))
    say("  ", told)
    for what in ("mark", "extend", "start"):
        s, v = order(n, what)
        assert s == 409, (what, s, v)
    for x in others:
        s, v = order(x, "can-start")
        assert s == 200 and v["yes"] is False, v
        s, v = order(x, "start")
        assert s == 409, (x.name, s, v)
    def nobody():
        assert not protected(108, others[0]) and not any(x.has(108) for x in others) and all(cwd.startswith(n.dir) for _, cwd in qemus(108))
    for _ in range(20):
        nobody()
        assert view()["arriving"] and not on(n)["marked"] and qemus(108)
        time.sleep(1)
    # Its node dies: longer than it takes to start one that is protected.
    n.power_cut()
    for _ in range(45):
        nobody()
        assert not qemus(108)
        time.sleep(1)
    carry(f"{ROOT}/away", chunks)
    n.start()
    until("its disks are here", lambda: not view().get("arriving"))
    until("and then it is protected", lambda: protected(108))
    # Whole, any node may start it, and its own one may have been slower.
    n = until("it runs", lambda: where(108))
    others = [x for x in nodes if x is not n]
    say(f"  its disks are whole, and it runs on {n.name}")
    disk_of[108] = disk
    until("it writes", lambda: writes(108))
    elsewhere(108, [x.name for x in others])
    raw = f"{ROOT}/108.raw"
    subprocess.run(["qemu-img", "convert", "-U", "-f", "qcow2", "-O", "raw", disk, raw], check=True)
    with open(raw, "rb") as a, open(fill, "rb") as b:
        a.seek(at)
        assert a.read(mib << 20) == b.read(), "what arrived is not what was in the backup"
    os.remove(raw)
    # Now it is one more: its node dies again, and another one has it.
    old, since = starts(108), time.time()
    n.power_cut()
    moved_once(108, n, old, since, 15)
    n.start()
    until("the old copy is given up", lambda: not n.has(108))


def maintenance():
    """A node is emptied, moving its machines without stopping them."""
    n = where(100)
    pid, before = qemus(100)[0][0], starts(100)
    def begin():
        s, p = n.call("POST", "/ha/plan")
        if s != 200 or p["blockers"]:
            say("  plan:", p if s != 200 else p["blockers"])
            time.sleep(2)
            return False
        say("  plan:", [x["text"] for x in p["steps"]], p["risks"], p["warnings"])
        s, v = n.call("POST", "/ha/maintenance", {"plan": p["id"], "accept_risk": True, "accept_stops": True, "accept_power_cut": [x["id"] for x in p["stops"]]})
        say("  start:", s, v)
        return s == 204 and p
    until("maintenance begins", begin)
    until("the node is empty", lambda: ha(n)["maintenance"][str(ha(n)["node"])]["phase"] == "ready", 240)
    new = where(100)
    assert new and new is not n, "it did not leave"
    # Its disk did not move.
    assert os.path.exists(disk_of[100]) and not [f for f in os.listdir(f"{new.dir}/vms/100") if f.endswith(".qcow2")]
    until("it writes", lambda: writes(100))
    say(f"  now on {new.name}, started {starts(100) - before} more times")
    assert starts(100) == before
    here = new.get("/ha")["here"]["100"]
    assert here["alone"] is None, here
    # Under its new lease, and with several renewals of it, it is still the same one.
    here, told = qemus(100)[0][0], None
    end = time.time() + 45
    while time.time() < end:
        d = ha(new)
        m = next(m for m in d["machines"] if m["id"] == 100)
        if (m["text"], m["armed"], m["running"], d["problems"]) != told:
            told = (m["text"], m["armed"], m["running"], d["problems"])
            say("  ", *told, m["note"])
        assert [p for p, _ in qemus(100)] == [here] and starts(100) == before, "it did not go on running"
        time.sleep(0.5)
    until("it is protected there", lambda: protected(100))
    elsewhere(100, [x.name for x in nodes if x not in (n, new)])
    n.insist("DELETE", f"/ha/maintenance/{ha(n)['node']}")
    until("maintenance ends", lambda: ha(n)["maintenance"] == {})
    elsewhere(100, [x.name for x in nodes if x is not new])


# Where a move is cut, what dies there, and how many times the machine starts again because of it.
CUTS = [
    ("source promised", "target", "manager", 0),
    ("source ready", "source", "node", 1),
    ("source ready", "both", "manager", 0),
    ("source handed", "source", "manager", 0),
    ("target owned", "source", "node", 0),
    ("target owned", "target", "node", 1),
    ("target resumed", "target", "manager", 0),
    ("target resumed", "both", "node", 1),
    ("source moved", "source", "node", 0),
]


def all_vote(limit=30):
    """Without the vote of the three, losing one can stop everything: it would be measuring something else."""
    end = time.time() + limit
    while True:
        told = consensus()
        if all(isinstance(v, tuple) and v[1] and v[3] == 3 for v in told.values()):
            return
        assert time.time() < end, f"the three do not vote after {limit} s: {told}"
        time.sleep(0.5)


def move_cut():
    """Maintenance moves the machine, and one node or both die halfway: it is protected again, by itself."""
    told = []
    for point, side, what, more in CUTS * int(os.environ.get("ROUNDS", 1)):
        all_vote()
        n = where(100)
        before = starts(100)
        say(f"  -- at {point!r}, {what} of {side}; the consensus says {consensus()}")
        stops = [f"{x.dir}/stop-at" for x in nodes if (x is n) == point.startswith("source")]
        for f in stops:
            with open(f, "w") as o:
                o.write(point)
        def begin():
            s, p = n.call("POST", "/ha/plan")
            if s != 200 or p["blockers"] or any(x["how"] != "live" for x in p["steps"]):
                time.sleep(2)
                return False
            return n.call("POST", "/ha/maintenance", {"plan": p["id"], "accept_risk": True, "accept_stops": True, "accept_power_cut": [x["id"] for x in p["stops"]]})[0] == 204
        until("maintenance begins", begin)
        there = until(point, lambda: next((x for x in nodes if os.path.exists(f"{x.dir}/stopped-at")), None))
        to = there if there is not n else next(x for x in nodes if x is not n and any("-incoming" in cmd and (cwd + "/").startswith(x.dir + "/") for _, cwd, cmd in processes()))
        die = {"source": [n], "target": [to], "both": [n, to]}[side]
        # Both prove that nothing of it is left: a cut that did not cut would look clean.
        ended = {x.name: x.power_cut() if what == "node" else x.servers(signal.SIGKILL, "oxhive-vm") for x in die}
        say("  ended:", ended)
        for f in stops:
            os.remove(f)
        os.remove(f"{there.dir}/stopped-at")
        cut = time.time()
        off = 0 if qemus(100) and writes(100) else None
        # Long enough for the others to do something wrong.
        time.sleep(30 if what == "node" else 5)
        watch.check()
        left = [p for p, _ in qemus(100)]
        say(f"  meanwhile {len(left)} of its processes, started {starts(100) - before} more times")
        since = time.time()
        for x in die:
            if what == "node":
                x.boots += 1
                x.start()
            else:
                x.run("oxhive-vm", "--data", x.dir, "serve", "--listen", f"127.0.0.1:{x.vm}", "--node-listen", f"127.0.0.1:{x.nodes}", "--accel", "kvm")
                until("it answers", lambda: x.raw("GET", "/healthz")[0] == 200)
                x.login()
        if off is None:
            until("it runs again", lambda: qemus(100) and starts(100) > before or writes(100), 300)
            off = time.time() - cut
        all_vote()
        until("it is protected and nothing is halfway", lambda: protected(100) and all(x.get("/nodes")["moves"] == [] for x in nodes) and [x.has(100) for x in nodes].count(True) == 1, 300)
        until("it writes", lambda: writes(100))
        safe = time.time() - since
        say(f"  protected on {where(100).name} {safe:.1f} s after they came back, without running {off:.1f} s, started {starts(100) - before} more times")
        n.insist("DELETE", f"/ha/maintenance/{ha(n)['node']}")
        until("maintenance ends", lambda: ha(n)["maintenance"] == {} and ha(n)["problems"] == [])
        until("it is protected", lambda: protected(100))
        time.sleep(10)
        watch.check()
        again, copies, alive, two = starts(100) - before, len(qemus(100)), writes(100), sector(disk_of[100], 3)[0]
        say(f"  after 10 s more: started {again} more times, {copies} of its processes, {'it writes' if alive else 'IT DOES NOT WRITE'}, {'TWO AT ONCE WROTE ON ITS DISK' if two else 'only one wrote on its disk'}")
        assert two == 0, "two at once wrote on its disk"
        assert again == more, f"started {again} times and not {more}"
        assert copies == 1, f"{copies} of its processes and not 1"
        assert alive, "it does not write"
        told.append((point, side, what, starts(100) - before, round(off, 1), round(safe, 1)))
    say(f"  {len(told)} cuts: where, who, what, times it started again, seconds without running since the cut, seconds until protected since they came back")
    for t in sorted(told):
        say("   ", *t)


def pair(a, b):
    a.must("POST", "/nodes", {"name": b.name, "fingerprint": b.get("/nodes")["fingerprint"], "address": f"127.0.0.1:{b.nodes}"})


def maintenance_off():
    """The same, with a machine that cannot move while it runs: it is shut down and starts elsewhere."""
    n = where(100)
    before = starts(100)
    others = [x for x in nodes if x is not n]
    # One that nobody protects would not start elsewhere, so the node could not be emptied. It is another matter, and which node has it changes.
    for v in n.get("/vms"):
        if qemus(v["id"]) and not v["protected"]:
            say(f"  {v['settings']['name']} ({v['id']}), without protection, is switched off first")
            n.must("POST", f"/vms/{v['id']}/power/stop")
    for x in others:
        n.must("DELETE", f"/nodes/{x.get('/nodes')['fingerprint']}")
    def begin():
        s, p = n.call("POST", "/ha/plan")
        if s != 200 or p["blockers"]:
            say("  plan:", p if s != 200 else p["blockers"])
            time.sleep(2)
            return False
        say("  plan:", [x["text"] for x in p["steps"]], p["risks"], p["warnings"])
        assert all(x["how"] != "live" for x in p["steps"])
        return n.call("POST", "/ha/maintenance", {"plan": p["id"], "accept_risk": True, "accept_stops": True, "accept_power_cut": [x["id"] for x in p["stops"]]})[0] == 204
    try:
        until("maintenance begins", begin)
        since = time.time()
        until("the node is empty", lambda: ha(n)["maintenance"][str(ha(n)["node"])]["phase"] == "ready", 240)
        until("it runs elsewhere", lambda: where(100) not in (None, n))
        until("it writes", lambda: writes(100))
        say(f"  on {where(100).name}, started {starts(100) - before} more times, {time.time() - since:.1f} s after it began")
        assert starts(100) == before + 1
        until("the old copy is given up", lambda: not n.has(100))
        n.insist("DELETE", f"/ha/maintenance/{ha(n)['node']}")
        until("maintenance ends", lambda: ha(n)["maintenance"] == {})
    finally:
        for x in others:
            pair(n, x)


def node_shut_down():
    """What systemd does when a node is switched off: it closes the servers, and then the machines."""
    n = where(100)
    [(pid, _)] = qemus(100)
    before, since = starts(100), time.time()
    n.servers(signal.SIGTERM)
    for p in n.started.values():
        p.wait(60)
    deadline = guard(n, 100, pid)
    r = subprocess.run([f"{BIN}/oxhive-vm", "--data", n.dir, "leave-with-node", "--now"], capture_output=True, text=True, timeout=120)
    say("  ", r.stdout.strip().replace("\n", " / "), r.stderr.strip())
    assert not alive(pid) and boot() < deadline + 3 and r.returncode == 0, (alive(pid), boot() - deadline, r.returncode)
    say(f"  its machines were off after {time.time() - since:.1f} s")
    new = moved_once(100, n, before, since)
    time.sleep(5)
    n.start()
    until("the old copy is given up", lambda: not n.has(100))
    assert where(100) is new and starts(100) == before + 1


def windows():
    """A Windows whose disk only its TPM opens, with BitLocker: it starts elsewhere and opens it by itself. Not one of the usual ones, because it
    needs one that is installed: its disk in WINDOWS, and in WINDOWS_KEY the key with which its administrator comes in by the port 2201. NEW_FIRMWARE is a
    package of `ovmf` that is later than the one of the system.
    That port is only for getting it ready: the nodes are in one computer, and a machine with a port of its own could not start in another one.
    Then it tells by itself in its serial port how it is. It needs beside this file `product.py`, of the trials of the machines."""
    from product import Text
    def ssh(command, seconds=60):
        a = ["ssh", "-q", "-i", os.environ["WINDOWS_KEY"], "-p", "2201", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "Administrator@127.0.0.1"]
        try:
            r = subprocess.run([*a, command], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=seconds)
        except subprocess.TimeoutExpired:
            return 1, ""
        return r.returncode, r.stdout.strip()
    def shell(command, seconds=180):
        code, text = ssh("powershell -NoProfile -EncodedCommand " + base64.b64encode(("$ProgressPreference = 'SilentlyContinue'; $ErrorActionPreference = 'Stop'; " + command).encode("utf-16-le")).decode(), seconds)
        assert code == 0, (command, text)
        return text
    class Heard(threading.Thread):
        """What a machine tells in its serial port, whatever node it is in. What it had told comes again to whoever opens it, so only a higher
        number of the same start, or another start, is something new."""
        def __init__(self, vm):
            super().__init__(daemon=True)
            self.vm, self.most, self.last, self.over = vm, {}, None, False
            self.start()
        def run(self):
            while not self.over:
                n = where(self.vm)
                try:
                    if n:
                        self.listen(Text(n, self.vm))
                # It says with SystemExit that it was closed.
                except (Exception, SystemExit) as e:
                    self.wrong = f"{type(e).__name__}: {str(e)[:200]}"
                time.sleep(0.5)
        def listen(self, t):
            t.s.settimeout(3)
            quiet = time.time()
            while not self.over and time.time() < quiet + 30:
                had = len(t.seen)
                t.read()
                if len(t.seen) > had:
                    quiet = time.time()
                    text = t.seen.decode(errors="replace")
                    for boot, k, how in re.findall(r"=IT (\S+) (\d+) ([^=\r\n]*)=", text):
                        if int(k) > self.most.get(boot, 0):
                            self.most[boot], self.last = int(k), (time.time(), [boot, *how.split()])
                    t.seen = text[text.rfind("\n") + 1:].encode()
    def make(n, vm, disk):
        n.must("POST", "/vms", {"id": vm, "settings": {"name": f"win{vm}", "os": "windows-11", "networks": [{"mode": "user", "slot": 0, "model": "virtio", "forwards": [{"host": 2201, "guest": 22}]}]}, "disks": [{"size_gib": 64, "location": "nas"}]})
        new = next(os.path.join(d, f) for d, _, fs in os.walk(SHARED) for f in fs if f.endswith(".qcow2") and f.startswith(f"win{vm}"))
        with open(disk, "rb") as a, open(new, "r+b") as b:
            b.truncate(0)
            shutil.copyfileobj(a, b, 1 << 20)
        return new
    def comes(what, not_this=None, seconds=900):
        """Which start it is and how its disk is, told from now on: its services are not there before its disk is open."""
        since = time.time()
        said = until(what, lambda: (lambda l: l and l[0] > since and l[1][0] != not_this and l[1])(heard.last), seconds)
        say(f"  {what}, after {time.time() - since:.0f} s: {said}")
        return said
    n = nodes[0]
    vm, disk = 120, None
    disk = make(n, vm, os.environ["WINDOWS"])
    s = n.get(f"/vms/{vm}")["settings"]
    assert s["tpm"] and s["secure_boot"] and s["firmware"] == "uefi", s
    n.must("POST", f"/vms/{vm}/power/start")
    until("Windows starts here", lambda: ssh("hostname")[1].upper() == "TRIAL-WIN", 900, 2)
    tells = "$p = New-Object System.IO.Ports.SerialPort 'COM1', 115200; $p.Open(); $id = [guid]::NewGuid().ToString('N').Substring(0, 8); $n = 0; while ($true) { $n++; $v = Get-BitLockerVolume C:; $p.WriteLine('=IT ' + $id + ' ' + $n + ' ' + $v.VolumeStatus + ' ' + $v.ProtectionStatus + ' ' + $v.EncryptionPercentage + ' ' + (@($v.KeyProtector | ForEach-Object { $_.KeyProtectorType }) -join ',') + '='); Start-Sleep 3 }"
    shell("Set-Content C:\\Windows\\tells.ps1 '" + tells.replace("'", "''") + "'; $s = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries; Register-ScheduledTask -TaskName tells -User SYSTEM -RunLevel Highest -Settings $s -Trigger (New-ScheduledTaskTrigger -AtStartup) -Action (New-ScheduledTaskAction -Execute powershell.exe -Argument '-NoProfile -ExecutionPolicy Bypass -File C:\\Windows\\tells.ps1') | Out-Null; Start-ScheduledTask tells")
    heard = Heard(vm)
    comes("it tells how it is")
    # It may have begun by itself, with a key that anybody can read until it is given another.
    for c in ("-on C: -UsedSpaceOnly -SkipHardwareTest", "-protectors -add C: -tpm", "-protectors -enable C:", "-protectors -delete C: -type RecoveryPassword", "-protectors -delete C: -type Password"):
        say(f"  manage-bde {c}:", re.sub(r"\s+", " ", re.sub(r"\d{6}(-\d{6})+", "(key)", ssh(f"manage-bde {c}", 300)[1]))[-300:])
    closed = lambda said: said[1:4] == ["FullyEncrypted", "On", "100"] and said[4:] == ["Tpm"]
    until("its disk is closed with its TPM alone", lambda: closed(comes("BitLocker", seconds=60)), 2400, 20)
    say("  what it is sealed to:", re.sub(r"\s+", " ", ssh("manage-bde -protectors -get C: -type TPM")[1])[-200:])
    n.insist("PUT", f"/ha/machines/{vm}", {"order": 1})
    until("it is said that it has to start again", lambda: "shut it down and start it" in str(n.get("/ha")["here"][str(vm)]["alone"]))
    n.must("POST", f"/vms/{vm}/power/shutdown")
    until("it is off", lambda: not qemus(vm), 600)
    s = n.get(f"/vms/{vm}")["settings"]
    n.insist("PUT", f"/vms/{vm}", s | {"networks": [{**x, "forwards": []} for x in s["networks"]]})
    until("it is on again", lambda: n.call("POST", f"/vms/{vm}/power/start")[0] and qemus(vm))
    assert closed(comes("its keys went beside its disk, and it opens it", heard.last[1][0]))
    for how in ("dies", "is moved", "firmware", "is moved", "dies"):
        if how == "firmware":
            # What a node gets with its updates. The machine goes on with the one that it has until it starts again, and that one is sealed to.
            subprocess.run(["sudo", "-n", "dpkg", "-i", os.environ["NEW_FIRMWARE"]], check=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
            say("  the firmware of the nodes is now", subprocess.run(["dpkg-query", "-W", "ovmf"], capture_output=True, text=True).stdout.split())
            continue
        until("it is protected", lambda: protected(vm), 300)
        n = where(vm)
        others = [x for x in nodes if x is not n]
        elsewhere(vm, [x.name for x in others])
        before, since = comes("before"), time.time()
        if how == "is moved":
            until("the move is accepted", lambda: n.call("POST", f"/ha/machines/{vm}/move", {"to": ha(others[0])["node"]})[0] in (200, 204))
            until("it runs there", lambda: where(vm) is others[0] and len(qemus(vm)) == 1, 900)
            now = comes(f"it was moved from {n.name} to {others[0].name}")
            assert now[0] == before[0] and closed(now), "it was moved while it ran, and it started again"
            continue
        n.power_cut()
        new = until("it runs elsewhere", lambda: (lambda w: w not in (None, n) and w)(where(vm)), 300)
        say(f"  {n.name} died, and its QEMU is on {new.name} {time.time() - since:.1f} s after")
        now = comes(f"it opened its disk by itself on {new.name}", before[0])
        assert closed(now), (before, now)
        n.start()
        until("the old copy is given up", lambda: not n.has(vm), 300)
        until("the cluster is well", lambda: all(ha(x)["problems"] == [] for x in nodes), 300)
    # The same disk with the TPM of another machine: if this one opened it too, what goes before would prove nothing.
    n = where(vm)
    n.insist("DELETE", f"/ha/machines/{vm}")
    n.must("POST", f"/vms/{vm}/power/shutdown")
    until("it is off", lambda: not qemus(vm), 600)
    heard.over = True
    make(n, vm + 1, disk)
    n.must("POST", f"/vms/{vm + 1}/power/start")
    heard, end = Heard(vm + 1), time.time() + 300
    while time.time() < end:
        assert not heard.last and ssh("hostname")[0] != 0, "it opened its disk with an empty TPM"
        time.sleep(10)
    heard.over = True
    assert qemus(vm + 1), "it is off, so it proves nothing"
    say("  with an empty TPM it does not open its disk")
    n.must("POST", f"/vms/{vm + 1}/power/stop")


ALL = [servers_killed, node_killed, node_frozen, servers_frozen, server_restarted, node_upgraded, node_shut_down, no_quorum, by_hand, not_let_go, let_go_late, only_here, with_uefi, arriving, maintenance, maintenance_off, move_cut, cut_everything]
# In the order asked for, and as many times.
chosen = [next(t for t in [*ALL, windows] if t.__name__ == a) for a in sys.argv[2:]] or ALL
if move_cut in chosen:
    with open(f"{BIN}/oxhive-vm", "rb") as f:
        assert b"stopped-at" in f.read(), "move_cut stops a move at chosen points, and only a debug build does that: give the folder of one, or the names of the other cases"
nodes, disk_of = [], {}
priority = may_give_priority()
watch, load = Watch(), Load()
failed = True
try:
    with open("/proc/cpuinfo") as f:
        say(next((l.split(":", 1)[1].strip() for l in f if l.startswith("model name")), "?"))
    load.start()
    signals("echo 'sig == 6 || sig == 7 || sig == 9 || sig == 11 || sig == 15' > events/signal/signal_generate/filter; echo 'comm ~ \"qemu*\" || comm ~ \"oxhive*\"' > events/sched/sched_process_exit/filter; "
            "echo > trace; echo 1 > events/signal/signal_generate/enable; echo 1 > events/sched/sched_process_exit/enable")
    os.makedirs(SHARED)
    subprocess.run(["as", "--32", "-o", f"{ROOT}/w.o", f"{HERE}/writer.s"], check=True)
    subprocess.run(["ld", "-m", "elf_i386", "-Ttext", "0x7c00", "--oformat", "binary", "-o", f"{ROOT}/writer.bin", f"{ROOT}/w.o"], check=True)
    assert os.path.getsize(f"{ROOT}/writer.bin") == 512
    would_notice()
    say("the guest notices another one on its disk; it began at", int(BEGAN))
    watch.start()
    for i in (1, 2, 3):
        nodes.append(Node(i, nodes[0] if nodes else None))
        say(nodes[-1].name, "answers")
    for n in nodes:
        n.must("POST", "/storage", {"name": "nas", "path": SHARED})
        for o in nodes:
            if o is not n:
                pair(n, o)
    until("the cluster is well", lambda: all(ha(n)["problems"] == [] for n in nodes))
    all_vote()
    Quorum().start()
    Disk().start()
    create(nodes[0], 100, "writer")
    protect(nodes[0], 100)
    elsewhere(100, ["n2", "n3"])
    say("protected, and it could start on the other two")
    load.told("what goes before")
    questions()
    for t in chosen:
        say(f"{t.__name__}: {t.__doc__}")
        until("all is well before", lambda: all(ha(n)["problems"] == [] for n in nodes) and protected(100), 180)
        time.sleep(8)
        t()
        load.told(t.__name__)
        questions()
        watch.check()
        for vm, d in disk_of.items():
            if os.path.exists(d):
                assert sector(d, 3)[0] == 0, f"two at once wrote on the disk of {vm}"
        say(f"  ok, after looking {watch.looks} times, {watch.moves} of them with a move under way")
    failed = False
    say("ALL GOOD:", ", ".join(t.__name__ for t in chosen))
finally:
    watch.end = True
    if load.pace:
        load.pace.kill()
    if failed:
        load.told("what failed")
        say("processes:", [(p, cwd, cmd[:4]) for p, cwd, cmd in processes()])
        for n in nodes:
            try:
                say(n.name, [(t["action"], t["vm"], t["state"], t.get("message"), t["started"]) for t in n.get("/tasks")[:8]], time.time())
                d = ha(n)
                say(n.name, d["problems"], [(m["id"], m["text"], m["note"], m["cannot"]) for m in d["machines"]], d["maintenance"])
                say(n.name, "its lock is held by", n.holders())
            except Exception as e:
                say(n.name, "does not answer:", repr(e))
        say("consensus:", consensus())
        for n in nodes:
            for w, many in (("oxhive-vm", 150), ("oxhive-ha", 150), ("oxhive-cluster", 40)):
                say(n.name, w)
                print("".join(l for l in open(f"{n.dir}/{w}.log", errors="replace").readlines()[-many:] if "Password" not in l))
            for log in sorted(glob.glob(f"{n.dir}/vms/*/qemu.log")):
                say(n.name, "QEMU of machine", log.split("/")[-2])
                print("".join(open(log, errors="replace").readlines()[-40:]))
            for log in sorted(glob.glob(f"{n.dir}/vms/*/guard.log")):
                say(n.name, "the guard of machine", log.split("/")[-2])
                print("".join(open(log, errors="replace").readlines()[-40:]))
        up = float(open("/proc/uptime").read().split()[0])
        say(f"signals, and who ended (a code of -2 is a timer of the program itself, as that of a guard), with the clock at {up} and the hour at {time.strftime('%H:%M:%S', time.gmtime())} UTC:")
        print(signals("tail -n 200 trace"))
        say("the kernel:")
        print(subprocess.run("sudo -n dmesg -T | grep -v 'audit:' | tail -n 60", shell=True, capture_output=True, text=True).stdout)
    for _ in range(3):
        for p, _, _ in processes():
            try:
                os.kill(p, signal.SIGCONT)
                os.kill(p, signal.SIGKILL)
            except ProcessLookupError:
                pass
        time.sleep(0.3)
    if not (failed and os.environ.get("KEEP")):
        shutil.rmtree(ROOT, ignore_errors=True)
if load.unfit:
    say(f"THIS COMPUTER WAS TOO SLOW in: {', '.join(load.unfit)}. Each program waited there at least {load.TOO_SLOW} times what its work takes, so the times say nothing of the product,",
        "and what failed may be of the computer: try the same version again on another one")
sys.exit(failed)
