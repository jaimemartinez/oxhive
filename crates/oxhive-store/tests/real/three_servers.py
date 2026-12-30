#!/usr/bin/env python3
"""The replicated store in three separate servers that lose their power in the middle of each thing it does.

    python3 crates/oxhive-store/tests/real/three_servers.py PACKAGE.deb IMAGE [STEP ...]

Each server is a virtual machine of its own in this computer, with its kernel, its network and drives that lose
in a cut part of what was never flushed (packaging/trial/servers.py, which says what it needs). PACKAGE is installed in the three, and IMAGE is a cloud image of Debian with
cloud-init. On top runs a real system with a database at work (at_work.py), whose disk is in the store. What
it says that it has confirmed is remembered here, outside of everything that is cut.

Each step begins something, cuts the power of one server or of all at a random moment of it, gives it back,
and asks for all this: the machine is in one place and only one, its system starts, its database has all that
was confirmed and nothing damaged, what was cut can be done again, and the location ends complete by itself.

STEP is one of the names in STEPS; without any, all but those of ALONE, that need drives that lie or a fourth
server.
"nobody keeps" proves the trial itself: the three drives lie, the system has to start all the same, and rows that it had
confirmed have to be missing. Any other failure there is one of the trial. A cut with nothing on its way to the drive proves
nothing, so what each one lost is counted, and too little fails. It ends with 0 if everything went well. The seed is in SEED."""
import base64, http.client, json, os, random, re, subprocess, sys, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
TOP = os.path.abspath(HERE + "/../../../..")
sys.dont_write_bytecode = True
sys.path[:0] = [TOP + "/packaging/trial", TOP + "/crates/oxhive-vm/tests/real/arm"]
GIB, VM, PORT = 2 ** 30, 100, 14793
SECRET, BEGAN = os.urandom(9).hex(), time.time()
seed = int(os.environ.get("SEED", random.randrange(1 << 32)))
dice, failed = random.Random(seed), []


def say(*a):
    print(f"[{time.time() - BEGAN:7.1f}]", *a, flush=True)


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    if not good:
        failed.append(" ".join(map(str, what)))
    return good


def until(what, f, limit):
    end, v = time.time() + limit, None
    while time.time() < end:
        v = f()
        if v:
            return v
        time.sleep(1)
    raise TimeoutError(f"{limit} s waiting: {what}")


# ---- What is asked of a server ----

def upload(s, path, file):
    s.api("GET", "/vms")
    c = http.client.HTTPConnection("127.0.0.1", s.port, timeout=900)
    with open(file, "rb") as f:
        c.request("PUT", "/api" + path, f, {"x-oxhive": "1", "content-type": "application/octet-stream", "cookie": s.cookie, "content-length": str(os.path.getsize(file))})
        a = c.getresponse()
        text = a.read().decode()
    assert a.status < 300, (path, a.status, text)


def works(s, id):
    """How many QEMU has that machine in that server: what the page says is not enough."""
    code, n = s.run(f"pgrep -fc '[q]emu-system.*/vms/{id}/'", 15)
    return int(n.split()[0]) if code in (0, 1) and n.split() else 0


def ask(s, method, path, body=None):
    code, v = s.api(method, path, body)
    if code == 0 or code >= 300:
        raise OSError(f"{s.name}: {method} {path}: {code} {str(v)[:300]}")
    return v


def task(s, method, path, body=None, limit=1200):
    """Waits for what it begins, and gives why it did not work, or nothing."""
    code, v = s.api(method, path, body)
    if code != 202:
        return None if 200 <= code < 300 else f"{code} {str(v)[:300]}"
    def ended():
        c, t = s.api("GET", f"/tasks/{v['task']}")
        if c in (0, 404):
            return ["", "the server is not there any more"]
        return c == 200 and t["state"] not in ("running", "waiting") and [t["state"], t.get("message") or ""]
    state, message = until(path, ended, limit)
    return None if state == "ok" else message or "it failed"


def must(s, *a, **k):
    why = task(s, *a, **k)
    if why:
        raise OSError(f"{s.name}: {a}: {why}")


def insist(s, *a, limit=300, **k):
    """Again until it works: what was cut has to be possible afterwards."""
    why = [None]
    def once():
        why[0] = task(s, *a, **k)
        return why[0] is None
    try:
        until(a, once, limit)
    except TimeoutError as e:
        raise TimeoutError(f"{e}: {why[0]}") from None


# ---- What there is to see when it waits too long ----

# Every process of the disk of the machine: what each thread waits for, and what is in its sockets.
THREADS = """
for p in $(pgrep -f '[q]emu-system.*/vms/'; pgrep -f 'oxhive/[o]xhive-store'; pgrep -f '[e]xe relay'); do
    echo "== $p $(tr '\\0' ' ' < /proc/$p/cmdline | cut -c1-100)"
    for t in /proc/$p/task/*; do echo "$(cat $t/comm) | $(sed "s/.*) //" $t/stat | cut -d" " -f1,12,13) | $(cat $t/wchan) | $(cut -d' ' -f1-3 $t/syscall)"; done | sort | uniq -c
done
echo "== its sockets"; ss -xanp | grep -E 'State|nbd|relay|qemu|oxhive-store'; ss -tnpi | grep -A1 oxhive-store
echo "== its kernel"; dmesg | tail -n 25
"""

# With Oxhive stopped, whose place it takes: QEMU attends only one. The keys make the kernel of the machine say which of its tasks are blocked.
INSIDE = r"""
import json, socket, threading, time
at = "/var/lib/oxhive/vms/%d/"
def text():
    s, end = socket.socket(socket.AF_UNIX), time.time() + 45
    s.connect(at + "serial.sock"); s.settimeout(1)
    while time.time() < end:
        try: heard.append(s.recv(65536))
        except TimeoutError: pass
heard = []
t = threading.Thread(target=text, daemon=True); t.start()
s = socket.socket(socket.AF_UNIX); s.connect(at + "qmp.sock"); s.settimeout(20)
f = s.makefile("rw"); f.readline()
def ask(what, **args):
    f.write(json.dumps({"execute": what, "arguments": args}) + "\n"); f.flush()
    while True:
        v = json.loads(f.readline())
        if "event" not in v: return v.get("return", v.get("error"))
def show(what, **args): print("QEMU,", what, args or "", json.dumps(ask(what, **args))[:6000], flush=True)
ask("qmp_capabilities")
show("query-status"); show("query-block"); show("query-block-jobs")
for _ in range(2):
    show("query-blockstats"); time.sleep(3)
for d in ask("x-query-virtio") or []:
    if isinstance(d, dict) and "blk" in d.get("name", ""):
        # `inuse` are the requests that it has not answered.
        show("x-query-virtio-queue-status", path=d["path"], queue=0)
for k in ("9", "w", "l", "s"):
    print("key", k, ask("send-key", keys=[{"type": "qcode", "data": x} for x in ("alt", "sysrq", k)]), flush=True)
    time.sleep(8)
t.join(50)
print("What the machine said:\n" + b"".join(heard)[-30000:].decode(errors="replace"))
"""


# ---- The guest, listened to from outside ----

