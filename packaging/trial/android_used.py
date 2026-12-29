#!/usr/bin/env python3
"""The Android of New machine, made and used with Oxhive itself on this node, as a person would.

    android_used.py --throwaway OXHIVE_VM SHAPE [APK...]     SHAPE is tablet, phone or computer, or `rest` for only suspending; pictures go to ./screens

A browser makes it in the page and uses it (android-page.mjs), and what is not seen there goes by the API: how many pictures arrive while a finger
moves, suspend, a snapshot, a backup, and off. What the machine shows is read from its picture. It runs as root in a Debian 13 of its own, with KVM:
qemu-system-x86 qemu-utils ovmf tesseract-ocr python3-pil chromium, and Node 22."""
import json, math, os, re, struct, subprocess, sys, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, f"{HERE}/../../crates/oxhive-vm/tests/real/arm")
import product
from PIL import Image, ImageOps
from product import say, until

VM, bad = 100, []


def check(good, what, *more):
    say("ok    " if good else "FAILED", what, *([] if good else more))
    if not good:
        bad.append(what)
    return good


class Look(product.Text):
    """Somebody who looks at the screen, and says at once that each picture is drawn: what the way from the machine can give, without a browser."""
    PATH = "console"

    def __init__(self, node, vm):
        self.pictures, self.sounds, self.said, self.up = [], [], {}, True
        self.lock = threading.Lock()
        super().__init__(node, vm)
        threading.Thread(target=self.listen, daemon=True).start()

    def frame(self, kind, data):
        with self.lock:
            super().frame(kind, data)

    def over(self):
        self.up = False
        raise EOFError

    def need(self, n):
        while len(self.raw) < n:
            self.raw += self.s.recv(1 << 20) or self.over()

    def listen(self):
        self.s.settimeout(None)
        self.raw = bytearray(self.raw)
        try:
            while True:
                self.need(2)
                size, at = self.raw[1] & 127, 2
                if size > 125:
                    at = 4 if size == 126 else 10
                    self.need(at)
                    size = int.from_bytes(self.raw[2:at], "big")
                self.need(at + size)
                kind, data = self.raw[0] & 15, bytes(self.raw[at:at + size])
                del self.raw[:at + size]
                if kind == 2 and data[0] == 1:
                    self.pictures.append((time.monotonic(), size))
                    self.frame(2, b"\4" + data[1:5])
                elif kind == 2 and data[0] == 7:
                    self.sounds.append((time.monotonic(), len(set(data[1:]))))
                elif kind == 1:
                    d = json.loads(data)
                    self.said[d.get("t")] = d
                elif kind == 9:
                    self.frame(10, data)
                elif kind == 8:
                    self.over()
        except (EOFError, OSError):
            self.up = False

    def tell(self, **what):
        self.frame(1, json.dumps(what).encode())

    def fingers(self, *at):
        self.frame(2, bytes([7, len(at)]) + b"".join(struct.pack("<BHH", n, int(x * 65535), int(y * 65535)) for n, (x, y) in enumerate(at)))

    def tap(self, x, y):
        self.fingers((x, y))
        time.sleep(0.06)
        self.fingers()

    def swipe(self, a, b, seconds=0.25):
        steps = max(2, int(seconds * 60))
        for i in range(steps + 1):
            self.fingers((a[0] + (b[0] - a[0]) * i / steps, a[1] + (b[1] - a[1]) * i / steps))
            time.sleep(seconds / steps)
        self.fingers()


def used(pid):
    f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")


