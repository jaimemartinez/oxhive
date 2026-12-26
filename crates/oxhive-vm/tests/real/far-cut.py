#!/usr/bin/env python3
"""Copies far away through a line that is cut in the middle, with Oxhive itself.

    python3 far-cut.py OXHIVE_VM IMAGE s3 URL BUCKET      the key and the secret in KEY and SECRET
    python3 far-cut.py OXHIVE_VM IMAGE oxhive OXHIVE_FAR  a key that only adds

IMAGE is a cloud image of Debian or Ubuntu (qcow2) with cloud-init. Between Oxhive and the place of the
second copy there is a line of our own, which refuses and breaks the connections, or keeps them open and
lets nothing through, while a backup is copied, read back and restored, and while a machine is copied to
the other site all the time. The server is killed in the middle too. Afterwards the machine is restored
from the copy and looked at inside. What a cut may never do is to call something damaged, or whole, that
is not. It needs the packages qemu-system-x86 and qemu-utils, and 12 GiB free. It prints ok or FAIL.
"""
import base64, importlib.util, json, os, re, signal, socket, struct, subprocess, sys, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "arm"))
import product
from product import say, until

spec = importlib.util.spec_from_file_location("live", os.path.join(HERE, "live-copy.py"))
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)
check, inside, ORIGINAL = live.check, live.inside, live.ORIGINAL
MIB = 1 << 20


class Line:
    """What there is between the two sides."""

    def __init__(self, target, rate=40 * MIB):
        self.target, self.rate, self.up, self.open_, self.passed, self.all = target, rate, True, threading.Event(), 0, set()
        self.open_.set()
        self.s = socket.create_server(("127.0.0.1", 0))
        self.port = self.s.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    @staticmethod
    def drop(c):
        """As when who was there is not any more: without saying goodbye."""
        try:
            c.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            c.close()
        except OSError:
            pass

    def accept(self):
        while True:
            c = self.s.accept()[0]
            if not self.up:
                self.drop(c)
                continue
            try:
                t = socket.create_connection(self.target, 10)
            except OSError:
                self.drop(c)
                continue
            for a, b in ((c, t), (t, c)):
                a.settimeout(1)
                self.all.add(a)
                threading.Thread(target=self.pump, args=(a, b), daemon=True).start()

    def pump(self, a, b):
        try:
            while True:
                try:
                    data = a.recv(1 << 16)
                except TimeoutError:
                    continue
                self.open_.wait()
                if not data:
                    b.shutdown(socket.SHUT_WR)
                    return
                at = 0
                while at < len(data):
                    try:
                        at += b.send(data[at:])
                    except TimeoutError:
                        pass
                self.passed += len(data)
                time.sleep(len(data) / self.rate)
        except OSError:
            self.drop(a), self.drop(b)

    def cut(self, seconds):
        self.up = False
        while self.all:
            self.drop(self.all.pop())
        time.sleep(seconds)
        self.up = True

    def mute(self, seconds):
        self.open_.clear()
        time.sleep(seconds)
        self.open_.set()


def meanwhile(line, faults, work):
    """`work` with a fault each time that so many MiB have passed. What it answers, and how many faults there were."""
    out, begun = [], line.passed

    def go():
        try:
            out.append(work())
        except BaseException as e:
            out.append(e)
    t = threading.Thread(target=go, daemon=True)
    t.start()
    made = 0
    for mib, fault in faults:
        while t.is_alive() and line.passed - begun < mib * MIB:
            time.sleep(0.02)
        if not t.is_alive():
            break
        fault()
        made += 1
    t.join(2400)
    assert out, "it never ended"
    if isinstance(out[0], BaseException):
        raise out[0]
    return out[0], made


def newest(n, point=False):
    return max((b for b in n.get("/backups")["items"] if b["vm"] == ORIGINAL and bool(b.get("point")) == point), key=lambda b: b["created"])


def there(n):
    return {b["id"]: b for b in n.get("/backups/copy")["items"]}


def state(n, b):
    return (next(x for x in n.get("/backups")["items"] if x["id"] == b["id"])["copy"] or {}).get("state")


def arrives(n, b):
    """Until it is there. How many times somebody had to ask for it again."""
    asked, end = 0, time.time() + 2400
    while time.time() < end:
        now = state(n, b)
        if now == "copied":
            return asked
        busy = (n.get("/backups")["repositories"]["copy"] or {}).get("running")
        if now == "failed" and not busy:
            why = next(x for x in n.get("/backups")["items"] if x["id"] == b["id"])["copy"].get("reason")
            say(f"  it was left for later: {why}")
            asked += 1
            n.do("POST", "/backups/copy")
        time.sleep(1)
    raise SystemExit("FAILED: the backup never arrived")