class Heard(threading.Thread):
    """The most that the database said it had confirmed, whatever server its machine is in."""

    def __init__(self, trial):
        super().__init__(daemon=True)
        self.trial, self.most, self.boot, self.wrong, self.at, self.lost = trial, 0, None, "", 0, []
        self.found, self.boots, self.tail, self.doing = 0, set(), "", "nothing yet"
        self.ended, self.told = None, set()
        self.start()

    def run(self):
        while True:
            for s in self.trial.all:
                try:
                    self.doing = f"asking {s.name}, since {time.time() - BEGAN:.0f}"
                    self.listen(s)
                # The console says with SystemExit that it was closed.
                except (Exception, SystemExit) as e:
                    self.last = f"{s.name}: {type(e).__name__}: {str(e)[:200]}"
            time.sleep(0.5)

    def listen(self, s):
        code, v = s.api("GET", f"/vms/{VM}")
        if code != 200 or v["status"] != "running":
            return
        from product import Text
        t = Text(s, VM)
        t.s.settimeout(5)
        quiet, self.tail = time.time(), ""
        self.doing = f"listening to {s.name}, since {time.time() - BEGAN:.0f}"
        while time.time() - quiet < 20:
            before = len(t.seen)
            t.read()
            if len(t.seen) != before:
                quiet = time.time()
                self.tail = (self.tail + t.seen[before:].decode(errors="replace"))[-6000:]
            text = t.seen.decode(errors="replace")
            # A kernel or a program that breaks in there is said when it happens, once: without it, all that is seen is silence.
            for m in re.finditer(r"[^\r\n]*(?:segfault at|general protection|Kernel panic|BUG: |Oops: |traps: |blocked for more than|soft lockup|=END boot=\w{8} )[^\r\n]*(?=\r?\n)", text):
                if m[0] not in self.told:
                    self.told.add(m[0])
                    say(f"     its console, in {s.name}: {m[0].strip()}")
                    if (e := re.search(r"=END boot=(\w+) (?!success)(.*)=", m[0])) and e[1] == self.boot:
                        self.ended = e[2]
            # What was said before one arrived comes again, of the starts from before too: each one is judged once.
            for m in re.finditer(r"=(AT|DID) boot=(\w+) (?:found=(\d+) wrong=([^\r\n]*)|n=(\d+))=\r?\n", text):
                if m[1] == "AT" and m[2] not in self.boots:
                    self.judge(m[2], int(m[3]), m[4])
                elif m[1] == "AT" and m[2] == self.boot and m[4] and m[4] != self.wrong:
                    self.wrong = m[4]
                    self.lost.append(m[4])
                # Only what is new: the console says again what it said before.
                elif m[1] == "DID" and m[2] == self.boot and int(m[5]) > self.most:
                    self.most, self.at = int(m[5]), time.time()
            end = text.rfind("\n")
            t.seen = text[end + 1:].encode()

    def judge(self, boot, found, wrong):
        if self.boot is not None:
            say(f"     its system starts: {self.most} was confirmed and {found} is there{', but ' + wrong if wrong else ''}")
            if found < self.most:
                self.lost.append(f"{self.most} was confirmed and only {found} is there")
        if wrong:
            self.lost.append(wrong)
        self.boots.add(boot)
        self.ended = None
        self.found, self.wrong, self.boot = found, wrong, boot

    def works(self, limit, since=None):
        """It commits something new."""
        since = since or time.time()
        works = lambda: self.lost or self.at > since or self.ended
        early = min(240, limit / 2)
        try:
            until("the database works", works, early)
        except TimeoutError:
            # It may still go on: this disturbs nothing.
            self.trial.look()
            try:
                until("the database works", works, limit - early)
                say(f"     it did work after all, {time.time() - since:.0f} s after it could")
            except TimeoutError:
                self.trial.look(inside=True)
                raise
        if self.ended and not self.lost and self.at <= since:
            self.trial.look(inside=True)
            raise SystemExit(f"the program of the database ended by itself inside of the machine: {self.ended}")
        return not self.lost


# ---- The three servers ----