class Android:
    def __init__(self, node, vm, shape):
        self.n, self.vm, self.shape, self.look, self.count = node, vm, shape, None, 0

    def there(self, limit=300):
        """Its hands answer, which is once it has started whole."""
        def ask():
            if not self.look or not self.look.up:
                self.look = Look(self.n, self.vm)
                time.sleep(1)
            return isinstance(self.look.said.get("state", {}).get("turned"), int)
        try:
            until("the hands of the Android answer", ask, limit)
        except SystemExit:
            self.picture("no-hands")
            say("what its screen says:", self.look and self.look.said, f"{len(self.look.pictures) if self.look else 0} pictures")
            raise

    def picture(self, name):
        self.count += 1
        f = f"screens/{self.shape}-{self.count:02}-{name}.png"
        self.n.picture(self.vm, f)
        return f

    def words(self, name="read"):
        """What is read on its screen, and where: from 0 to 1 on each side."""
        f = self.picture(name)
        i = Image.open(f).convert("L")
        w, h = i.size
        i = i.resize((w * 2, h * 2))
        # Light letters on something dark are not read well.
        if sum(i.resize((32, 32)).getdata()) / 1024 < 128:
            i = ImageOps.invert(i)
        i.save("/tmp/read.png")
        out = subprocess.run(["tesseract", "/tmp/read.png", "-", "--psm", "11", "tsv"], capture_output=True, text=True).stdout
        rows = [r.split("\t") for r in out.split("\n")[1:]]
        return [(r[11], (int(r[6]) + int(r[8]) / 2) / 2 / w, (int(r[7]) + int(r[9]) / 2) / 2 / h) for r in rows if len(r) > 11 and r[11].strip()]

    def reads(self, pattern, limit=20, name="read"):
        end = time.time() + limit
        while True:
            w = self.words(name)
            hit = [x for x in w if re.search(pattern, x[0])]
            if hit or time.time() > end:
                self.last = " ".join(x[0] for x in w)
                return hit[0] if hit else None
            time.sleep(1)

    def press(self, pattern, limit=20):
        hit = self.reads(pattern, limit)
        if not check(hit, f"{pattern} is there to be touched", self.last[:400]):
            return False
        self.look.tap(hit[1], hit[2])
        time.sleep(2)
        return True

    def top(self):
        """Its settings open where somebody left them."""
        self.reads("^(Notifications|Notificaciones|Security|System)$", 20)
        time.sleep(3)
        for _ in range(4):
            self.look.swipe((0.15, 0.3), (0.15, 0.85), 0.2)
            time.sleep(0.6)
        time.sleep(1)

    def button(self, name):
        self.look.tell(t="button", name=name)
        time.sleep(2)

    def drawer(self):
        for _ in range(4):
            self.button("home")
            self.look.swipe((0.5, 0.78), (0.5, 0.2), 0.2)
            time.sleep(2)
            if self.reads("^(Search|Buscar)$", 1, "drawer"):
                return

    def has(self, app):
        """Whether an application is among its own."""
        self.drawer()
        hit = self.reads(app, 6, "drawer")
        for _ in range(3):
            if hit:
                break
            self.look.swipe((0.5, 0.8), (0.5, 0.3), 0.3)
            time.sleep(1.5)
            hit = self.reads(app, 3, "drawer")
        return hit

    def moving(self, name, x, a, b, seconds=8, every=1.2):
        """How many pictures arrive while a finger goes up and down without stopping."""
        qemu, server = self.pid(), self.n.server.pid
        before, t = (used(qemu), used(server)), time.monotonic()
        while (now := time.monotonic() - t) < seconds:
            self.look.fingers((x, a + (b - a) * (0.5 - 0.5 * math.cos(now * 2 * math.pi / every))))
            time.sleep(1 / 60)
        self.look.fingers()
        took = time.monotonic() - t
        after = (used(qemu), used(server))
        got = [p for p in self.look.pictures if t + 0.5 < p[0] < t + seconds]
        gaps = sorted(b[0] - a[0] for a, b in zip(got, got[1:])) or [0]
        fps = len(got) / (seconds - 0.5)
        say(f"FPS {self.shape} {name}: {fps:.1f} pictures per second, the worst wait of 95 in 100 {gaps[int(len(gaps) * 0.95)] * 1000:.0f} ms, {sum(p[1] for p in got) / (seconds - 0.5) / 1000:.0f} kB/s, "
            f"processors: machine {(after[0] - before[0]) / took:.2f}, Oxhive {(after[1] - before[1]) / took:.2f}")
        self.picture(f"after-{name.replace(' ', '-')}")
        return fps

    def pid(self):
        for p in filter(str.isdigit, os.listdir("/proc")):
            try:
                c = open(f"/proc/{p}/cmdline", "rb").read()
                if c.startswith((b"qemu-system", b"/usr/bin/qemu-system")) and self.n.dir.encode() in c and b"-device" in c:
                    return int(p)
            except OSError:
                pass
        raise SystemExit("there is no QEMU")

    def page(self, part, **env):
        # A browser that hangs does not hold up the rest.
        r = None
        try:
            r = subprocess.run(["node", f"{HERE}/android-page.mjs", part], env={**os.environ, "URL": f"http://127.0.0.1:{self.n.port}/", "PASSWORD": self.n.password, "SHAPE": self.shape, "VM": str(self.vm), "SHOTS": "screens", **env}, timeout=600)
        except subprocess.TimeoutExpired:
            subprocess.run(["pkill", "-f", "oxhive-page-"])
        return check(r and r.returncode == 0, f"in the page: {part}")