def fresh(o, name, mib):
    o.run(f"head -c {mib}M /dev/urandom > /root/{name} && cd /root && sha256sum {name} >> /root/all.sum && sync", 300)


def same_inside(n, id, what):
    n.must("POST", f"/vms/{id}/power/start")
    t = inside(n, id)
    said = t.run("sha256sum -c --quiet /root/all.sum && ! dmesg | grep -qiE 'I/O error|EXT4-fs error|corrupt' && echo WELL || echo WRONG", 900)
    check(said.endswith("WELL"), f"{what}: inside, each file is what it was {'' if said.endswith('WELL') else said}")
    n.must("POST", f"/vms/{id}/power/stop")
    n.off(id)
    n.must("DELETE", f"/vms/{id}")


def place(n, line, kind, rest):
    if kind == "s3":
        to = {"url": f"http://127.0.0.1:{line.port}", "bucket": rest[1], "folder": "node", "key": os.environ["KEY"], "secret": os.environ["SECRET"]}
    else:
        said = subprocess.run([rest[0], "--dir", f"{product.ROOT}/far", "add-key", "office", "--name", "127.0.0.1", "--port", str(line.port)], capture_output=True, text=True, check=True).stdout
        to = json.loads(base64.b64decode(re.search(r"oxhive-copies:(\S+)", said)[1]))
    code, body, _ = n.raw("PUT", "/api/backups/copy/place", to)
    assert code == 200, (code, body[:300])
    say(f"the place lets its key do this: {body.decode()}")
    code, body, _ = n.raw("POST", "/api/backups/key/copy", {})
    assert code == 200, (code, body[:300])
    n.must("PUT", "/backups/key/copy", {"recovery": json.loads(body)["recovery"]})
    until("the second place is ready", lambda: n.get("/backups")["repositories"]["copy"]["state"] == "ready", 120)


def killed(n):
    os.kill(n.server.pid, signal.SIGKILL)
    n.server.wait()
    time.sleep(3)
    n.start()