class Trial:
    def __init__(self, servers, image):
        self.s = servers
        self.all = [servers[n] for n in ("a", "b", "c")]
        # Paired with the others, and in no location until it takes the place of one that is lost.
        self.spare = next((s for s in servers if s.name == "d"), None)
        self.image, self.heard, self.cuts, self.nested = image, None, [], False
        # The server whose drive lies, when it may not come back whole: see `liar`.
        self.may_lose = None

    def cut_power(self, *those):
        """And how much of what the store was writing was lost. What an honest drive had flushed has to be there: if it is
        not, the fault is of the drive of the trial, and nothing that comes after it says anything of the store."""
        cuts = lambda s: re.findall(r"^power cut: (\d+) blocks lost of (\d+).*\nwitness: (\d+) blocks lost that had been flushed, of (\d+) written; (\d+) flushes and (\d+) .*\n", s.disks[0].says(), re.M)
        before = {s: len(cuts(s)) for s in those}
        # Two of each three while a drive is asked to keep something: most moments of a drive have nothing on its way.
        honest = [s for s in those if s.on and not s.disks[0].lies]
        if honest and dice.random() < 0.67:
            aim = dice.choice(honest)
            aim.disks[0].stop_in_the_middle(dice.randrange(3, 13))
        self.s.cut_power(*those)
        lost = []
        for s in those:
            until("the drive forgets, and its witness looks", lambda: len(cuts(s)) > before[s], 300)
            l, had, flushed, written, flushes, asked = map(int, cuts(s)[-1])
            lies = s.disks[0].lies
            say(f"     {s.name} lost {l} blocks of {had} that were not kept, and {flushed} that had been flushed; {written} written, {flushes + asked} times asked to keep")
            if flushed and not lies:
                raise SystemExit(f"FAULT OF THE TRIAL, not of the store: the drive of {s.name} lost what it had flushed")
            if written > 1000 and not flushes + asked:
                raise SystemExit(f"FAULT OF THE TRIAL, not of the store: what {s.name} flushes does not reach its drive")
            lost.append((l, had, flushed))
        self.cuts.append(sum(l[0] for l, s in zip(lost, those) if not s.disks[0].lies))
        return lost

    def middle(self):
        return sum(self.cuts) >= 10 and sum(c > 0 for c in self.cuts) * 3 >= len(self.cuts)

    def enough(self, step):
        some, n = sum(c > 0 for c in self.cuts), len(self.cuts)
        check(self.middle(), f"{step} | its cuts were in the middle of something: {some} of {n} lost blocks, {sum(self.cuts)} in all")
        self.cuts = []

    def home(self):
        """The server that has the machine. Two at once would be the worst that can happen."""
        got = []
        for s in self.all:
            code, v = s.api("GET", f"/vms/{VM}")
            if code == 200:
                got.append((s, v))
        running = [s for s, v in got if v["status"] == "running"]
        if len(running) > 1:
            check(False, f"the machine runs in {[s.name for s in running]} at once")
        return running[0] if running else got[0][0] if got else None

    def look(self, inside=False):
        """Why the machine does not go on: its disk, its QEMU, its system, or this trial, that does not hear it. `inside` takes
        from Oxhive its place in that QEMU: only when nothing else is going to be tried."""
        heard = self.heard
        say(f"---- it does not go on. The most it said is {heard.most}, at {heard.at - BEGAN:.0f}; now this is {heard.doing}; before, {getattr(heard, 'last', 'nothing failed')}")
        print(f"     the last it said:\n{heard.tail[-3000:]}", flush=True)
        for s in self.all:
            try:
                p = (self.pools(s) or {}).get("safe") or {}
                print(f"     the store of {s.name}: nodes {json.dumps(p.get('nodes'))}\n       disks {json.dumps(p.get('disks'))}", flush=True)
                code, v = s.api("GET", f"/vms/{VM}")
                if code == 200:
                    print(f"     {s.name} has the machine: {json.dumps(v)[:1500]}", flush=True)
                    print(s.run(THREADS, 60)[1], flush=True)
                    if inside:
                        s.run("systemctl stop oxhive", 60)
                        print(s.run("python3 -", 120, input=INSIDE % VM)[1], flush=True)
            except Exception as e:
                print(f"     {s.name} could not be looked at: {type(e).__name__}: {e}", flush=True)

    def location(self, s):
        code, v = s.api("GET", "/storage")
        return next((l["several"] for l in v if l.get("name") == "safe"), None) if code == 200 else None

    def complete(self, limit=900):
        problems = lambda: [n["problem"] for n in ((self.pools(self.all[0]) or {}).get("safe") or {}).get("nodes", [])]

        def all_say():
            # Its own system refuses to read it, and nothing but a person changes that.
            if self.may_lose and (p := next((p for p in problems() if p and "Structure needs cleaning" in p), None)):
                raise Unmountable(f"what the drive of {self.may_lose.name} lost was of the file system, and Oxhive says it: {p}")
            v = [self.location(s) for s in self.all]
            return all(x and x["health"] == "complete" and not x["away"] and not x["connecting"] for x in v)
        try:
            until("complete", all_say, limit)
        except TimeoutError:
            raise TimeoutError(f"it is not complete in {limit} s: {problems()} {[self.location(s) for s in self.all]}") from None

    def member(self, slot, s, replaced=False):
        return dict(slot=slot, fingerprint=self.who[s.name], name=s.name, address=f"{s.address}:{PORT}", witness=False, replaced=replaced)

    def found(self, name):
        """What the page tells each server when a location is created, with the id that it chooses."""
        return dict(id=os.urandom(6).hex(), name=name, rev=1, failures=1, members=[self.member(i + 1, s) for i, s in enumerate(self.all)], location=None)

    def prepare(self, package, pause=0):
        self.install(package)
        self.pool = self.found("safe")
        for s in self.all:
            must(s, "POST", "/storage/replicated", self.pool | {"capacity_mib": 24 * 1024})
        self.furnish(pause)

    def install(self, package):
        everybody = self.all + ([self.spare] if self.spare else [])
        # What the store writes goes in a drive of its own, that forgets.
        for s in everybody:
            s.sh("d=/dev/disk/by-id/virtio-data; mkfs.ext4 -qF $d && mkdir -p /var/lib/oxhive && echo $d /var/lib/oxhive ext4 defaults 0 2 >> /etc/fstab && mount /var/lib/oxhive", 120)
        self.s.install(package)
        for s in everybody:
            check(s.kvm == self.nested, f"{s.name} {'has KVM' if self.nested else 'has no KVM, as was asked,'} for its machines")
            s.sh("sync")
        self.s.pair(*everybody)
        self.who = {s.name: ask(s, "GET", "/nodes")["fingerprint"] for s in everybody}

    def furnish(self, pause):
        self.complete(120)
        a = self.all[0]
        upload(a, "/imports/system.qcow2", self.image)
        guest = {"hostname": "work", "user": "ana", "password": SECRET, "ssh_keys": [], "network": {"mode": "dhcp"}, "agent": False}
        must(a, "POST", "/imports/system.qcow2", {"id": VM, "name": "work", "cores": 1, "memory_mib": 512 if self.spare else 768, "bus": "virtio", "guest": guest, "locations": ["safe"]}, limit=3600)
        must(a, "POST", f"/vms/{VM}/power/start")
        self.put_to_work(a, pause)
        self.heard = Heard(self)
        check(self.heard.works(600, 1), "a system with its disk in the store works on a database")
        self.complete()

    def put_to_work(self, s, pause):
        from product import Text
        t = Text(s, VM)
        t.expect(rb"login: ", 1800)
        t.send("ana")
        t.expect(rb"assword: ", 120)
        t.send(SECRET)
        t.expect(rb"\$ $", 120)
        t.send("sudo -S -i")
        # Some images of Debian ask nothing here.
        if not t.expect(rb"(assword[^\n]*: |# )$", 60).endswith("# "):
            t.send(SECRET)
            t.expect(rb"# $", 60)
        t.send("stty cols 1000; bind 'set enable-bracketed-paste off'")
        t.expect(rb"# $", 60)
        t.run("cloud-init status --wait > /dev/null; true", 1800)
        data = base64.b64encode(open(HERE + "/at_work.py", "rb").read()).decode()
        t.run(": > /root/w")
        for i in range(0, len(data), 700):
            t.run(f"printf %s {data[i:i + 700]} >> /root/w")
        t.run("base64 -d /root/w > /root/at_work.py")
        # A program that ended is not one that waits for its disk.
        t.run("""echo 'echo "\\n=END boot=$(cut -c1-8 /proc/sys/kernel/random/boot_id) $SERVICE_RESULT $EXIT_CODE $EXIT_STATUS=" > /dev/ttyS0' > /root/ended""")
        # What the system finds wrong in its own file system counts too.
        unit = ["[Unit]", "After=local-fs.target", "[Service]", f"ExecStart=/usr/bin/python3 -u /root/at_work.py /var/lib/work /dev/ttyS0 {pause}", "ExecStopPost=/bin/sh /root/ended", "Restart=no", "[Install]", "WantedBy=multi-user.target"]
        t.run("printf '%s\\n' " + " ".join(f"'{l}'" for l in unit) + " > /etc/systemd/system/work.service")
        # So that its kernel answers to the keys of `INSIDE`.
        t.run("echo kernel.sysrq=1 > /etc/sysctl.d/99-trial.conf && sysctl -q kernel.sysrq=1")
        t.run("systemctl daemon-reload && systemctl enable work && systemctl mask serial-getty@ttyS0 && sync && systemctl start --no-block work")
        t.s.close()

    def rise(self):
        """Everything has its power again, and the machine is started if nobody does. Since when it could."""
        for s in self.all:
            if not s.on:
                s.begin()
        for s in self.all:
            try:
                s.wait()
            except Exception:
                if s is self.may_lose and "emergency mode" in open(s.dir + "/serial.log", errors="replace").read().rsplit("Linux version", 1)[-1]:
                    raise Unmountable(f"{s.name} stays in the emergency mode of its system: what its drive lost was of the file system") from None
                raise
            until(f"the page of {s.name}", lambda: s.api("GET", "/vms")[0] == 200, 300)
        since = time.time()
        until("some server has the machine", self.home, 600)
        why = None
        def started():
            nonlocal why
            h = self.home()
            code, v = h.api("GET", f"/vms/{VM}") if h else (0, None)
            if code != 200:
                return False
            # High availability may start it first.
            why = None if v["status"] == "running" else task(h, "POST", f"/vms/{VM}/power/start")
            return v["status"] == "running"
        try:
            until("it starts", started, 600)
        except TimeoutError as e:
            raise TimeoutError(f"{e}: {why}") from None
        return since

    def back(self, what):
        """It all has to go on, and nothing confirmed can be missing."""
        since = self.rise()
        good = self.heard.works(900, since)
        check(good, what, "| all that was confirmed is there" if good else f"| {self.heard.lost}")
        if not good:
            raise SystemExit("what was confirmed is not there: nothing else is tried, to keep it as it is")
        self.complete()
        n = [works(s, VM) for s in self.all]
        check(sum(n) == 1, what, f"| it runs once: {n}")
        check(True, what, f"| complete {time.time() - since:.0f} s after the power is back")

    def pools(self, s):
        """What the store of that server says of each location, by name."""
        code, v = s.api("GET", "/storage/replicated")
        return {l["name"]: l for l in v["locations"]} if code == 200 and v["running"] else None

    def read_from(self, s, what):
        """The machine goes to that server and starts again there: it reads its copy, and looks at everything."""
        h = self.home()
        if h is not s:
            insist(h, "POST", f"/vms/{VM}/migrate", {"node": self.who[s.name], "pause_ms": 3000}, limit=600)
        boot = self.heard.boot
        must(s, "POST", f"/vms/{VM}/power/stop")
        must(s, "POST", f"/vms/{VM}/power/start")
        until("the system starts", lambda: self.heard.lost or self.heard.boot != boot, 900)
        good = self.heard.works(300)
        check(good, what, f"| read from the copy of {s.name}, everything is there" if good else f"| {self.heard.lost}")
        if not good:
            raise SystemExit("what was confirmed is not there: nothing else is tried, to keep it as it is")

    def cut(self, what, victims, act, again=None, most=20):
        """The power goes at any moment of something. `act` has the server of the machine."""
        h, why = self.home(), []
        t = threading.Thread(target=lambda: why.append(self.quiet(act, h)), daemon=True)
        t.start()
        if callable(most):
            wait = most(h, t)
        else:
            wait = dice.uniform(0, most)
            t.join(wait)
        names = [s.name for s in victims(h)]
        say(f"---- {what}, {wait:.1f} s after it begins, {'already done' if why else 'in the middle'}: without power {names}")
        self.cut_power(*victims(h))
        time.sleep(dice.uniform(0, 40))
        self.back(f"{what}, cut {names}")
        t.join(1300)
        say(f"     what was cut ended with: {why[0] or 'done'}" if why else "     what was cut never ended")
        if again:
            again(self.home())
            check(self.heard.works(300), what, "| and it can be done again")
            self.complete()

    @staticmethod
    def quiet(act, h):
        try:
            return act(h)
        except (Exception, SystemExit) as e:
            return f"{type(e).__name__}: {e}"

    def others(self, h):
        return [s for s in self.all if s is not h]


# ---- What is cut in the middle ----

mine = lambda h: [h]
def victims(T):
    return {"its server": mine, "another one": lambda h: T.others(h)[:1], "the three": lambda h: T.all}


def disk_in(h):
    return (ask(h, "GET", f"/vms/{VM}")["disks"][0].get("place") or {}).get("location")


def each(name, act, again=None, most=20, before=None):
    def f(T):
        # All of them, and in a slow computer again, until what they lost is what `enough` asks for.
        for _ in range(3):
            for who, v in victims(T).items():
                if before:
                    before(T)
                T.cut(f"{name}, {who}", v, lambda h: act(T, h), again and (lambda h: again(T, h)), most)
            if T.middle():
                break
    return f


def copying(h, t):
    """Waits until any moment of the copy of a disk, by how much of it is done: it takes from seconds to a minute."""
    begun, far, seen = time.time(), dice.uniform(5, 85), []
    while t.is_alive() and time.time() - begun < 600:
        code, v = h.api("GET", f"/vms/{VM}")
        now = code == 200 and v.get("disk_move") or {}
        at = round(100 * now["done"] / now["total"]) if now.get("total") else None
        if at is not None and at not in seen[-1:]:
            seen.append(at)
            if at >= far:
                break
        time.sleep(0.05)
    say(f"     the copy was at {seen[-1] if seen else 'nothing'} %, and it was to be cut at {far:.0f} %")
    return time.time() - begun


number = iter(range(1, 10 ** 6))
def snapshot(T, h):
    insist(h, "POST", f"/vms/{VM}/snapshots", {"name": f"s{next(number)}"})