def part(name, what):
    """What fails in one does not leave the others without being tried."""
    say(f"== {name}")
    try:
        what()
    except (Exception, SystemExit) as e:
        check(False, name, f"{type(e).__name__}: {e}"[:600])


def main(shape, apks):
    os.makedirs("screens", exist_ok=True)
    n = product.Node("one")
    a = Android(n, VM, shape)
    spanish = shape == "phone"
    wide = shape != "phone"
    settings, apps_first = (r"^Ajustes$", "es-ES") if spanish else (r"^Settings$", "en-US")
    t = time.monotonic()
    # The tablet has the translator too.
    if not a.page("create", LANGUAGE=apps_first, **({"ARM": "1"} if shape == "tablet" else {})):
        return
    a.vm = VM
    until("it runs", lambda: n.get(f"/vms/{a.vm}")["status"] == "running", 900)
    say(f"made, with its image downloaded, in {time.monotonic() - t:.0f} s")
    t = time.monotonic()
    a.there()
    say(f"its hands answer {time.monotonic() - t:.0f} s after its first start")
    time.sleep(8)
    a.picture("home")
    vm = n.get(f"/vms/{a.vm}")
    say(json.dumps({k: vm["settings"].get(k) for k in ("cores", "memory_mib", "system", "firmware", "secure_boot", "screen", "networks")}))

    def fast():
        check(a.has(settings), "its applications come with a finger, in the language that was asked")
        x = 0.5
        fps = [a.moving("the applications", x, 0.75, 0.3)]
        a.drawer()
        if a.press(settings):
            # A finger that comes down before all of it is there is not heard until it leaves.
            a.reads("^(Notifications|Notificaciones)$", 20)
            time.sleep(3)
            at = 0.15 if wide else 0.5
            a.look.swipe((at, 0.8), (at, 0.4), 0.3)
            time.sleep(2)
            fps.append(a.moving("a list", at, 0.85, 0.25))
            fps.append(a.moving("a list, slowly", at, 0.8, 0.3, every=4))
        a.button("home")
        t0 = time.monotonic()
        for _ in range(8):
            a.look.swipe((0.5, 0.78), (0.5, 0.2), 0.18)
            time.sleep(0.45)
            a.look.swipe((0.5, 0.2), (0.5, 0.9), 0.18)
            time.sleep(0.45)
        got = [p for p in a.look.pictures if p[0] > t0]
        say(f"FPS {shape} opening and closing the applications, with its rests: {len(got) / (time.monotonic() - t0):.1f}")
        say(f"RESULT {shape}: at least {min(fps):.1f} pictures per second while something moves")
    part("how many pictures arrive", fast)

    def browser(name, **env):
        # It needs the hands for itself.
        a.look.s.shutdown(2)  # closing alone leaves it open for the thread that reads from it
        time.sleep(1)
        a.page(name, LANGUAGE=apps_first, **env)
        a.there(60)
    films = [p for p in apks if not p.endswith(".apk")]
    if shape != "computer":
        browser("use", APKS=json.dumps([p for p in apks if p.endswith(".apk")]))
    app = r"^Notes$"

    def computer():
        a.button("home")
        browser("computer", APKS=json.dumps(apks if shape == "computer" else films))
    if wide:
        part("from a computer", computer)

    def rates():
        a.drawer()
        browser("measure", WHAT="the applications", WAY="applications")
        if a.has(settings) and a.press(settings):
            a.reads("^(Notifications|Notificaciones)$", 20)
            browser("wheel")
            browser("measure", WHAT="a list with the wheel", WAY="wheel")
            browser("measure", WHAT="a list with the mouse", WAY="drag")
        if a.has("^(Clock|Reloj)$") and a.press("^(Clock|Reloj)$"):
            if a.press("(?i)^(stopwatch|cron[oó]metro)$"):
                # Its button to begin is a sign, in the middle or beside the time.
                a.picture("stopwatch")
                for at in ((0.952, 0.474), (0.952, 0.55)) if wide else ((0.5, 0.706), (0.5, 0.75)):
                    a.look.tap(*at)
                    time.sleep(1.5)
                    n0 = len(a.look.pictures)
                    time.sleep(1)
                    if len(a.look.pictures) - n0 > 5:
                        break
                a.picture("stopwatch-goes")
                browser("measure", WHAT="an animation", WAY="still")
        a.button("home")
    part("what a browser draws", rates)

    def film():
        if a.has("^(Files|Archivos)$") and a.press("^(Files|Archivos)$") and a.press("^Download$") and a.press(r"(?i)^film"):
            for _ in range(3):
                if a.reads("(?i)^(just|once|solo|gallery|galer[ií]a)$", 3):
                    a.press("(?i)^(gallery|galer[ií]a|once|just|solo)$", 2)
            a.picture("film")
            # Who has just touched something waits for no limit of ours: a key that does nothing tells what the limit takes away.
            for how, hurried in (("a film, as it is", False), ("a film, without our limit of bytes", True)):
                time.sleep(2)
                server, t0, was, n0 = a.n.server.pid, time.monotonic(), used(a.n.server.pid), len(a.look.pictures)
                keys = threading.Event()

                def hurry():
                    while not keys.wait(0.5):
                        a.look.frame(2, bytes([1, 0x2a, 1]))
                        a.look.frame(2, bytes([1, 0x2a, 0]))
                hurried and threading.Thread(target=hurry, daemon=True).start()
                threads = busy(a.pid(), 6)
                keys.set()
                got, took = a.look.pictures[n0:], time.monotonic() - t0
                say(f"FPS {shape} {how}: {len(got) / took:.1f} at the way out, {sum(p[1] for p in got) / max(1, len(got)) / 1000:.0f} kB each, {sum(p[1] for p in got) / took / 1e6:.2f} MB/s, "
                    f"Oxhive {(used(server) - was) / took:.2f} processors, {(used(server) - was) / max(1, len(got)) * 1000:.0f} ms each. QEMU by threads: {threads}")
            browser("measure", WHAT="a film", WAY="still")
        a.button("home")
    if films:
        part("a film", film)

    def network():
        if a.has(r"^(Browser|Navegador|Jelly)$"):
            a.press(r"^(Browser|Navegador|Jelly)$")
            time.sleep(4)
            a.look.tap(0.4, 0.07)
            time.sleep(2)
            a.look.tell(t="write", text="http://example.com")
            time.sleep(1)
            a.look.frame(2, bytes([1, 0x1c, 1]))
            a.look.frame(2, bytes([1, 0x1c, 0]))
            time.sleep(4)
            # What it proposes and the keyboard are over the page.
            a.button("back")
            check(a.reads("(?i)domain|dominio", 25, "network"), "it opens a page of the Internet", a.last[:300])
    part("its network and a text", network)

    if shape != "tablet":
        off(a)
        return

    def arm():
        if check(a.has("^(Square|Chess)$"), "it is there", a.last[:300]) and a.press("^(Square|Chess)$"):
            t = time.monotonic()
            check(a.reads("(?i)^(computer|puzzles?|clock)$", 30, "arm"), "it opens and draws itself", a.last[:300])
            say(f"it is read {time.monotonic() - t:.0f} s later")
            a.moving("an application of ARM", 0.5, 0.7, 0.4, 4)
        a.button("home")
    part("an application that only has code for ARM", arm)

    def sound():
        a.look.tell(t="sound", on=True)
        if a.has(settings) and a.press(settings) and (a.top() or a.press("^Sound$")):
            for _ in range(6):
                if a.reads("^notification$", 2):
                    break
                # Slowly, so that the list stops with the finger: thrown, it went past it.
                a.look.swipe((0.7, 0.75), (0.7, 0.5), 1.5)
                time.sleep(2)
            if a.press("^notification$"):
                time.sleep(2)
                a.picture("sounds")
                for y in (0.4, 0.5, 0.6):
                    a.look.tap(0.5, y)
                    time.sleep(2.5)
                check(sum(s[1] > 16 for s in a.look.sounds) > 5, "it is heard", len(a.look.sounds))
                a.picture("sounds-touched")
        a.look.tell(t="sound", on=False)
        a.button("home")
    part("sound", sound)

    def suspended():
        check(a.has(app), "the application that the page installed is there")
        n.must("POST", f"/vms/{a.vm}/power/suspend")
        check(n.get(f"/vms/{a.vm}").get("suspended"), "it is suspended")
        time.sleep(20)
        t = time.monotonic()
        n.must("POST", f"/vms/{a.vm}/power/start")
        try:
            a.there(60)
        except SystemExit:
            for i in range(3):
                c = used(a.pid())
                time.sleep(25)
                say(f"after it: {(used(a.pid()) - c) / 25:.2f} processors")
                a.picture("frozen")
            # What comes after is tried with it started again.
            n.do("POST", f"/vms/{a.vm}/power/stop")
            until("it stops", lambda: n.get(f"/vms/{a.vm}")["status"] == "stopped", 60)
            n.must("POST", f"/vms/{a.vm}/power/start")
            a.there()
            raise
        say(f"back in {time.monotonic() - t:.1f} s")
        check(a.reads(app, 10, "resumed"), "it is where it was", a.last[:300])
        a.button("home")
        check(a.has(settings), "it obeys after it")
    part("suspended", suspended)

    def kept():
        n.must("POST", f"/vms/{a.vm}/snapshots", {"name": "with"})
        if a.has(app):
            hit = a.reads(app, 5)
            # Held, its application offers to be removed.
            a.look.fingers((hit[1], hit[2] - 0.05))
            time.sleep(1.5)
            a.look.fingers()
            time.sleep(1)
            a.picture("held")
        a.look.tell(t="turn", to=0)
        ok, said = n.do("POST", f"/vms/{a.vm}/backups")
        check(ok, "a backup while it runs", said)
        off(a)
        n.must("POST", f"/vms/{a.vm}/snapshots/with/rollback")
        n.must("POST", f"/vms/{a.vm}/power/start")
        a.there()
        time.sleep(8)
        check(a.has(app), "it starts after going back to the snapshot, with what it had")
        off(a)
        b = n.get("/backups")["items"][0]
        say("backup", {k: b.get(k) for k in ("size", "stored", "at_rest")})
        n.must("POST", f"/backups/{b['id']}/restore", {"id": 120})
        other = Android(n, 120, shape + "-restored")
        n.must("POST", "/vms/120/power/start")
        other.there()
        time.sleep(8)
        check(other.has(app), "the one made from the backup starts, with what it had")
        off(other)
    part("a snapshot and a backup", kept)


