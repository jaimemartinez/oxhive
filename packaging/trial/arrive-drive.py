#!/usr/bin/env python3
"""A machine made from a backup whose disk arrives at a drive that gives errors for a while, read as a power cut would leave it.

    CI=true python3 packaging/trial/arrive-drive.py target/debug/oxhive-vm [--expect-loss]

It needs QEMU, e2fsprogs and dmsetup. With --expect-loss the program is one that did not hear the errors of the drive: it has to say
that the disk is whole when it is not, or this tries nothing.
"""
import http.client, json, os, re, secrets, subprocess, sys, time
from failing import ROOT, Drive, case, check, end, forget, run, say, until

BIN, LOSES = os.path.abspath(sys.argv[1]), "--expect-loss" in sys.argv
MIB = 800


class Oxhive:
    def __init__(self, port):
        self.port, self.data, self.cookie = port, f"{ROOT}/data", ""
        os.makedirs(self.data)
        secret = f"Trial-{secrets.token_hex(8)}"
        run(BIN, "--data", self.data, "passwd", input=secret + "\n")
        self.log = open(f"{ROOT}/oxhive.log", "w")
        self.p = subprocess.Popen([BIN, "--data", self.data, "serve", "--listen", f"127.0.0.1:{port}", "--accel", "tcg", "--backup-dir", f"{ROOT}/backups", "--supervisor", "127.0.0.1:1"], stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)
        until("the server answers", lambda: self.call("GET", "/login/company")[0] == 200)
        status, _, headers = self.call("POST", "/login", {"user": "admin", "password": secret})
        if status != 200:
            raise SystemExit(f"nobody can log in: {status}")
        self.cookie = headers["set-cookie"].split(";")[0]

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
        try:
            file = hasattr(body, "read")
            c.request(method, f"/api{path}", body if body is None or file else json.dumps(body), {"content-type": "application/octet-stream" if file else "application/json", "x-oxhive": "1", "cookie": self.cookie})
            r = c.getresponse()
            t = r.read().decode(errors="replace")
            return r.status, json.loads(t) if t and r.status < 300 else t, {k.lower(): v for k, v in r.getheaders()}
        except (OSError, http.client.HTTPException) as e:
            return 0, repr(e), {}
        finally:
            c.close()

    def do(self, method, path, body=None):
        """Until it is done, if it is a task."""
        status, said, _ = self.call(method, path, body)
        if not 200 <= status < 300:
            raise SystemExit(f"{method} {path}: {status} {said}")
        if status == 202:
            task = {}

            def over():
                task.update(self.call("GET", f"/tasks/{said['task']}")[1])
                return task["state"] != "running"

            until(f"{method} {path}", over, 300)
            if task["state"] != "ok":
                raise SystemExit(f"{method} {path}: {task}")
        return said

    def vm(self, id):
        return self.call("GET", f"/vms/{id}")[1]

    def prepare(self):
        """A machine with something in all of its disk, off, and its backup."""
        with open(f"{ROOT}/full.raw", "wb") as f:
            for _ in range(MIB):
                f.write(os.urandom(1 << 20))
        with open(f"{ROOT}/full.raw", "rb") as f:
            self.do("PUT", "/imports/full.raw", f)
        self.do("POST", "/imports/full.raw", {"id": 100, "name": "full", "memory_mib": 128, "cores": 1})
        self.do("POST", "/vms/100/backups", {})
        backups = json.dumps(self.do("GET", "/backups"))
        self.backup = re.search(r'"id": "([^"]*100-\d+-[^"]*)"', backups).group(1)


def stored(path):
    try:
        return os.stat(path).st_blocks * 512
    except OSError:
        return 0