def trial(kind, rest):
    n, o, _, _ = live.original(1024, 64)
    fresh(o, "one", 64)
    if kind == "s3":
        host, port = re.fullmatch(r"http://([^:/]+):(\d+)", rest[0]).groups()
        target = (host, int(port))
    else:
        os.makedirs(f"{product.ROOT}/far")
        at = product.port()
        target = ("127.0.0.1", at)
    line = Line(target)
    if kind != "s3":
        subprocess.Popen([rest[0], "--dir", f"{product.ROOT}/far", "serve", "--listen", f"127.0.0.1:{at}", "--name", "127.0.0.1"], stdout=subprocess.DEVNULL, stderr=open(f"{product.ROOT}/far/server.log", "w"))
        until("the other server listens", lambda: socket.create_connection(target, 2).close() is None, 60)
    place(n, line, kind, rest)

    whole = []
    for name, faults in {
        "the connections broken and refused for 10 s, four times": [(m, lambda: line.cut(10)) for m in (20, 60, 120, 200)],
        "nothing passing for 45 s, twice": [(m, lambda: line.mute(45)) for m in (30, 150)],
        "the server killed twice, and the line cut": [(40, lambda: killed(n)), (120, lambda: line.cut(5)), (200, lambda: killed(n))],
    }.items():
        fresh(o, f"r{len(whole)}", 400)

        def copy():
            n.must("POST", f"/vms/{ORIGINAL}/backups")
            b = newest(n)
            return b, arrives(n, b)
        sent = line.passed
        (b, asked), made = meanwhile(line, faults, copy) if "killed" not in name else copy_with_kills(n, line, faults)
        say(f"  {(line.passed - sent) / MIB:.0f} MiB passed for {b['read'] / MIB:.0f} of the machine, and somebody had to ask again {asked} times")
        check(made == len(faults), f"copied with {name}")
        whole.append(b)
        far = there(n)
        check(len(far) == len(whole) and not any((x["verified"] or {}).get("damaged") for x in far.values()), f"there are {len(far)} copies there, and none is called damaged")

    # Reading them back. A line that is cut says nothing of what is there.
    last = max(there(n).values(), key=lambda b: b["created"])
    (ok, said), made = meanwhile(line, [(40, lambda: line.cut(10)), (120, lambda: line.mute(30)), (200, lambda: line.cut(10))], lambda: n.do("POST", f"/backups/copy/{last['id']}/verify"))
    now = there(n)[last["id"]]["verified"]
    check(made == 3 and (now is None or now["damaged"] == 0), f"verified while the line was cut {made} times: {'it ended well' if ok else said}, and it is not called damaged")
    line.cut(1)
    ok, said = n.do("POST", f"/backups/copy/{last['id']}/verify")
    now = there(n)[last["id"]]["verified"]
    check(ok and now and now["damaged"] == 0, f"and with the line whole, it is: {said or now}")

    (ok, said), made = meanwhile(line, [(40, lambda: line.cut(10)), (150, lambda: line.mute(30)), (250, lambda: line.cut(10))], lambda: n.do("POST", f"/backups/copy/{last['id']}/restore", {"id": 300, "new_address": True}))
    left = [v["id"] for v in n.get("/vms")]
    check(made == 3 and (300 in left) == ok, f"restored while the line was cut {made} times: {'done' if ok else said}, and {'it is' if 300 in left else 'nothing is left of it'}")
    if not ok:
        n.must("POST", f"/backups/copy/{last['id']}/restore", {"id": 300, "new_address": True})
    same_inside(n, 300, "restored from the copy far away")

    # A line that is down for long: everything else answers.
    down = threading.Thread(target=line.cut, args=(150,))
    down.start()
    slowest = 0
    while down.is_alive():
        began = time.time()
        n.get("/backups"), n.get("/vms")
        slowest = max(slowest, time.time() - began)
        seen = n.get("/backups")["repositories"]["copy"]
        time.sleep(1)
    check(slowest < 5 and seen["state"] != "ready", f"with the line down for 150 s the pages answered in {slowest:.1f} s at most, and it was said: {seen['state']}, {seen.get('message')}")
    until("it is seen to be back", lambda: n.get("/backups")["repositories"]["copy"]["state"] == "ready", 300)

    # All the time, with the line falling in the middle and for longer than was promised.
    o = inside(n, ORIGINAL)
    n.must("PUT", f"/vms/{ORIGINAL}/replica", {"max_lag_minutes": 2})
    now = lambda: n.get("/backups")["replicas"][str(ORIGINAL)]
    until("the first point arrived", lambda: now()["last"], 900)
    fresh(o, "p1", 300)
    begun, was = line.passed, now()["last"]["backup"]
    until("the next point is on its way", lambda: line.passed - begun > 60 * MIB, 600)
    line.cut(200)
    late = now()
    check(late["late"] and late["last"]["backup"] == was, f"down for 200 s in the middle of a point, it says that it is late ({late['lag']} s behind) and counts only on the last one that is whole")
    began = time.time()
    until("the copy is up to date again", lambda: (lambda r: r["last"]["backup"] != was and not r["late"])(now()), 1200)
    say(f"  up to date {time.time() - began:.0f} s after the line came back")
    line.mute(30)
    until("a point with everything arrived", lambda: now()["last"]["instant"] > time.time() - 100, 900)
    b = max((x for x in there(n).values() if x["point"]), key=lambda x: x["created"])
    n.must("DELETE", f"/vms/{ORIGINAL}/replica")
    n.must("POST", f"/backups/copy/{b['id']}/restore", {"id": 301, "new_address": True})
    same_inside(n, 301, "restored from the last point")
    check(live.whole(inside(n, ORIGINAL)), "the machine never noticed")


def copy_with_kills(n, line, faults):
    """The request dies with the server, so what is asked here does not wait for it."""
    n.must("POST", f"/vms/{ORIGINAL}/backups")
    b, begun, made = newest(n), line.passed, 0
    for mib, fault in faults:
        end = time.time() + 900
        while line.passed - begun < mib * MIB and state(n, b) != "copied" and time.time() < end:
            if state(n, b) == "failed":
                n.raw("POST", "/api/backups/copy")
            time.sleep(0.05)
        if state(n, b) == "copied":
            break
        fault()
        made += 1
    return (b, arrives(n, b)), made


if __name__ == "__main__":
    product.PROGRAM, live.IMAGE = map(os.path.abspath, sys.argv[1:3])
    kind, rest = sys.argv[3], sys.argv[4:]
    if kind not in ("s3", "oxhive") or len(rest) != (2 if kind == "s3" else 1):
        sys.exit(__doc__)
    if kind == "oxhive":
        rest = [os.path.abspath(rest[0])]
    try:
        trial(kind, rest)
    except BaseException as e:
        live.bad += 1
        say("FAIL", repr(e))
        for d, _, files in os.walk(product.ROOT):
            for f in files:
                if f in ("server.log", "qemu.log"):
                    lines = open(os.path.join(d, f), errors="replace").read().split("\n")
                    print(f"---- {d}/{f}\n" + "\n".join(x for x in lines if not re.search("password|secret", x, re.I))[-3000:])
    finally:
        # Only what this trial started: its folder is in the command of each one.
        for p in filter(str.isdigit, os.listdir("/proc")):
            try:
                if int(p) != os.getpid() and product.ROOT.encode() in open(f"/proc/{p}/cmdline", "rb").read():
                    os.kill(int(p), signal.SIGKILL)
            except OSError:
                pass
    say("FAIL" if live.bad else "ok  ", "all")
    sys.exit(live.bad > 0)