def clear(T, h):
    for x in ask(h, "GET", f"/vms/{VM}/snapshots"):
        insist(h, "DELETE", f"/vms/{VM}/snapshots/{x['name']}")
    snapshot(T, h)

def grow(T, h):
    size = ask(h, "GET", f"/vms/{VM}")["disks"][0]["size_gib"]
    insist(h, "POST", f"/vms/{VM}/disks/0/resize", {"size_gib": size + 1})

def move(to):
    return lambda T, h: None if disk_in(h) == to else insist(h, "POST", f"/vms/{VM}/disks/0/move", {"location": to})

def place(where):
    return lambda T: move(where)(T, T.home())

def migrate(T, h):
    must(h, "POST", f"/vms/{VM}/migrate", {"node": T.who[dice.choice(T.others(h)).name], "pause_ms": 3000})

def create(T, h):
    id = 200 + next(number)
    insist(h, "POST", "/vms", {"id": id, "settings": {"name": f"new-{id}", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1, "location": "safe"}]})
    insist(h, "DELETE", f"/vms/{id}")

def backup(T, h):
    insist(h, "POST", f"/vms/{VM}/backups")

def rebuilding(T):
    """One that was away comes back with a lot to receive, and the power goes while it does."""
    for who in ("the one that is behind", "one that gives", "the three"):
        h = T.home()
        behind, other = T.others(h)
        T.cut_power(behind)
        since = time.time()
        time.sleep(90)
        check(T.heard.works(120, since), "without one of the three it goes on")
        behind.begin()
        until("it is being completed", lambda: (T.location(h) or {}).get("health") in ("rebuilding", "complete"), 300)
        T.cut(f"completing a copy, {who}", lambda _: {"the one that is behind": [behind], "one that gives": [other], "the three": T.all}[who], lambda h: None, None, 10)

def twice(T):
    """The power goes again while everything is starting."""
    for i in range(8):
        if i >= 4 and T.middle():
            break
        T.cut_power(*T.all)
        for _ in range(dice.randrange(1, 4)):
            for s in T.all:
                s.begin()
            time.sleep(dice.uniform(2, 60))
            T.cut_power(*T.all)
        T.back(f"cut again while starting, {i + 1}")

def goes_on(T):
    """Without one of them the system does not stop. How long it waits is measured."""
    # Twice each one, and more until what they lost is what `enough` asks for: most moments have nothing on its way to a drive.
    while len(T.cuts) < 4 or (len(T.cuts) < 14 and not T.middle()):
        s = T.others(T.home())[len(T.cuts) % 2]
        n, slowest, last = T.heard.most, 0, time.time()
        T.cut_power(s)
        end = time.time() + 60
        while time.time() < end:
            if T.heard.most != n:
                n, slowest, last = T.heard.most, max(slowest, time.time() - last), time.time()
            time.sleep(0.05)
        slowest = max(slowest, time.time() - last)
        check(slowest < 30, f"when {s.name} dies the database waits {slowest:.1f} s at most, counting that it speaks once a second")
        T.back(f"{s.name} was away")

def elsewhere(T):
    """The server of the machine dies and does not come back until the machine runs in another one."""
    T.s.cluster(*T.all)
    from servers import find
    h = T.home()
    until("it is protected", lambda: h.api("PUT", f"/ha/machines/{VM}", {"order": 1})[0] == 204, 300)
    def armed():
        v = h.api("GET", "/ha")[1]
        return any(m.get("id") == VM and m.get("armed", True) for m in find(v, "machines")) and v
    say("    ", json.dumps(until("high availability knows it", armed, 300))[:2000])
    time.sleep(60)
    for i in range(3):
        h, since = T.home(), time.time()
        T.cut_power(h)
        check(T.heard.works(900, since), f"its server dies: in another one after {time.time() - since:.0f} s, with all that was confirmed")
        now = T.home()
        check(now is not h, f"it runs in {now.name}, and it was in {h.name}")
        h.start()
        time.sleep(60)
        T.back(f"{h.name} is back")
        time.sleep(60)
    must(T.home(), "DELETE", f"/ha/machines/{VM}")

class Unmountable(Exception):
    pass


def liar(T):
    """One of the three says that it keeps what it does not. The other two are enough, and it finds out."""
    a, b, c = T.all
    # It loses the tables of the file system too, and by itself a system does not mend that when it starts: a person has to say so.
    c.sh("echo 'GRUB_CMDLINE_LINUX=\"$GRUB_CMDLINE_LINUX fsck.mode=force fsck.repair=yes\"' > /etc/default/grub.d/90-trial.cfg && update-grub 2>&1 && grep -q fsck.repair=yes /boot/grub/grub.cfg && sync", 120)
    T.may_lose = c
    for i in range(9):
        # More than three until those of the other two, that are honest, were in the middle of something.
        if i >= 4 and T.middle():
            break
        try:
            T.cut(f"the drive of c lies, {i + 1}", lambda h: T.all, lambda h: None)
        except Unmountable as e:
            # Not even that was enough. For the others it is a server that is lost.
            say(f"     {e}")
            T.s.cut_power(c)
            T.all = [a, b]
            good = T.heard.works(900, T.rise())
            check(good, "without c, all that was confirmed is there" if good else f"without c: {T.heard.lost}")
            check(sum(works(s, VM) for s in T.all) == 1, "without c, it runs once")
            until("they say who is missing", lambda: (d := its_disk(T, T.home())) and d["safety"] == "at_risk" and "c " in d["words"], 120)
            check(True, "and it is said that c is missing")
            T.cuts = []
            return
        said = c.run("journalctl -b --no-pager -o cat -u 'systemd-fsck@*' | grep -v '^/dev/vda' | tail -n 6", 60)[1].strip()
        say(f"     the file system of c, when it started: {said or 'nothing'}")
    T.enough("liar")

def nobody(T):
    """The drives of the three lie, and a cut leaves them as they were when they were switched on: old, and whole.
    So the system starts, and what it confirmed since then is missing."""
    for s in T.all:
        s.shut_down(600)
    before = T.heard.most
    since = T.rise()
    assert T.heard.works(900, since), T.heard.lost
    time.sleep(20)
    confirmed = T.heard.most
    assert confirmed > before + 20, f"it has confirmed nothing new: {before}, {confirmed}"
    lost = T.cut_power(*T.all)
    assert all(l == had and 0 < had < 65536 and flushed for l, had, flushed in lost), f"the drives did not lose all since they were switched on: {lost}"
    boot = T.heard.boot
    T.rise()
    until("the system starts and says what it has", lambda: T.heard.boot != boot, 900)
    found, wrong = T.heard.found, T.heard.wrong
    check(not wrong and before <= found < T.heard.most, f"{T.heard.most} was confirmed and {found} is there{', but ' + wrong if wrong else ''}: this trial notices what is missing")
    # Here the machine works, and it is the end: what is looked at when one does not go on has to be seen some time.
    T.look(inside=True)

# ---- What has to be left when the power goes in the middle, written before any of them had run ----

LEAVES = {
    "creating the location": """The other location, and the machine in it, notice nothing but the servers that are missing.
        In each server the new location is there or it is not, and its store works. Asking for the same again in the three,
        with the same id, ends it whatever each one had, and a disk can be created there, is complete and can be deleted.
        Then every server can leave it.""",
    "importing": """The machine that was being imported is not there, or it is there and starts. Importing it again works,
        and its system starts. What was left of the disk of the one that was cut belongs to no machine, can be seen, and
        can be deleted. The machine that already worked loses nothing.""",
    "replacing": """The server that was lost counts for nothing any more, also if the power goes before everybody knew that it
        was replaced: asking for the same again ends it. The machine starts with all that it had confirmed. The location is
        not said to be complete until the new server has its copy, and then that copy is enough to start the machine. When the
        one that was lost comes back, nobody listens to it and the machine runs only once.""",
    "scrubbing": """What was damaged in one copy is found and written again from the others by itself, also if the power goes
        while it is being looked for. The machine never reads what is damaged. At the end the copy that was damaged is
        enough to start the machine, with everything whole.""",
    "brought back": """Two of three lost what they had confirmed, and the one that remembers is away. While nobody starts the
        machine, nobody writes in the disk, even if somebody looks at it, and the page says that it is not complete and who is missing. When that one comes back,
        the machine starts with all that was confirmed, and then each of the three copies is enough.""",
    "given up": """The same, but the machine was started without the one that remembers. It starts whole, from an earlier moment. When
        that one comes back the disk stops, and stays stopped until a person decides. Before pressing, the page says who has the newer data,
        from when it is, since when the disk goes on without it, what is given up and that it cannot be undone. After pressing, the
        machine goes on from where it was, nothing that was given up comes back in any of the three copies, not even a row, nor when that
        server is switched on again.""",
    "page": """Everything of a replicated location that a person needs can be done from the page: creating it, a machine on
        it, finishing one that was left halfway, and replacing a server that is lost. From 60 s after a server falls until the new one has
        its copy, the page never says that a disk is complete, in light nor in dark, and it says which server is missing.""",
}