def arrive(o, id, name, off, spoils):
    """Machine `id` from the backup, on a drive of its own. `off`: it is stopped at once, and the disk goes on arriving."""
    d = Drive(name, 6144)
    os.makedirs(f"{d.at}/place")
    o.do("POST", "/storage", {"name": name, "path": f"{d.at}/place"})
    run("sync")
    if spoils:
        # What is free now: so the drive fails for what arrives, and not for the file system. Nobody uses it yet.
        until("it can be unmounted", lambda: subprocess.run(["sudo", "-n", "umount", d.at], stderr=subprocess.DEVNULL).returncode == 0, 20)
        d.mount()
        d.spoil()
    began = time.time()
    o.do("POST", f"/backups/{o.backup}/run", {"id": id, "locations": [name]})
    disk = next(os.path.join(at, f) for at, _, files in os.walk(f"{d.at}/place") for f in files if f.endswith(".qcow2"))
    if off:
        o.do("POST", f"/vms/{id}/power/stop")
        until("the disk goes on arriving with the machine off", lambda: os.path.exists(f"{o.data}/vms/{id}/helper.pid"), 20)
    if spoils:
        before = stored(disk)
        until("the disk grows", lambda: stored(disk) > before + (20 << 20), 60)
        d.turn("bad")
        say(f"       the drive fails with {stored(disk) >> 20} MiB of {MIB} there")
    return d, disk, began


def ends(o, id, limit=240):
    """Whole, or never to be. What it says at the end."""
    last = {}

    def over():
        a = o.vm(id).get("arriving")
        last["a"] = a
        return a is None or a.get("spoiled")

    try:
        until("it arrives", over, limit)
    except SystemExit:
        check("it ends somehow", False, last)
    return last["a"]


def same(o, d, disk):
    """The disk as the drive has it, against the one that the backup was made of."""
    at = d.cut()
    try:
        there = disk.replace(d.at, at, 1)
        r = subprocess.run(["qemu-img", "compare", "-f", "qcow2", "-F", "qcow2", f"{o.data}/vms/100/disk-0.qcow2", there], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return r.returncode == 0, r.stdout.strip()[-300:]
    finally:
        forget(at)


def well(o):
    for id, off in ((101, True), (102, False)):
        d, disk, began = arrive(o, id, f"well-{id}", off, False)
        a = ends(o, id)
        say(f"       {time.time() - began:.1f} s")
        check(f"with a good drive, {'off' if off else 'running'}: it says that it is whole", a is None, a)
        check(f"with a good drive, {'off' if off else 'running'}: it is, on the drive", *same(o, d, disk))


def running(o):
    """QEMU writes past the memory of the system here, so that each piece that fails is told at once, and written again."""
    d, disk, _ = arrive(o, 103, "running", False, True)
    time.sleep(6)
    a = o.vm(103).get("arriving")
    check("running, with a bad drive: it is not whole", a is not None, a)
    d.turn("good")
    a = ends(o, 103)
    good, said = same(o, d, disk)
    check("running, with the drive well again: it is whole on the drive, or it is not said", good or (a or {}).get("spoiled"), (a, said))
    say("       it ended", "whole" if a is None else a)


def off(o):
    d, disk, _ = arrive(o, 104, "off", True, True)
    a = ends(o, 104)
    d.turn("good")
    good, said = same(o, d, disk)
    if LOSES:
        check("the control: it says that the disk is whole, and it is not", a is None and not good, (a, said))
        say("       ", said)
        return
    check("off, with a drive that failed: it is never whole, and it says why", a and a.get("spoiled") and "drive gave an error" in (a.get("trouble") or ""), a)
    check("and it was right: it is not the same", not good, said)
    time.sleep(8)
    a = o.vm(104).get("arriving")
    check("with the drive well again it is still not whole", a and a.get("spoiled"), a)
    status, said, _ = o.call("DELETE", f"/backups/{o.backup}")
    if status == 202:
        until("the answer", lambda: o.call("GET", f"/tasks/{said['task']}")[1]["state"] != "running")
        said = o.call("GET", f"/tasks/{said['task']}")[1]
    check("the backup cannot be deleted meanwhile", "in use by" in json.dumps(said) and "machine 104" in json.dumps(said), (status, said))
    o.do("POST", "/vms/104/power/start")
    check("it can be started: what it lacks comes from the backup", o.vm(104)["status"] == "running", o.vm(104))
    o.do("POST", "/vms/104/power/stop")
    a = ends(o, 104, 20)
    check("started and stopped, it is still not whole", a and a.get("spoiled"), a)


o = None
try:
    o = Oxhive(18190)
    o.prepare()
    if not LOSES:
        case(well, o)
        case(running, o)
    case(off, o)
except SystemExit as e:
    check("the trial, to the end", False, e)
finally:
    if o:
        for id in (101, 102, 103, 104):
            o.call("POST", f"/vms/{id}/power/stop")
        time.sleep(2)
        o.p.terminate()
        o.p.wait(60)
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-4000:])
    end()
