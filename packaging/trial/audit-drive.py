#!/usr/bin/env python3
"""The audit log on a drive that fills up, that has bad sectors for a while, that dies, and that is read as a power cut would leave it.

    CI=true python3 packaging/trial/audit-drive.py target/debug/oxhive-vm [--expect-loss]

Only for a computer that is thrown away afterwards, with sudo without a password: it makes drives out of files, with ext4, and
changes them for others that give errors while they are written. It needs QEMU, e2fsprogs, dmsetup and eatmydata.

What the server confirmed is written down here, and looked for in a copy of the drive as it is at that moment, never in the
folder where it is mounted: there the system also shows what the drive never got. With --expect-loss the program is one that
did not know this, and something has to be missing.
"""
import http.client, json, os, re, secrets, shutil, subprocess, sys, tempfile, threading, time

if os.environ.get("CI") != "true":
    sys.exit("Only for a computer that is thrown away afterwards: it makes drives that fail")

BIN, LOSES = os.path.abspath(sys.argv[1]), "--expect-loss" in sys.argv
ROOT = tempfile.mkdtemp(prefix="oxhive-audit-drive-")
BEGAN, failures, drives, servers = time.time(), [], [], []
BLOCK = 4096
number = iter(range(1, 10**6))


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(what)


def run(*cmd, **more):
    r = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(cmd)}: {r.returncode}\n{r.stdout[-2000:]}")
    return r.stdout.strip()


def sudo(*cmd, **more):
    return run("sudo", "-n", *cmd, **more)


def until(what, f, limit=60, last=lambda: ""):
    began = time.time()
    while time.time() - began < limit:
        if f():
            return time.time() - began
        time.sleep(0.1)
    raise SystemExit(f"never: {what} {last()}".strip())


class Drive:
    """ext4 in a file, with a layer in between that can give errors. `bad` are the blocks that had nothing when it was made:
    the file system itself goes on, as with a drive that has some bad sectors. `dead` is all of it."""

    def __init__(self, name, mib):
        self.name, self.image, self.at = f"oxhive-trial-{name}", f"{ROOT}/{name}.img", f"{ROOT}/{name}/audit"
        with open(self.image, "wb") as f:
            f.truncate(mib << 20)
        run("mkfs.ext4", "-q", "-m", "0", "-b", str(BLOCK), "-E", f"lazy_itable_init=0,lazy_journal_init=0,root_owner={os.getuid()}:{os.getgid()}", self.image)
        free = [tuple(map(int, (r.split("-") * 2)[:2])) for l in re.findall(r"^  Free blocks: (.*)$", run("/usr/sbin/dumpe2fs", self.image), re.M) for r in l.split(", ") if r]
        blocks, per, at, table = (mib << 20) // BLOCK, BLOCK // 512, 0, []
        self.loop = sudo("losetup", "-f", "--show", self.image)
        drives.append(self)
        for first, last in sorted(free):
            if first > at:
                table.append(f"{at * per} {(first - at) * per} linear {self.loop} {at * per}")
            table.append(f"{first * per} {(last + 1 - first) * per} error")
            at = last + 1
        if at < blocks:
            table.append(f"{at * per} {(blocks - at) * per} linear {self.loop} {at * per}")
        self.tables = {"good": f"0 {blocks * per} linear {self.loop} 0", "bad": "\n".join(table), "dead": f"0 {blocks * per} error"}
        sudo("dmsetup", "create", self.name, input=self.tables["good"] + "\n")
        os.makedirs(self.at)
        # Without the drive nothing can be written in its place.
        sudo("chattr", "+i", self.at)
        self.mount()

    def mount(self):
        sudo("mount", f"/dev/mapper/{self.name}", self.at)

    def turn(self, how):
        """What was sent before gets where it was going, and nothing is written out because of this."""
        sudo("dmsetup", "load", self.name, input=self.tables[how] + "\n")
        sudo("dmsetup", "suspend", "--nolockfs", "--noflush", self.name)
        sudo("dmsetup", "resume", self.name)

    def cut(self):
        """What there would be after a power cut now, mounted by itself."""
        copy = f"{ROOT}/{time.time_ns()}"
        os.makedirs(f"{copy}/audit")
        sudo("dmsetup", "suspend", "--nolockfs", "--noflush", self.name)
        try:
            shutil.copyfile(self.image, f"{copy}/image")
        finally:
            sudo("dmsetup", "resume", self.name)
        sudo("mount", "-o", "loop", f"{copy}/image", f"{copy}/audit")
        return copy