def founding(T):
    """The same is asked again as many times as it is cut."""
    for i in range(3):
        for who, v in victims(T).items():
            pool = T.found(f"new-{next(number)}") | {"capacity_mib": 2048}

            def create_it(h):
                for s in T.all:
                    must(s, "POST", "/storage/replicated", pool)

            def end_it(h):
                for s in T.all:
                    pools = until(f"the store of {s.name} works", lambda: T.pools(s), 120)
                    say(f"     {s.name} {'has' if pool['name'] in pools else 'does not have'} {pool['name']}")
                for s in T.all:
                    insist(s, "POST", "/storage/replicated", pool, limit=120)
                ready = lambda s: (l := (T.pools(s) or {}).get(pool["name"])) and all(n["connected"] and not n["connecting"] and not n["problem"] and n["total"] for n in l["nodes"])
                until("the new location works in the three", lambda: all(ready(s) for s in T.all), 120)
                id = 200 + next(number)
                must(h, "POST", "/vms", {"id": id, "settings": {"name": f"new-{id}", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1, "location": pool["name"]}]})
                until("its disk is complete", lambda: [d["state"]["safety"] for d in T.pools(h)[pool["name"]]["disks"]] == ["complete"], 300)
                must(h, "DELETE", f"/vms/{id}")
                # At once, and at the first try: who leaves tells the others what was deleted.
                for s in T.all:
                    must(s, "DELETE", f"/storage/replicated/{pool['name']}")
                    assert pool["name"] not in T.pools(s), "it has not left it"
            T.cut(f"creating the location, {who}", v, create_it, end_it, 1.5)


def loose(T):
    """The files of the disks that no machine of any server has. What one of them has just deleted is in the lists of the others
    until they are told, and it is not something that was left: the three have to agree, and soon."""
    begun, lists = time.time(), []
    def agree():
        pools = [T.pools(s) for s in T.all]
        if not all(p and "safe" in p for p in pools):
            return False
        lists[:] = [{d["file"]: d["machine"] for d in p["safe"]["disks"]} for p in pools]
        return all(set(l) == set(lists[0]) for l in lists)
    try:
        until("the three servers list the same disks", agree, 30)
    except TimeoutError as e:
        raise TimeoutError(f"{e}: {lists}") from None
    say(f"     the three list the same {len(lists[0])} disks after {time.time() - begun:.1f} s")
    return [f for f in lists[0] if all(l[f] is None for l in lists)]


def bring(T, h, id):
    h.api("DELETE", "/imports/again.qcow2")
    upload(h, "/imports/again.qcow2", T.image)
    must(h, "POST", "/imports/again.qcow2", {"id": id, "name": f"again-{id}", "cores": 1, "memory_mib": 512, "bus": "virtio", "locations": ["safe"]}, limit=3600)


def boots(T, h, id):
    from product import Text
    must(h, "POST", f"/vms/{id}/power/start")
    Text(h, id).expect(rb"login: ", 900)
    must(h, "POST", f"/vms/{id}/power/stop")


def importing(T):
    # Each one, and then again until what they lost is what `enough` asks for.
    for i, (who, v) in enumerate(list(victims(T).items()) * 3):
        if i >= 3 and T.middle():
            break
        id = 300 + next(number)

        def end_it(h):
            if h.api("GET", f"/vms/{id}")[0] == 200:
                boots(T, h, id)
                check(True, f"importing, {who} | the machine was there, and its system starts")
                must(h, "DELETE", f"/vms/{id}")
            left = loose(T)
            say(f"     {len(left)} disks were left without a machine")
            for f in left:
                insist(h, "DELETE", f"/storage/replicated/safe/disks/{f}", limit=300)
            check(not loose(T), f"importing, {who} | what was left could be deleted")
            bring(T, h, id)
            boots(T, h, id)
            must(h, "DELETE", f"/vms/{id}")
            check(not loose(T), f"importing, {who} | a machine that is deleted leaves no disk in any of the three")
        T.cut(f"importing, {who}", v, lambda h: bring(T, h, id), end_it, 90)


def replacing(which):
    """There is a fourth server for this, and it can only be done once: each one is a trial of its own."""
    def f(T):
        h = T.home()
        lost, other = T.others(h)
        T.cut_power(lost)
        since = time.time()
        time.sleep(60)
        check(T.heard.works(120, since), "without the one that is lost, it goes on")
        check((T.location(h) or {}).get("health") != "complete", f"and the location is not said to be complete: {T.location(h)}")
        new = T.pool | {"rev": 2, "members": [T.member(m["slot"], T.spare, True) if m["name"] == lost.name else m for m in T.pool["members"]]}

        def replace(limit):
            # In the order of the page: the new one, and then the one of the page, that tells the others.
            insist(T.spare, "POST", "/storage/replicated", new | {"capacity_mib": 24 * 1024}, limit=limit)
            insist(h, "POST", "/storage/replicated", new, limit=limit)

        def cut(wait):
            who = {"the new one": [T.spare], "its server": [h], "all": T.all}[which]
            what = f"replacing {lost.name}, {wait:.1f} s after asking, {which}"
            time.sleep(wait)
            say(f"---- {what}: without power {[s.name for s in who]}")
            T.cut_power(*who)
            time.sleep(dice.uniform(0, 30))
            since = T.rise()
            replace(300)
            good = T.heard.works(900, since)
            check(good, what, "| all that was confirmed is there" if good else f"| {T.heard.lost}")
            if not good:
                raise SystemExit("what was confirmed is not there: nothing else is tried, to keep it as it is")

        T.all = [h, other, T.spare]
        asked = threading.Thread(target=lambda: T.quiet(lambda _: replace(5), h), daemon=True)
        asked.start()
        cut(dice.uniform(0, 3))
        asked.join(120)
        for _ in range(3):
            cut(dice.uniform(0, 15))
        T.complete()
        check(True, "the new one has its copy, and the location is complete")
        lost.begin()
        lost.wait()
        time.sleep(90)
        T.complete(300)
        n = [works(s, VM) for s in (*T.all, lost)]
        check(sum(n) == 1 and not (lost.api("GET", f"/vms/{VM}")[0] == 200), f"the one that was lost is back, and nobody listens to it: {n}")
        say(f"     it says: {[x['problem'] for x in ((T.pools(lost) or {}).get('safe') or {}).get('nodes', [])]}")
        T.read_from(T.spare, "the server that took its place")
    return f


DAMAGE = """
import glob, os, random, sys
r, folder = random.Random(int(sys.argv[1])), "/var/lib/oxhive/store/copies/oxhive-store-" + sys.argv[2]
files = [f for f in sorted(glob.glob(folder + "/seg-*.log"))[:-1] if os.path.getsize(f) > 4 << 20]
done = 0
for f in r.sample(files, min(3, len(files))):
    with open(f, "r+b", buffering=0) as o:
        for _ in range(8):
            o.seek(r.randrange(1 << 20, os.path.getsize(f) - 8192))
            o.write(r.randbytes(4096))
            done += 1
        os.fsync(o.fileno())
print(done)
"""


def scrubbing(T):
    """The drive of one of them gives back something else than what was written, without any error."""
    for s in T.all:
        # Or a whole look at everything takes longer than the trial.
        s.sh("mkdir -p /etc/systemd/system/oxhive-store.service.d && printf '[Service]\nEnvironment=OXHIVE_STORE_SCRUB=100\n' > /etc/systemd/system/oxhive-store.service.d/trial.conf && systemctl daemon-reload && systemctl restart oxhive-store && sync")
    T.complete()

    def spoil(s):
        s.sh("cat > /root/damage.py", input=DAMAGE)
        n = int(s.sh(f"python3 /root/damage.py {dice.randrange(1 << 30)} {T.pool['id']}"))
        assert n >= 8, f"{n} places were damaged in {s.name}: there is nothing to look for"
        say(f"     {n} places of 4 KiB damaged in the copy of {s.name}")
    found = lambda s: next(n for n in T.pools(s)["safe"]["nodes"] if n["slot"] == T.pools(s)["safe"]["me"])
    # What its store has asked the system to read, and what there is of the location: how far it got, if it does not end.
    def read(s):
        got = s.sh(f"P=$(systemctl show -P MainPID oxhive-store); sed -n 's/^[rw]char: //p' /proc/$P/io; du -sm /var/lib/oxhive/store/copies/oxhive-store-{T.pool['id']} | cut -f1").split()
        return f"{int(got[0]) >> 20} MiB read and {int(got[1]) >> 20} written since it started, and {got[2]} MiB in its folder"
    s = T.others(T.home())[0]
    was = found(s)["damaged"]
    spoil(s)
    until("the damage is found", lambda: found(s)["damaged"] > was, 900)
    check(True, f"without cuts, it finds it by itself: {found(s)['damaged'] - was} pieces")
    T.complete()
    T.read_from(s, "after the damage")
    for who, v in victims(T).items():
        s = T.others(T.home())[0]
        spoil(s)
        T.cut(f"looking for what is damaged, {who}", v, lambda h: time.sleep(30), None, 30)
        # Until it has looked at everything again after the cut.
        now = float(s.sh("date +%s"))
        say(f"     {s.name}: {read(s)}")
        try:
            until("it has looked at everything", lambda: (found(s)["scrubbed"] or 0) > now + 1, 1800)
        finally:
            say(f"     {s.name}, {time.time() - now:.0f} s later: {read(s)}")
        T.complete()
        T.read_from(s, f"looking for what is damaged, {who}")