def busy(pid, seconds=5):
    """The threads of a QEMU that do something, and how much."""
    def all_():
        out = {}
        for t in os.listdir(f"/proc/{pid}/task"):
            f = open(f"/proc/{pid}/task/{t}/stat").read()
            r = f.rsplit(")", 1)[1].split()
            out[t] = (f.split("(", 1)[1].rsplit(")", 1)[0], int(r[11]) + int(r[12]))
        return out
    a = all_()
    time.sleep(seconds)
    return ", ".join(f"{n} {(v - a[t][1]) / 100 / seconds:.2f}" for t, (n, v) in all_().items() if t in a and v > a[t][1]) or "nothing"


def rest():
    """Suspended and back many times, each one after something else was done with it."""
    os.makedirs("screens", exist_ok=True)
    n = product.Node("one")
    a = Android(n, VM, "tablet")
    settings = {"name": "rest", "cores": 4, "memory_mib": 4096, "networks": [{"mode": "user"}]}
    n.must("POST", "/vms", {"settings": settings, "disks": [{"size_gib": 16}], "android": {"shape": "tablet", "arm": True}})
    until("it is made", lambda: n.get(f"/vms/{VM}").get("disks") and n.do("POST", f"/vms/{VM}/power/start")[0], 900)
    a.there()
    time.sleep(8)

    def nothing():
        pass

    def used_():
        a.has("^Settings$") and a.press("^Settings$")
        a.top()
        a.moving("a list", 0.15, 0.85, 0.25)
        a.button("home")

    def heard():
        a.look.tell(t="sound", on=True)
        a.has("^Settings$") and a.press("^Settings$") and (a.top() or a.press("^Sound$"))
        for _ in range(3):
            a.look.tap(0.75, 0.3)
            time.sleep(1)
            a.look.swipe((0.7, 0.8), (0.7, 0.4), 0.3)
        a.button("home")

    def long():
        time.sleep(150)
    for name, before in {"just started": nothing, "after it is used": used_, "with its sound": heard, "after a while alone": long, "once more": nothing}.items():
        say(f"== rest, {name}")
        before()
        t = time.monotonic()
        n.must("POST", f"/vms/{VM}/power/suspend")
        say(f"suspended in {time.monotonic() - t:.1f} s")
        time.sleep(5)
        t = time.monotonic()
        n.must("POST", f"/vms/{VM}/power/start")
        try:
            a.there(60)
            check(True, f"RESULT rest, {name}: back in {time.monotonic() - t:.1f} s")
            a.drawer()
            check(a.reads("^Settings$", 10), "it obeys after it", a.last[:300])
            a.button("home")
            continue
        except SystemExit:
            check(False, f"RESULT rest, {name}: it does not answer")
        say("threads of Oxhive's", busy(a.pid()))
        a.picture("frozen")
        n.do("POST", f"/vms/{VM}/power/stop")
        until("it stops", lambda: n.get(f"/vms/{VM}")["status"] == "stopped", 60)
        n.must("POST", f"/vms/{VM}/power/start")
        a.there()
        time.sleep(8)
    off(a)


def off(a):
    t = time.monotonic()
    ok, said = a.n.do("POST", f"/vms/{a.vm}/power/shutdown")
    a.n.off(a.vm)
    check(ok, f"it is off {time.monotonic() - t:.0f} s after it is asked", said)


if __name__ == "__main__":
    assert sys.argv[1] == "--throwaway", __doc__
    product.PROGRAM = os.path.abspath(sys.argv[2])
    good = False
    try:
        rest() if sys.argv[3] == "rest" else main(sys.argv[3], [os.path.abspath(p) for p in sys.argv[4:]])
        good = not bad
        say("ALL WELL" if good else f"FAILED: {bad}")
    finally:
        product.end(good)
    sys.exit(not good)
