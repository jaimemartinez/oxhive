#!/usr/bin/env python3
"""The database of the cluster on a drive that gives errors for a while, read as a power cut would leave it.

    CI=true python3 packaging/trial/cluster-drive.py target/debug [--expect-loss]

It needs e2fsprogs and dmsetup, and `oxhive` and `oxhive-cluster` in that folder. With --expect-loss the program is one that believes
the memory of the system: something that it confirmed has to be missing, or this tries nothing.
"""
import http.client, json, mmap, os, signal, subprocess, sys, threading, time
from failing import BLOCK, ROOT, Drive, case, check, drop, end, failures, forget, run, say, until

BIN, LOSES = os.path.abspath(sys.argv[1]), "--expect-loss" in sys.argv
CLUSTER = f"{BIN}/oxhive-cluster"
nodes = []


class Node:
    """One that `oxhive` starts again each time that it ends."""

    def __init__(self, name, number, data):
        self.name, self.data = name, data
        self.port, self.api, self.status = (18600 + number * 10 + i for i in range(3))
        # As systemd gives it. It is not on the drive that fails.
        self.own = f"{ROOT}/own-{name}"
        os.makedirs(f"{self.own}/run")
        self.p, self.said = None, {}

    def make(self, invite=None):
        how = ["join", "-"] if invite else ["init"]
        run(CLUSTER, "--data", self.data, *how, "--name", self.name, "--address", f"127.0.0.1:{self.port}", "--memory-mib", "1024", input=(invite or "") + "\n")

    def invite(self):
        """It is refused while the last one is still joining."""
        got = []

        def asked():
            r = subprocess.run([CLUSTER, "--data", self.data, "invite"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            got.append(r.stdout.strip())
            return r.returncode == 0

        try:
            until("it invites", asked, 60)
        except SystemExit as e:
            raise SystemExit(f"{e}: {got[-1:]}")
        return got[-1].splitlines()[0]

    def start(self):
        with open(f"{self.own}/oxhive.toml", "w") as f:
            f.write(f'listen = "127.0.0.1:{self.status}"\n[[modules]]\nname = "cluster"\ncommand = "{CLUSTER}"\n'
                    f'args = ["--data", "{self.data}", "serve", "--api", "127.0.0.1:{self.api}"]\nhealth_url = "http://127.0.0.1:{self.api}/healthz"\n')
        with open(f"{self.own}/oxhive.log", "a") as out:
            self.p = subprocess.Popen([f"{BIN}/oxhive", "run", "--config", f"{self.own}/oxhive.toml", "--data", f"{self.own}/data"],
                                      env={**os.environ, "RUNTIME_DIRECTORY": f"{self.own}/run"}, stdin=subprocess.DEVNULL, stdout=out, stderr=out)
        nodes.append(self)

    def stop(self):
        if self.p:
            self.p.send_signal(signal.SIGTERM)
            self.p.wait(60)
            self.p = None

    def call(self, method, path, body=None, limit=12):
        try:
            with open(f"{self.data}/api.token") as f:
                token = f.read().strip()
        except OSError as e:
            return 0, repr(e)
        c = http.client.HTTPConnection("127.0.0.1", self.api, timeout=limit)
        try:
            c.request(method, path, body and json.dumps(body), {"authorization": f"Bearer {token}", "content-type": "application/json"})
            r = c.getresponse()
            t = r.read().decode(errors="replace")
            return r.status, json.loads(t) if t.startswith("{") else t
        except (OSError, http.client.HTTPException) as e:
            return 0, repr(e)
        finally:
            c.close()

    def ready(self, voters):
        s, v = self.call("GET", "/v1/cluster", limit=3)
        return s == 200 and v["quorum"] and v["voters"] == voters

    def put(self, name, size=3000):
        """Whether it was confirmed. What was is kept, to be looked for afterwards."""
        value = f"{name} " + "x" * size
        s, _ = self.call("PUT", f"/v1/records/{name}", {"value": value, "expect": 0})
        if s == 200:
            self.said[name] = value
        return s == 200

    def confirm(self, name, count):
        for i in range(count):
            until(f"{name}-{i} is confirmed", lambda: self.put(f"{name}-{i}"), 90)

    def records(self):
        s, v = self.call("GET", "/v1/state")
        return {k: r["value"] for k, r in v["records"].items()} if s == 200 else None

    def log(self):
        text = ""
        for at, _, files in os.walk(self.own):
            for f in sorted(files):
                if ".log" in f:
                    with open(f"{at}/{f}", errors="replace") as h:
                        text += h.read()
        return text


def on_drive(name, number, slow=0):
    d = Drive(name, 256, slow)
    return d, Node(name, number, f"{d.at}/cluster")


def fails_a_while(d, n, voters, others=None):
    """The drive gives errors until the program has ended and started again, and then none."""
    d.turn("bad")
    ended = lambda: json.loads(run(f"{BIN}/oxhive", "status", "--listen", f"127.0.0.1:{n.status}", "--json"))["modules"][0]
    before = ended().get("restarts", 0)
    # Each in a page of its own, which nothing that comes later writes again: a small one goes along with the next.
    big = lambda who, name: who.put(f"{name}-{time.time_ns()}", 20000) and False
    until("the program ends because of the drive", lambda: big(n, "lost") or (others and big(others, "others")) or ended().get("restarts", 0) > before, 90)
    if not LOSES:
        check("the error is noted where the restart of the node clears it", any(f.startswith("cluster-drive-error-") for f in os.listdir(f"{n.own}/run")), os.listdir(f"{n.own}/run"))
    time.sleep(3)
    d.turn("good")
    say("       the drive is well again")
    until("the node is back", lambda: n.ready(voters), 120)
    if not LOSES:
        check("the note is taken away when the drive was read", not os.listdir(f"{n.own}/run"), os.listdir(f"{n.own}/run"))


def after_a_cut(at, n, said, voters, others=()):
    """What a node started on `at`, which is what the drive had, lacks of what was confirmed. The one that it was is off."""
    m = Node(f"{n.name}-cut-{len(nodes)}", 9, f"{at}/cluster")
    m.port = n.port
    try:
        for o in others:
            o.start()
        m.start()
        try:
            until("it is ready after the cut", lambda: m.ready(voters), 60)
            until("it has what was confirmed", lambda: said.items() <= (m.records() or {}).items(), 20)
        except SystemExit:
            pass
        there = m.records() if m.ready(voters) else None
        lost = [k for k, v in said.items() if (there or {}).get(k) != v]
        return lost, "it does not start\n" + m.log()[-900:] if there is None else lost[:5]
    finally:
        m.stop()
        for o in others:
            o.stop()
        forget(at)


def alone():
    d, n = on_drive("alone", 1)
    n.make()
    n.start()
    until("quorum", lambda: n.ready(1), 60)
    n.confirm("before", 20)
    n.stop()
    d.spoil(f"{n.data}/raft.redb")
    n.start()
    until("quorum", lambda: n.ready(1), 60)
    n.confirm("well", 5)
    fails_a_while(d, n, 1)
    # What it shows is as good as confirmed. What comes later writes most of it again, so this is the moment of the greatest danger.
    shown, cuts = n.records(), []
    cuts.append((d.cut(), {**n.said, **shown}))
    n.confirm("after", 20)
    cuts.append((d.cut(), {**shown, **n.said}))
    n.stop()
    lacks = []
    for when, (at, said) in zip(("at once", "after 20 more"), cuts):
        lost, why = after_a_cut(at, n, said, 1)
        lacks += lost
        if LOSES:
            say(f"       a node alone, cut {when}: {len(lost)} of {len(said)} are missing", why)
        else:
            check(f"a node alone, cut {when}: the {len(said)} that were confirmed or shown are there", not lost, why)
    if LOSES:
        check("the control: something that a node alone confirmed is missing after a cut", lacks)


def three():
    """With the first one off, what the third confirms with the second is only on those two, and the drive of the third is the one that fails."""
    d, c = on_drive("third", 4)
    a, b = Node("first", 2, f"{ROOT}/first"), Node("second", 3, f"{ROOT}/second")
    a.make()
    a.start()
    until("quorum", lambda: a.ready(1), 60)
    for i, n in ((2, b), (3, c)):
        n.make(a.invite())
        n.start()
        until(f"{i} vote", lambda: all(x.ready(i) for x in (a, n)), 60)
    a.confirm("before", 20)
    c.stop()
    d.spoil(f"{c.data}/raft.redb")
    c.start()
    until("three vote", lambda: c.ready(3), 60)
    a.stop()
    until("two are enough", lambda: b.ready(3) and c.ready(3), 60)
    b.confirm("two", 5)
    fails_a_while(d, c, 3, b)
    until("two are enough again", lambda: b.ready(3) and c.ready(3), 60)
    # What waited for the third one is confirmed as soon as it says that it has it.
    until("they show something", lambda: b.records() is not None, 30)
    said = {**a.said, **c.said, **b.said, **b.records()}
    at = d.cut()
    b.stop()
    c.stop()
    waited = sum(k.startswith(("others-", "lost-")) for k in said)
    say(f"       {waited} that were on their way when the drive failed were confirmed later")
    lost, why = after_a_cut(at, c, said, 3, [a])
    if LOSES:
        check("the control: something that two of three confirmed is missing after the cut", lost, why)
    else:
        check(f"three nodes, after the cut and without the second: the {len(said)} that were confirmed are there", not lost, why)


def held():
    """Something keeps in memory what the drive lacks. It starts when it lets go, or says that the node has to be restarted."""
    d, n = on_drive("held", 5)
    n.make()
    n.start()
    until("quorum", lambda: n.ready(1), 60)
    n.confirm("before", 10)
    n.stop()
    file = f"{n.data}/raft.redb"
    d.spoil(file)
    # Written and never kept, and the error is told to whoever wrote it.
    with open(file, "r+b") as f:
        size, was = os.fstat(f.fileno()).st_size, f.read()
        d.turn("bad")
        f.seek(BLOCK)
        f.write(bytes(BLOCK))
        f.flush()
        try:
            os.fsync(f.fileno())
            check("the drive gives the error", False)
        except OSError:
            pass
    d.turn("good")
    with open(file, "rb") as f:
        check("the memory shows what the drive does not have", f.read() != was)
        m = mmap.mmap(f.fileno(), 0, prot=mmap.PROT_READ)
        sum(m[i] for i in range(0, size, BLOCK))
        n.start()
        until("it says what has to be done", lambda: "Restarting this node cures it" in n.log(), 60)
        check("it does not start meanwhile", not n.ready(1))
        m.close()
    until("it starts when it is let go", lambda: n.ready(1), 90)
    check("with all that was confirmed", n.said.items() <= n.records().items())
    n.stop()


def damaged():
    n = Node("damaged", 6, f"{ROOT}/damaged")
    n.make()
    n.start()
    until("quorum", lambda: n.ready(1), 60)
    n.confirm("before", 10)
    time.sleep(2)
    file = f"{n.data}/raft.redb"
    read = lambda: open(file, "rb").read()
    first = read()
    n.confirm("last", 5)
    time.sleep(2)
    # Without closing it, as in a cut.
    last = read()
    n.stop()
    pieces = [last[:BLOCK]] + [first[i:i + BLOCK] or bytes(BLOCK) for i in range(BLOCK, len(last), BLOCK)]
    spoilt = b"".join(pieces)
    with open(file, "wb") as f:
        f.write(spoilt)
    n.start()
    until("it says that it is damaged", lambda: n.log().count("is damaged") >= 3, 60)
    check("it does not start, however many times", not n.ready(1))
    check("it says what to do and that the machines go on", all(t in n.log() for t in ("go on running", "join again")), n.log()[-900:])
    n.stop()
    with open(file, "rb") as f:
        check("nothing is started anew in its place", f.read()[BLOCK:] == spoilt[BLOCK:])


def slow():
    """A drive on which the check takes longer than what the supervisor waits for a program that says nothing."""
    d, n = on_drive("slow", 7, 1200)
    n.make()
    drop()
    alive, stop = [], threading.Event()

    def look():
        while not stop.is_set():
            alive.append((n.call("GET", "/healthz", limit=3)[0], n.call("GET", "/v1/cluster", limit=3)[0]))
            time.sleep(0.2)

    t = threading.Thread(target=look)
    t.start()
    n.start()
    try:
        until("it opens it", lambda: "checked in" in n.log(), 300)
    finally:
        stop.set()
        t.join()
    say("      ", next(l for l in n.log().splitlines() if "checked in" in l))
    check("meanwhile it says that it is alive, and that it is starting", (200, 503) in alive, alive[:20])
    check("nobody ends it for being slow", "healthz:" not in n.log(), n.log()[-900:])
    n.stop()


try:
    for f in (alone, three) if LOSES else (alone, three, held, damaged, slow):
        case(f)
finally:
    for n in nodes:
        try:
            n.stop()
        except (OSError, subprocess.TimeoutExpired) as e:
            say("a node did not end:", repr(e))
    if failures:
        for n in nodes:
            print(f"==== {n.name}\n{n.log()[-3000:]}")
    end()