def abandoned(T, s):
    """Leaves a disk that no machine has, as when the folder of a machine is lost: the page has to be able to delete it."""
    must(s, "POST", "/vms", {"id": 299, "settings": {"name": "lost", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1, "location": "safe"}]})
    s.sh("systemctl stop oxhive && mv /var/lib/oxhive/vms/299 /root/ && systemctl start oxhive", 120)
    until("the disk is there without its machine", lambda: any(d["machine"] is None for d in (T.pools(s) or {"safe": {"disks": []}})["safe"]["disks"]), 120)


def page(T, package):
    """From the page, with replicated_page.mjs. Nothing is prepared through the API but the pairing."""
    # The machine that is made in the page has the first number.
    global VM
    VM += 1
    shots = os.path.abspath(os.environ.get("SHOTS", "shots"))
    os.makedirs(shots, exist_ok=True)
    T.install(package)
    a, b, c = T.all

    def start(part, out=None):
        return subprocess.Popen(["node", HERE + "/replicated_page.mjs", part], env=os.environ | {"URL": a.page(), "PASSWORD": a.first_password(), "SHOTS": shots}, stdout=out, stderr=subprocess.STDOUT if out else None)

    def do(part):
        check(start(part).wait(900) == 0, f"in the page: {part}")
    # What this trial does not have, and what nobody does to their own user, who is the only one.
    fair = [["Release unused space", ["Only while it runs", "Its guest agent does not answer"]], ["Send a file…", "The tools of its system do not answer inside"],
            ["Sound", "It has no sound card (Hardware, Edit)"], ["Empty for maintenance…", "High availability is not running on it. Availability says how to turn it on"],
            *([f"Users | {x}", "You change yours in My account"] for x in ("New password…", "Turn off second factor…")), *([f"Users | {x}", "You cannot do this to your own user"] for x in ("Disable…", "Delete…"))]

    def menus(what):
        got = subprocess.run(["node", HERE + "/../../../../packaging/trial/menus.mjs", what], env=os.environ | {"FAIR": json.dumps(fair), "URL": a.page(), "PASSWORD": a.first_password(), "SHOTS": shots}, timeout=1800)
        return got.returncode == 0
    say("the runner, with the four servers on:", " ".join(re.findall(r"MemAvailable: +(\d+ kB)", open("/proc/meminfo").read())), "available")
    do("create")
    T.pool = next(l for l in ask(a, "GET", "/storage/replicated")["locations"] if l["name"] == "safe")
    # As when the power goes after the first one was told.
    must(a, "POST", "/storage/replicated", T.found("half") | {"capacity_mib": 2048})
    do("finish")
    T.furnish(0)
    abandoned(T, a)
    T.complete()
    # The browsers come when the machines are already up, and one after the other but for the two that watch.
    check(menus("walk"), "every menu opens, with all well")
    log = open(shots + "/watch.log", "w")
    watch = start("watch", log)
    time.sleep(30)
    # The first one is of the page and has the machine.
    fell = time.time()
    T.cut_power(c)
    time.sleep(60)
    do("fallen")
    check(menus("walk"), "every menu opens, with a server that fell")
    do("replace")
    T.all = [a, b, T.spare]
    ready, states, names = None, [], {v["id"]: v["settings"]["name"] for v in ask(a, "GET", "/vms")}
    end = time.time() + 1800
    while ready is None and time.time() < end:
        # What the store says of each disk, to compare it with what was read in the page then.
        asked = time.time()
        if p := (T.pools(a) or {}).get("safe"):
            states.append((asked, {d["disk"]["label"] if d["machine"] is None else f"{names.get(d['machine'])}, disk {d['index']}": d["state"]["safety"] for d in p["disks"]}))
        if (T.location(a) or {}).get("health") == "complete":
            ready = time.time()
        time.sleep(0.5)

    def lacks(row, at):
        """Whether the store said that this disk was not complete before and after that moment. The page may be some seconds late."""
        near = [d.get(row.split(" | ")[0]) for t, d in states if at - 15 < t < at + 5]
        return len(near) > 5 and "complete" not in near
    check(ready is not None, "the new server has its copy")
    do("after")
    check(menus("walk") and menus("judge"), "an administrator could use every action of the menus at some moment")
    open(shots + "/stop", "w").close()
    check(watch.wait(120) == 0, "while it was watched, all of it could be read and the page had no errors")
    log.close()
    text = open(shots + "/watch.log").read()
    print(re.sub(r"^WATCH .*\n", "", text, flags=re.M), flush=True)
    seen = [json.loads(l[6:]) for l in text.splitlines() if l.startswith("WATCH ")]
    for dark in (False, True):
        mine = [v for v in seen if v["dark"] == dark]
        during = [v for v in mine if fell + 60 < v["at"] < (ready or end) - 5]
        name = "dark" if dark else "light"
        check(len(during) > 20, f"{name}: it was looked at {len(during)} times while a copy was missing")
        # One whose copies are already in other servers may be whole before the rest.
        false = lambda v: [d for d in v["disks"] if "| Complete" in d and ("c" in d.split(" | ")[-2].split(", ") or lacks(d, v["at"]))]
        wrong = [v for v in during if not v["disks"] or false(v)]
        check(not wrong, f"{name}: no disk that lacked a copy was said to be complete meanwhile", wrong[:2])
        first = next((v["at"] - fell for v in mine if v["at"] > fell and any(r.startswith("safe | c |") and "Not reachable" in r for r in v["nodes"])), None)
        check(first is not None and first < 60, f"{name}: it said that c did not answer after {first and round(first)} s")
        check(mine and all("| Complete" in d for d in mine[-1]["disks"]), f"{name}: at the end it says that all are complete")
        told, before = [], None
        for v in mine:
            now = [re.sub(r"[\d.]+", "N", d) for d in v["disks"]]
            if now != before:
                before = now
                told.append(f"     {v['at'] - fell:7.1f} s  {v['disks']}")
        print("\n".join([f"     what it said in {name}, from when c fell:", *told]), flush=True)
    check(T.heard.works(120), "the system that works in it never stopped for long, and nothing is missing")
    T.read_from(T.spare, "the server that was put from the page")


def two_forget(T):
    """The machine is in b, and the drives of b and c lie. After a cut of the three, only a has what was confirmed since they
    were switched on. The machine is off when they are, so that b and c begin from the same moment, and closed in order."""
    a, b, c = T.all
    h = T.home()
    if h is not b:
        insist(h, "POST", f"/vms/{VM}/migrate", {"node": T.who["b"], "pause_ms": 3000}, limit=600)
    must(b, "POST", f"/vms/{VM}/power/shutdown")
    until("it is off", lambda: b.api("GET", f"/vms/{VM}")[1].get("status") == "stopped", 300)
    before = T.heard.most
    T.complete()
    time.sleep(30)
    for s in T.all:
        s.shut_down(600)
    since = T.rise()
    assert T.heard.works(900, since), T.heard.lost
    T.complete()
    time.sleep(20)
    lost = T.cut_power(a, b, c)
    assert all(l == had and 0 < had < 65536 and flushed for l, had, flushed in lost[1:]), f"the drives of b and c did not lose all since they were switched on: {lost}"
    confirmed = T.heard.most
    assert confirmed > before + 50, f"it has confirmed almost nothing that b and c have not: {before}, {confirmed}"
    say(f"     {before} was confirmed before b and c were switched on, and {confirmed} at the cut: the difference is only in a")
    return before, confirmed