def look(copy):
    """What is in the log of a copy: the changes confirmed one by one, the names of the machine, and what `audit verify` says."""
    r = subprocess.run([BIN, "--data", copy, "audit", "verify"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    seen = set()
    for f in sorted(os.listdir(f"{copy}/audit")):
        if f.endswith(".log"):
            with open(f"{copy}/audit/{f}", "rb") as x:
                for line in x.read().split(b"\n"):
                    try:
                        v = json.loads(line.split(b" ", 1)[1])
                    except (IndexError, ValueError):
                        continue
                    if v["kind"] == "intent":
                        seen |= {v["fields"].get("limits.machines"), v["fields"].get("name")}
    sudo("umount", f"{copy}/audit")
    shutil.rmtree(copy)
    return seen, r.returncode == 0, r.stdout.strip()


class Oxhive:
    def __init__(self, drive, port, *before):
        self.port, self.data, self.cookie = port, os.path.dirname(drive.at), ""
        secret = f"Trial-{secrets.token_hex(8)}"
        run(BIN, "--data", self.data, "passwd", input=secret + "\n")
        self.log = open(f"{ROOT}/{drive.name}.log", "w")
        self.p = subprocess.Popen([*before, BIN, "--data", self.data, "serve", "--listen", f"127.0.0.1:{port}", "--accel", "tcg", "--supervisor", "127.0.0.1:1"], stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)
        servers.append(self)
        until("the server answers", lambda: self.call("GET", "/login/company")[0] == 200)
        status, _, headers = self.call("POST", "/login", {"user": "admin", "password": secret})
        if status != 200:
            raise SystemExit(f"nobody can log in: {status}")
        self.cookie = headers["set-cookie"].split(";")[0]
        for vm, name in ((100, "quiet"), (101, "busy")):
            status, body, _ = self.call("POST", "/vms", {"id": vm, "settings": {"name": name, "cores": 1, "memory_mib": 64, "network": {"mode": "none"}}, "disks": []})
            if status >= 300:
                raise SystemExit(f"the machine was not made: {status} {body}")
            until("the machine is there", lambda: self.call("GET", f"/vms/{vm}")[0] == 200)
        self.settings = self.call("GET", "/vms/100")[1]["settings"]

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            c.request(method, f"/api{path}", None if body is None else json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": self.cookie})
            r = c.getresponse()
            t = r.read().decode(errors="replace")
            return r.status, json.loads(t) if t and r.status < 300 else t, {k.lower(): v for k, v in reversed(r.getheaders())}
        except (OSError, http.client.HTTPException) as e:
            return 0, repr(e), {}
        finally:
            c.close()

    def strict(self):
        """A change of what others may do, which takes a record on the drive. Its number, if it was confirmed."""
        n = next(number)
        status, body, _ = self.call("PUT", "/projects/lab", {"limits": {"machines": n, "cores": None, "memory_mib": None, "disk_gib": None}})
        return (n if status < 300 and status else None), status, body

    def loose(self):
        """Something that waits for no drive. Its name, if the answer does not warn that it was not recorded."""
        name = f"m-{next(number)}"
        status, body, headers = self.call("PUT", "/vms/100", {**self.settings, "name": name})
        if not 200 <= status < 300:
            raise SystemExit(f"the machine was not changed: {status} {body}")
        return None if "x-oxhive-not-recorded" in headers else name

    def state(self):
        """As the server sees it: a confined QEMU gets its files and sockets by number, and its options may not name the folder."""
        status, vm, _ = self.call("GET", "/vms/101")
        if status != 200:
            raise SystemExit(f"nobody says whether the machine runs: {status} {vm}")
        return vm["status"]

    def machine(self, said):
        """All that is known of it, for when it does not do what was asked."""
        task = self.call("GET", f"/tasks/{said['task']}")[:2] if isinstance(said, dict) and "task" in said else None
        try:
            with open(f"{self.data}/vms/101/qemu.log", errors="replace") as f:
                log = f.read()[-2000:]
        except OSError as e:
            log = repr(e)
        return f"\n  asked: {said}\n  task: {task}\n  machine: {self.call('GET', '/vms/101')[:2]}\n  its log: {log}"

    def starts(self):
        if self.state() == "running":
            return
        status, said, _ = self.call("POST", "/vms/101/power/start")
        if not 200 <= status < 300:
            raise SystemExit(f"the machine was not started: {status} {said}")
        until("the machine runs", lambda: self.state() == "running", last=lambda: self.machine(said))

    def stops(self, where):
        """With the log closed a machine can still be stopped, and the answer says that it was not recorded."""
        status, body, headers = self.call("POST", "/vms/101/power/stop")
        try:
            until("the machine stops", lambda: self.state() == "stopped", 30, lambda: self.machine(body))
            gone = True
        except SystemExit as e:
            gone = False
            say("      ", e)
        check(f"{where}: a machine can still be stopped, and it says that it was not recorded", 200 <= status < 300 and gone and "x-oxhive-not-recorded" in headers, f"{status} {body} {headers}")

    def refuses(self, where):
        """Refused with its reason, also to whoever insists."""
        until("something is refused", lambda: self.strict()[0] is None, 20)
        said = [self.strict() for _ in range(5)]
        check(f"{where}: what has to be recorded is refused, and it says why", all(s == 503 and "audit log" in b for _, s, b in said), said)

    def comes_back(self, where):
        """By itself, while somebody insists. What it confirms first."""
        got = []

        def again():
            got.append(self.strict()[0])
            return got[-1] is not None

        try:
            check(f"{where}: it goes on by itself, after {until('it goes on', again, 30):.1f} s", True)
        except SystemExit as e:
            check(f"{where}: it goes on by itself", False, e)
        return {n for n in got if n is not None}

    def end(self):
        if self.p.poll() is None:
            self.call("POST", "/vms/101/power/stop")
            self.p.terminate()
            self.p.wait(30)


class Many:
    """Eight that change things at once and write down what was confirmed to them."""

    def __init__(self, o):
        self.o, self.done, self.refused, self.stop = o, set(), 0, False
        self.all = [threading.Thread(target=self.work) for _ in range(8)]
        for t in self.all:
            t.start()

    def work(self):
        while not self.stop:
            n = self.o.strict()[0]
            if n is None:
                self.refused += 1
                time.sleep(0.02)
            else:
                self.done.add(n)

    def end(self):
        self.stop = True
        for t in self.all:
            t.join()


def compare(where, drive, confirmed, loses=False):
    """`loses`: something has to be missing."""
    seen, whole, said = look(drive.cut())
    missing = sorted(confirmed - seen, key=str)
    if loses:
        return bool(missing) or not whole, f"{len(missing)} of {len(confirmed)} are missing; {said}"
    check(f"{where}: the {len(confirmed)} that were confirmed are on the drive", confirmed and not missing, f"{len(missing)} are missing: {missing[:10]}")
    check(f"{where}: the chain is whole", whole, said)
    say("       it says:", said.replace("\n", "; "))


def system(drive):
    """What the system does with what a drive refuses, without Oxhive: the reason of all this."""
    path, lines = f"{drive.at}/plain", secrets.token_hex(8 * BLOCK).encode()
    with open(path, "wb", buffering=0) as f:
        f.write(b"-" * BLOCK)
        os.fsync(f.fileno())
        drive.turn("bad")
        f.write(lines)
        said = []
        for _ in range(2):
            try:
                os.fsync(f.fileno())
                said.append("good")
            except OSError as e:
                said.append(e.strerror)
        drive.turn("good")
        os.fsync(f.fileno())
    with open(path, "rb") as f:
        shows = f.read()[BLOCK:] == lines

    def on_the_drive():
        copy = drive.cut()
        with open(f"{copy}/audit/plain", "rb") as f:
            there = f.read()[BLOCK:] == lines
        sudo("umount", f"{copy}/audit")
        shutil.rmtree(copy)
        return there

    there, after = on_the_drive(), []
    # Written again with the drive well: in the same blocks, and once those that failed were given back.
    for give_back in (False, True):
        with open(path, "r+b", buffering=0) as f:
            if give_back:
                f.truncate(BLOCK)
            f.seek(BLOCK)
            f.write(lines)
            os.fsync(f.fileno())
        after.append(on_the_drive())
    os.remove(path)
    say("       the system: written again in the same blocks, and the wait said good. The drive has it:", after[0])
    check("the system: written again once the blocks were given back, the drive has it", after[1])
    check("the system: after an error the next wait says good, the file still shows it, and the drive does not have it", said[0] != "good" and said[1] == "good" and shows and not there, (said, shows, there))


def full():
    drive = Drive("full", 16)
    o = Oxhive(drive, 18180)
    o.starts()
    confirmed = {o.strict()[0] for _ in range(20)}
    with open(f"{drive.at}/filler", "wb", buffering=0) as f:
        try:
            while f.write(b"\0" * 512):
                pass
        except OSError as e:
            say("       the drive:", e.strerror)
    # What was left of the last block of the log may still take some.
    for _ in range(40):
        confirmed |= {n for n in [o.strict()[0]] if n}
    o.refuses("full")
    o.stops("full")
    time.sleep(5)
    o.refuses("full, a while later")
    os.remove(f"{drive.at}/filler")
    confirmed |= o.comes_back("full")
    confirmed |= {o.strict()[0] for _ in range(5)}
    check("full: afterwards it takes all", None not in confirmed)
    compare("full", drive, confirmed - {None})


def bad():
    drive = Drive("bad", 96)
    system(drive)
    o = Oxhive(drive, 18181)
    # First, what waits for no drive: it was answered without a warning, and the drive refuses it a moment later.
    confirmed, worst = set(), 0
    for turn in range(3):
        o.starts()
        confirmed |= {o.strict()[0]}
        drive.turn("bad")
        names, began = set(), time.time()
        while time.time() - began < 3 and None not in names:
            names.add(o.loose())
        names.discard(None)
        worst = max(worst, len(names))
        confirmed |= names
        if not LOSES:
            o.refuses(f"bad sectors, turn {turn + 1}")
            o.stops(f"bad sectors, turn {turn + 1}")
        time.sleep(4)
        drive.turn("good")
        confirmed |= o.comes_back(f"bad sectors, turn {turn + 1}")
    # Each one leaves some 800 bytes, and only what does not share a block with what comes later is lost.
    check("bad sectors: enough was written without waiting", worst >= 10, worst)
    if LOSES:
        lost, said = compare("", drive, confirmed, True)
        check("the program from before: something is missing", lost, said)
        say("       ", said.replace("\n", "; "))
        return
    compare("bad sectors", drive, confirmed)
    # Now with many who wait for the drive at the moment when it fails: the system tells the error to only one of them.
    many = Many(o)
    for _ in range(6):
        time.sleep(1.5)
        drive.turn("bad")
        time.sleep(0.5)
        drive.turn("good")
        time.sleep(4)
    many.end()
    say(f"       {len(many.done)} confirmed and {many.refused} refused, by eight at once")
    check("bad sectors, many at once: some were refused", many.refused > 0)
    compare("bad sectors, many at once", drive, confirmed | many.done)


def dead():
    drive = Drive("dead", 32)
    o = Oxhive(drive, 18182)
    o.starts()
    confirmed = {o.strict()[0] for _ in range(20)}
    drive.turn("dead")
    # The file system cannot write its own notes either, and the system closes it.
    open(f"{drive.at}/other", "w").close()
    said = subprocess.run(["sync", "-f", drive.at], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.strip()
    say("       the drive:", said)
    names = {o.loose() for _ in range(5)} - {None}
    o.refuses("dead")
    o.stops("dead")
    drive.turn("good")
    time.sleep(3)
    check("dead: with the drive well again but the file system closed, it is still refused", o.strict()[1] == 503)
    # The system closed it, and a person has to mount it again.
    until("it is let go", lambda: subprocess.run(["sudo", "-n", "umount", drive.at], stderr=subprocess.DEVNULL).returncode == 0, 20)
    time.sleep(3)
    check("not mounted: what has to be recorded is refused", o.strict()[1] == 503)
    drive.mount()
    confirmed |= names | o.comes_back("dead, once mounted")
    compare("dead", drive, confirmed)


def cuts(before, loses):
    drive = Drive("cut" + "-control" * loses, 96)
    o = Oxhive(drive, 18184 if loses else 18183, *before)
    many, lost = Many(o), []
    try:
        for i in range(5):
            time.sleep(1.3)
            confirmed = set(many.done)
            if loses:
                lost.append(compare("", drive, confirmed, True))
            else:
                compare(f"power cut {i + 1}", drive, confirmed)
    finally:
        many.end()
    if loses:
        check("the control: with a server that does not wait for the drive, something is missing", any(l for l, _ in lost), lost)
        say("       ", "; ".join(s.split(";")[0] for _, s in lost))


def case(f, *a):
    say(f"---- {f.__name__} ----")
    try:
        f(*a)
    except (SystemExit, Exception) as e:
        check(f"{f.__name__}, to the end", False, repr(e))


try:
    if LOSES:
        case(bad)
    else:
        case(full)
        case(bad)
        case(dead)
        case(cuts, [], False)
        case(cuts, ["eatmydata"], True)
finally:
    for o in servers:
        try:
            o.end()
        except Exception as e:
            say("a server did not end:", repr(e))
    if failures:
        print(subprocess.run("sudo -n dmesg | tail -40", shell=True, text=True, stdout=subprocess.PIPE).stdout)
        for o in servers:
            with open(o.log.name) as f:
                print(f"==== {o.log.name}\n{f.read()[-3000:]}")
    for d in drives:
        for cmd in (["umount", d.at], ["dmsetup", "remove", d.name], ["losetup", "-d", d.loop], ["chattr", "-i", d.at]):
            subprocess.run(["sudo", "-n", *cmd], stderr=subprocess.DEVNULL)
    shutil.rmtree(ROOT, ignore_errors=True)
sys.exit(f"FAILED: {'; '.join(failures)}" if failures else say("Everything good"))