def browser(s, part):
    shots = os.path.abspath(os.environ.get("SHOTS", "shots"))
    os.makedirs(shots, exist_ok=True)
    env = os.environ | {"URL": s.page(), "PASSWORD": s.first_password(), "SHOTS": shots}
    check(subprocess.run(["node", HERE + "/replicated_page.mjs", part], env=env, timeout=900).returncode == 0, f"in the page: {part}")


def its_disk(T, s):
    """What that server says of the disk of the machine."""
    return next((d["state"] for d in ((T.pools(s) or {}).get("safe") or {"disks": []})["disks"] if d["machine"] == VM), None)


def alone(T):
    """b and c have power, and a does not."""
    a, b, c = T.all
    for s in (b, c):
        s.begin()
    for s in (b, c):
        s.wait()
        until(f"the page of {s.name}", lambda: s.api("GET", "/vms")[0] == 200, 300)
    until("b says something of the disk", lambda: its_disk(T, b), 120)


def brought_back(T):
    """The person waits for the server that remembers before starting anything, and nothing is lost."""
    before, confirmed = two_forget(T)
    a, b, c = T.all
    alone(T)
    # What the page and the advice of Oxhive do by themselves: to read its snapshots, the disk is taken.
    say(f"     somebody looks at its snapshots: {ask(b, 'GET', f'/vms/{VM}/snapshots')}")
    end, told = time.time() + 240, None
    while time.time() < end:
        d = its_disk(T, b)
        if d and (d["safety"], d["words"]) != told:
            told = d["safety"], d["words"]
            say("     without a, b says:", *told)
            check(d["safety"] != "complete" and not d["forgotten"], "without a, it is not said to be complete")
        time.sleep(2)
    assert not works(b, VM), "somebody started the machine: this is not what is tried"
    browser(b, "waiting")
    a.begin()
    a.wait()
    # What the page has to say before a person starts it.
    T.complete()
    T.back("a comes back before the machine is started")
    check(T.heard.found >= confirmed, f"nothing is lost: {confirmed} was confirmed, and it starts with {T.heard.found}")
    for s in (c, a, b):
        T.read_from(s, "a came back in time")


def given_up(T):
    """The machine starts with what b and c have, a comes back, and the person goes on without what only a has."""
    before, confirmed = two_forget(T)
    a, b, c = T.all
    boot = T.heard.boot
    alone(T)
    must(b, "POST", f"/vms/{VM}/power/start")
    until("the system starts and says what it has", lambda: T.heard.boot != boot, 900)
    found, wrong = T.heard.found, T.heard.wrong
    check(not wrong and before <= found < confirmed, f"without a it starts from an earlier moment, whole: {confirmed} was confirmed and {found} is there{', but ' + wrong if wrong else ''}")
    # From here on, what counts is what is confirmed from there.
    T.heard.lost, T.heard.most = [], found
    check(T.heard.works(120), "and it works")
    check((its_disk(T, b) or {}).get("safety") not in ("complete", None), "without a, it is not said to be complete")
    a.begin()
    a.wait()
    began = time.time()
    until("it stops when a is back", lambda: (its_disk(T, b) or {}).get("forgotten"), 300)
    say(f"     stopped {time.time() - began:.0f} s after a took commands: {its_disk(T, b)['words']}")
    time.sleep(5)
    most = T.heard.most
    browser(b, "stopped")
    time.sleep(30)
    check(T.heard.most == most and its_disk(T, b)["forgotten"], f"it does not go on by itself: {most} confirmed, and nothing more until somebody decides")
    browser(b, "decide")
    def goes():
        if b.api("GET", f"/vms/{VM}")[1].get("status") == "paused":
            say("     it was paused, and is resumed as a person would")
            must(b, "POST", f"/vms/{VM}/power/resume")
        return T.heard.lost or T.heard.most > most
    until("the machine goes on", goes, 600)
    check(not T.heard.lost and T.heard.boot != boot, f"it goes on from where it was, without starting again: {T.heard.lost}")
    T.complete()
    say(f"     given up: from {found} to {confirmed}, {confirmed - found} confirmed transactions that only a had")
    # The one that had them, first: it cannot bring them back, nor a part of them.
    T.read_from(a, "what was given up does not come back")
    for i in range(2):
        a.shut_down(600)
        a.begin()
        T.back(f"a is switched on again, {i + 1}")
    for s in (c, b, a):
        T.read_from(s, "after going on")


def pauses(T):
    """How long the machine stops when it moves, with this store and with another one, BEFORE, taking turns in the same servers
    and with the same machine at work. It only measures: it fails if a move does not work, or if it is clearly slower."""
    program, before = "/usr/lib/oxhive/oxhive-store", os.environ["BEFORE"]
    for s in T.all:
        s.put(before, "/var/tmp/before")
        s.sh(f"cp {program} /var/tmp/now; chmod 755 /var/tmp/before")
    got = {"before": [], "now": []}
    for turn in range(8):
        which = ("before", "now", "now", "before")[turn % 4]
        h = T.home()
        must(h, "POST", f"/vms/{VM}/power/stop")
        for s in T.all:
            s.sh(f"systemctl stop oxhive-store && cp /var/tmp/{which} {program} && systemctl start oxhive-store", 120)
        T.complete()
        boot = T.heard.boot
        must(h, "POST", f"/vms/{VM}/power/start")
        until("the system starts", lambda: T.heard.lost or T.heard.boot != boot, 600)
        T.heard.works(300)
        for _ in range(8):
            h = T.home()
            code, v = h.api("POST", f"/vms/{VM}/migrate", {"node": T.who[dice.choice(T.others(h)).name], "pause_ms": 3000})
            assert code == 202, (code, v)
            t = until("the move", lambda: (lambda c, t: c == 200 and t["state"] not in ("running", "waiting") and t)(*h.api("GET", f"/tasks/{v['task']}")), 600)
            ms = re.search(r"was stopped for (\d+) ms", str(t))
            check(t["state"] == "ok" and ms, f"moved with the store of {which}: {t.get('message')}")
            got[which].append(int(ms[1]))
            T.complete()
    for which, all in got.items():
        all.sort()
        say(f"     stopped with the store of {which}: median {all[len(all) // 2]} ms, from {all[0]} to {all[-1]}, {len(all)} moves: {all}")
    b, n = (got[x][len(got[x]) // 2] for x in ("before", "now"))
    check(n < b * 1.25 + 20, f"it does not stop for clearly longer: {b} ms before, {n} ms now")

def memory(T):
    """Whether this computer runs well a machine that is inside of a server, while the others lose their power and come back.
    The program that looks at its own memory is in the computer itself, in the server, and in machines of QEMU alone, one for each kind of
    processor: without Oxhive and without the store. If it breaks there, that a program broke in the machine of the trial says nothing of
    the store. The first turns cut nothing, to compare."""
    a, others, program, kinds = T.all[0], T.all[1:], HERE + "/remembers.py", ("max", "host", "emulated")
    seed = {"write_files": [{"path": "/root/remembers.py", "encoding": "b64", "content": base64.b64encode(open(program, "rb").read()).decode()}],
            "runcmd": [["systemd-run", "--unit=remembers", "-p", "Restart=always", "-p", "StartLimitIntervalSec=0", "python3", "/root/remembers.py", "150", "/dev/ttyS0"]]}
    with open("/var/tmp/user-data", "w") as f:
        f.write("#cloud-config\n" + json.dumps(seed))
    with open("/var/tmp/meta-data", "w") as f:
        f.write("instance-id: alone\nlocal-hostname: alone\n")
    subprocess.run(["genisoimage", "-quiet", "-output", "/var/tmp/alone.iso", "-volid", "cidata", "-joliet", "-rock", "/var/tmp/user-data", "/var/tmp/meta-data"], check=True)
    a.put("/var/tmp/alone.iso", "/root/alone.iso")
    a.put(T.image, "/root/alone.img")
    a.put(program, "/root/remembers.py")
    a.sh("touch /run/remembers; systemd-run -q --unit=remembers python3 /root/remembers.py 100 /run/remembers")
    def alone(k):
        a.sh(f"systemd-run -q --unit=alone-{k} qemu-system-x86_64 -machine q35 -accel {'tcg -cpu max' if k == 'emulated' else 'kvm -cpu ' + k} -smp 1 -m 448M -display none -monitor none -nic user -serial file:/run/alone-{k} "
             "-drive file=/root/alone.img,if=virtio,format=qcow2,snapshot=on -drive file=/root/alone.iso,if=virtio,format=raw,readonly=on")
    for k in kinds:
        alone(k)
    again = dict.fromkeys(kinds, 0)
    def stuck():
        """Starts again the ones whose own system did not find its disk or its programs, a few times and saying it: there is nothing of ours in them."""
        for k in kinds:
            if again[k] < 3 and "(initramfs)" in a.run(f"tail -c 300 /run/alone-{k}")[1]:
                again[k] += 1
                say(f"     alone, {k}: its system did not start, without anything of ours in it. Started again, time {again[k]}:")
                print(a.run(f"tail -n 12 /run/alone-{k}")[1], flush=True)
                a.sh(f"systemctl stop alone-{k}; systemctl reset-failed alone-{k} 2>/dev/null; rm -f /run/alone-{k}")
                alone(k)
    # It writes there only after its first look at everything, and it is read before.
    open("/var/tmp/remembers", "w").close()
    here = subprocess.Popen([sys.executable, program, "600", "/var/tmp/remembers"])
    broke, told = {}, set()
    def say_all():
        """How many times each one looked, how many pages were wrong, and how many things broke in it."""
        got = {}
        texts = {"this computer": open("/var/tmp/remembers", errors="replace").read(), "the server": a.run("cat /run/remembers")[1]}
        texts |= {f"alone, {k}": a.run(f"grep -aE '=(MEM|BAD)|segfault at|general protection|Kernel panic|BUG: |Oops: |traps: |Code: |Linux version' /run/alone-{k}")[1] for k in kinds}
        for name, text in texts.items():
            last = re.findall(r"=MEM turns=(\d+) bad=(\d+)=", text)
            for l in text.splitlines():
                if not re.search("=MEM|Linux version", l) and l.strip() and (name, l) not in told:
                    told.add((name, l))
                    say(f"     {name}: {l.strip()[:300]}")
            broke[name] = len(re.findall("segfault at|general protection|Kernel panic|BUG: |Oops: ", text)) + max(0, text.count("Linux version") - 1)
            got[name] = (len(last), max((int(b) for _, b in last), default=0), broke[name])
        return got
    try:
        try:
            until("the machines alone look at their memory", lambda: stuck() or all(n for n, *_ in say_all().values()), 1800)
        except TimeoutError:
            # One that does not get there is an answer too, and the others are still worth looking at.
            for k in kinds:
                if not say_all()[f"alone, {k}"][0]:
                    say(f"     alone, {k}: it has not looked at its memory, and this is the last it said:")
                    print(a.run(f"tail -n 25 /run/alone-{k}; ps -o time,stat,args -C qemu-system-x86_64 | cut -c1-120")[1], flush=True)
        quiet, turns = 6, 22
        for turn in range(turns):
            s, before = others[turn % 2], dict(broke)
            if turn >= quiet:
                T.cut_power(s)
            time.sleep(dice.uniform(5, 25))
            if turn >= quiet:
                s.start()
            time.sleep(25)
            now = say_all()
            say(f"turn {turn + 1}, {f'{s.name} cut' if turn >= quiet else 'nothing cut'}: times said, pages wrong and what broke {now}; broke now {dict((k, broke[k] - before[k]) for k in broke if broke[k] != before[k])}; the database {T.heard.most}, {T.heard.at - time.time():.0f} s ago")
        for name, (n, bad, what) in now.items():
            check(n and not bad and not what, f"{name} works well: {bad} pages wrong, {what} times that something broke, said {n} times")
        check(T.heard.works(120), "the machine of the trial goes on")
    finally:
        here.kill()

def full(T):
    """The drive of one of them fills up, and then has room again."""
    # Again until what they lost is what `enough` asks for: a drive that is full has almost nothing on its way to it.
    for _ in range(6):
        s = T.others(T.home())[0]
        s.run("fallocate -l $(( $(df --output=avail -B1 /var/lib/oxhive | tail -1) - 1048576 )) /var/lib/oxhive/ballast; sync", 120)
        time.sleep(90)
        check(T.heard.works(120), f"the drive of {s.name} is full and the system goes on")
        say(f"     it says: {T.location(T.home())}")
        # Starting with a drive that has no room is another moment that can go wrong.
        T.cut_power(s)
        s.start()
        say(f"     with no room at its start: {T.location(T.home())}")
        s.sh("rm /var/lib/oxhive/ballast; sync")
        # And so is what comes with the room: it is written all that it has missed.
        time.sleep(dice.uniform(0, 10))
        T.cut_power(s)
        T.back(f"{s.name} has room again")
        if T.middle():
            break


STEPS = {
    "writing": each("writing", lambda T, h: time.sleep(60), most=60),
    "snapshot": each("taking a snapshot", snapshot, clear, 6),
    "growing": each("growing the disk", grow, grow, 6),
    "creating": each("creating and deleting another machine", create, create, 10),
    "backup": each("a backup", backup, backup, 60),
    "moving out": each("moving the disk out", move(None), None, copying, place("safe")),
    "moving in": each("moving the disk in", move("safe"), None, copying, place(None)),
    "migrating": each("moving the machine to another server", migrate, migrate, 30),
    "completing": rebuilding,
    "twice": twice,
    "without one": goes_on,
    "creating the location": founding,
    "importing": importing,
    "scrubbing": scrubbing,
    "elsewhere": elsewhere,
    "full": full,
    "liar": liar,
    "nobody keeps": nobody,
    "replacing, the new one": replacing("the new one"),
    "replacing, its server": replacing("its server"),
    "replacing, all": replacing("all"),
    "page": page,
    "brought back": brought_back,
    "given up": given_up,
    "pauses": pauses,
    "memory": memory,
}
# Which drives lie in those that go alone, and those that have a fourth server.
ALONE = {"liar": "c", "nobody keeps": "abc", "replacing, the new one": "", "replacing, its server": "", "replacing, all": "", "page": "", "brought back": "bc", "given up": "bc", "pauses": "", "memory": ""}
# With the drives that lie, what goes after a cut is all that was written since they were switched on: a cut more would lose it again.
FORGET = ("nobody keeps", "brought back", "given up")
FOUR = {x for x in ALONE if x.startswith("replacing") or x == "page"}


def main():
    from servers import Disk, Servers
    package, image, steps = sys.argv[1], sys.argv[2], sys.argv[3:]
    steps = steps or [x for x in STEPS if x not in ALONE]
    assert all(x in STEPS for x in steps), f"the steps are {list(STEPS)}"
    assert len(steps) == 1 or not set(steps) & set(ALONE), f"these go alone: {list(ALONE)}"
    say("seed", seed, "steps", steps)
    say("this computer:", re.search("model name.*", open("/proc/cpuinfo").read())[0], os.uname().release, open("/sys/kernel/mm/transparent_hugepage/enabled").read().strip())
    names = ["a", "b", "c"] + (["d"] if steps[0] in FOUR else [])
    disks = {n: [Disk("40G", name="data", witness=True, forgets=0.0 if steps[0] in FORGET and n in ALONE[steps[0]] else 0.5, lies=n in ALONE.get(steps[0], ""))] for n in names}
    # Three machines more fit in a server of `memory`: with 3 GiB its system ran out of memory, and ended the one that is tried.
    # A machine with KVM inside of a server that is itself a machine of a rented computer, which is one too, breaks by itself now and then:
    # its programs and its kernel, also with QEMU alone (the step `memory`). So here QEMU emulates it, and what breaks is of who is tried.
    nested = steps == ["memory"] or bool(os.environ.get("NESTED"))
    with Servers(names, image=image, disks=disks, qemu={n: [] if nested else ["-cpu", "host,-vmx,-svm"] for n in names}, memory=2560 if steps[0] in FOUR else 4096 if steps == ["memory"] else 3072, cpus=2, root_forgets=0.5) as s:
        T = Trial(s, image)
        T.nested = nested
        try:
            # The drives of the control have to have room for all that is written until the cut.
            if steps != ["page"]:
                T.prepare(package, (0.05 if steps == ["nobody keeps"] else 0.15) if steps[0] in FORGET else 0)
            for x in steps:
                say(f"======== {x}")
                if (leaves := LEAVES.get(x.split(",")[0])):
                    say("what it has to leave:", " ".join(leaves.split()))
                STEPS[x](T, *([package] if x == "page" else []))
                if x not in (*FORGET, "liar", "page", "pauses", "memory"):
                    T.enough(x)
            if steps[0] not in FORGET and not T.may_lose:
                T.cut_power(*T.all)
                T.back("at the end, the three")
        except (Exception, SystemExit) as e:
            check(False, f"{type(e).__name__}: {e}")
        if failed:
            for x in s:
                try:
                    code, text = x.run("journalctl --no-pager -b -n 200 -u oxhive-store -u oxhive -u oxhive-node; tail -n 100 /var/lib/oxhive/logs/vm.log | grep -v Password:", 60)
                    print(f"######## {x.name}\n{text}", flush=True)
                except Exception as e:
                    print(f"######## {x.name} says nothing: {e}", flush=True)
    say(f"{len(failed)} failed, seed {seed}")
    for f in failed:
        print("  ", f)
    return bool(failed)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(main())
