#!/usr/bin/env python3
"""Backups with pieces that the drive changed, repaired by pressing in the page: from the disks of the machine, off and running, and from the
second copy when the machine does not have it any more, in a folder and in another server. What comes back has to be the same file as before,
and the disk restored from it too. The change is also made only in the drive, with the good one still in the memory of the system, and by a
drive that spoils all the large things that are written to it, and then what was put back is not good either.

    CI=true python3 packaging/trial/repaired.py target/debug [FOLDER FOR THE PICTURES]

It needs oxhive-vm and oxhive-far in that folder, Chrome with chromedriver, qemu-system-x86, qemu-utils, e2fsprogs, dmsetup and the modules
dm_mod and dm_flakey. Each piece is spoiled by changing one bit of it.
"""
import base64, hashlib, json, os, re, shutil, subprocess, sys, traceback
from browser import Browser
from failing import BLOCK, ROOT, Drive, check, end, failures, run, say, sudo, until
from server import Oxhive

BIN, SHOTS = os.path.abspath(sys.argv[1]), sys.argv[2] if len(sys.argv) > 2 else ROOT
FIRST, SECOND, PORT = f"{ROOT}/backups", f"{ROOT}/second", 8194


def pieces(at):
    """Those of data, which do not compress: a list of pieces is much smaller."""
    all = [os.path.join(d, f) for d, _, files in os.walk(f"{at}/chunks") for f in files]
    return sorted(p for p in all if os.path.getsize(p) > 1 << 19)


def sums(files):
    return {f: hashlib.sha256(open(f, "rb").read()).hexdigest() if os.path.exists(f) else None for f in files}


def spoil(files):
    for f in files:
        with open(f, "r+b") as x:
            x.seek(5000)
            b = x.read(1)[0]
            x.seek(5000)
            x.write(bytes([b ^ 1]))


def spoil_in(drive, f):
    """Only in the drive: this system goes on remembering the good one."""
    run("sync", f)
    before = sums([f])
    first = re.search(r"^ *0: +0\.\. +\d+: +(\d+)\.\.", run("/usr/sbin/filefrag", "-v", f"-b{BLOCK}", f), re.M)
    with open(drive.image, "r+b") as x, open(f, "rb") as y:
        at = int(first.group(1)) * BLOCK
        x.seek(at)
        there = x.read(BLOCK)
        if there != y.read(BLOCK):
            raise SystemExit(f"{f} is not at {at} of its drive")
        x.seek(at + 1000)
        x.write(bytes([there[1000] ^ 1]))
        x.flush()
        os.fsync(x.fileno())
    check("whoever only reads the file sees nothing wrong", sums([f]) == before)


def drive(name):
    """One of its own, with the room that Oxhive leaves free."""
    d = Drive(name, 2048)
    sudo("rmdir", f"{d.at}/lost+found")
    return d


def last(o, action):
    return max((t for t in o.call("GET", "/tasks")[1] if t["action"] == action), key=lambda t: t["id"], default={"id": 0, "state": None})


def presses(b, o, action, press):
    """What it says when it ends."""
    before = last(o, action)["id"]
    press()
    b.until(f"{action}", lambda: (t := last(o, action))["id"] > before and t["state"] != "running", 180)
    t = last(o, action)
    say(f"{t['state']}: {t.get('message')}")
    return t["state"], t.get("message") or ""


def state(o, id, place="/backups"):
    b = next(b for b in o.do("GET", place)["items"] if b["id"] == id)
    return None if not b["verified"] else b["verified"]["damaged"]


class Far:
    """The other server."""

    def __init__(self, dir):
        code = run(f"{BIN}/oxhive-far", "--dir", dir, "add-key", "shop", "--name", "localhost", "--port", str(PORT)).split("oxhive-copies:")[1]
        self.place = json.loads(base64.b64decode(code))
        self.p = subprocess.Popen([f"{BIN}/oxhive-far", "--dir", dir, "serve", "--listen", f"127.0.0.1:{PORT}"], stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/far.log", "a"), stderr=subprocess.STDOUT)

    def stop(self):
        self.p.terminate()
        self.p.wait(30)


def copied(o, id):
    """Creates the second repository, and gives the name of the copy there."""
    o.do("PUT", "/backups/key/copy", {"recovery": o.do("POST", "/backups/key/copy", {})["recovery"]})
    # It may be doing it by itself already.
    o.call("POST", "/backups/copy")
    until("the copy arrives", lambda: (next(x for x in o.do("GET", "/backups")["items"] if x["id"] == id).get("copy") or {}).get("state") == "copied", 120)
    return o.do("GET", "/backups/copy")["items"][0]["id"]


running = []
try:
    os.makedirs(SHOTS, exist_ok=True)
    key = f"{ROOT}/second.key"
    with open(os.open(key, os.O_WRONLY | os.O_CREAT, 0o600), "w") as f:
        f.write("a passphrase only for this trial\n")
    under = drive("backups")
    o = Oxhive(f"{BIN}/oxhive-vm", 8943, more=("--backup-copy-dir", SECOND, "--backup-copy-key-file", key))
    running.append(o)
    o.prepare(24)
    id, disk, verify = o.backup, f"{o.data}/vms/100/disk-0.qcow2", f"verify backup {o.backup}"
    all = pieces(FIRST)
    good = sums(all)
    check("the backup has a piece for each MiB", len(all) == 24, len(all))
    with Browser(f"{ROOT}/chromedriver.log") as b:
        page = f"http://127.0.0.1:{o.port}/#"
        b.enter(f"http://127.0.0.1:{o.port}/", o.secret)
        b.go(f"{page}/backups")

        def again(label):
            # The menu stays as it was when it was opened, and the page reads the list a moment after the task ends.
            b.until("the list as it is now", lambda: ("Damaged" in b.text()) == bool(state(o, id)))
            b.press(f"Actions for {id}")
            # Where each one falls depends on the letters of the system, so it is not left to that.
            b.until("a menu over the notices", lambda: b.js("const z = (s) => Number(getComputedStyle(document.querySelector(s)).zIndex); return z('.menu') > z('#alerts')"), 10)
            b.press(label, exact=True)

        spoil(all[:1])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("off: what one bit spoiled comes from the disk of the machine", how == "ok" and "damaged in one place" in said and "taken from the disks of the machine" in said, (how, said))
        check("off: and it is the same as before", sums(all) == good)

        spoil_in(under, all[1])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("changed only in the drive, it is found and repaired", how == "ok" and "damaged in one place" in said and "taken from the disks of the machine" in said, (how, said))

        # The large things that this drive writes from now on have one byte changed.
        twisted = all[:2]
        there = {open(f, "rb").read()[8999] for f in twisted}
        under.tables["twists"] = f"0 {under.blocks * BLOCK // 512} flakey {under.loop} 0 0 3600 5 corrupt_bio_byte 9000 w {next(n for n in range(256) if n not in there)} 0"
        spoil(twisted)
        run("sync")
        under.turn("twists")
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("a drive that spoils also what is put back is told", how == "error" and "damaged in 2 places" in said and "2 pieces that were put back were damaged again when read from the drive" in said, (how, said))
        check("and the backup is not called good", state(o, id) == 2, state(o, id))
        b.shot(f"{SHOTS}/a-bad-drive.png")
        under.turn("good")
        how, said = presses(b, o, verify, lambda: again("Repair"))
        check("when it writes well again it is repaired", how == "ok" and "whole again" in said, (how, said))
        check("and the two are the same as before", sums(all) == good)

        o.do("POST", "/vms/100/power/start")
        spoil(all[3:6])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("running: three come from its disk", how == "ok" and "damaged in 3 places" in said and "taken from the disks of the machine" in said, (how, said))
        check("running: and they are the same as before", sums(all) == good)
        check("running: the machine goes on", o.vm(100)["status"] == "running", o.vm(100)["status"])
        o.do("POST", "/vms/100/power/stop")

        # The machine writes over all of it, so nobody has those pieces any more.
        shutil.copy(disk, f"{ROOT}/kept.qcow2")
        run("qemu-io", "-f", "qcow2", "-c", "write -P 9 0 24M", disk)
        spoil(all[7:9])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("with nobody that has them it is an error that says where it looked", how == "error" and "damaged in 2 places" in said and "The disks of the machine did not have it" in said, (how, said))
        check("and the backup says that it is damaged", state(o, id) == 2, state(o, id))
        b.until("the list says Damaged", lambda: "Damaged" in b.text())
        b.shot(f"{SHOTS}/damaged.png")
        shutil.copy(f"{ROOT}/kept.qcow2", disk)
        b.go(f"{page}/")
        b.until("the notice", lambda: "1 backup damaged" in b.text())
        b.shot(f"{SHOTS}/the-notice.png")
        how, said = presses(b, o, verify, lambda: b.press("Repair", exact=True))
        check("the button of the notice repairs it when they are there again", how == "ok" and "whole again" in said, (how, said))
        check("and they are the same as before", sums(all) == good)
        b.until("the notice goes away", lambda: "1 backup damaged" not in b.text())

        # With a second copy, whose key is another, and without the machine.
        copy = copied(o, id)
        o.do("DELETE", "/vms/100")
        b.go(f"{page}/backups")
        spoil(all[10:20])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("without the machine, ten come from the second copy", how == "ok" and "damaged in 10 places" in said and "taken from the second copy" in said, (how, said))
        check("without the machine: they are the same as before", sums(all) == good)
        b.until("the list says Verified", lambda: "Verified" in b.text() and "Damaged" not in b.text())
        b.shot(f"{SHOTS}/repaired.png")

        there = pieces(SECOND)
        spoil(there[:4])
        b.press("Open", exact=True)
        b.reads("Second copy of the backups")
        b.press(f"Actions for {copy}")
        how, said = presses(b, o, f"verify second copy {copy}", lambda: b.press("Verify", exact=True))
        check("and the other way round, those of the second come from the first", how == "ok" and "taken from the first copy" in said, (how, said))
        check("the second copy is whole", state(o, copy, "/backups/copy") == 0, state(o, copy, "/backups/copy"))

    def restored(what, at, vm):
        o.do("POST", f"{at}/restore", {"id": vm})
        same = subprocess.run(["qemu-img", "compare", f"{ROOT}/kept.qcow2", f"{o.data}/vms/{vm}/disk-0.qcow2"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        check(f"the disk restored from {what} is the one that was saved", same.returncode == 0, same.stdout)

    restored("the first copy", f"/backups/{id}", 201)
    restored("the second copy", f"/backups/copy/{copy}", 202)

    # The same with the second copy in another server, with a key that cannot delete.
    o.stop()
    away = drive("away")
    far = Far(f"{away.at}")
    running.insert(0, far)
    o.more = ()
    o.start()
    o.do("PUT", "/backups/copy/place", {**far.place, "limit": None, "limit_back": None, "opens": None, "keep": None})
    copy = copied(o, id)
    there = pieces(f"{away.at}/shop/{far.place['folder']}")
    whole = sums(there)
    check("the other server has a piece for each MiB", len(there) == 24, len(there))
    with Browser(f"{ROOT}/chromedriver.log") as b:
        b.enter(f"http://127.0.0.1:{o.port}/", o.secret)
        b.go(f"{page}/backups")
        spoil(all[2:6])
        how, said = presses(b, o, verify, lambda: again("Verify again"))
        check("four come from the other server", how == "ok" and "damaged in 4 places" in said and "taken from the second copy" in said, (how, said))
        check("from the other server: they are the same as before", sums(all) == good)
        b.press("Open", exact=True)
        b.reads("Second copy of the backups")

        def verify_there():
            b.press(f"Actions for {copy}")
            b.press("Verify", exact=True)

        spoil(there[:3])
        how, said = presses(b, o, f"verify second copy {copy}", verify_there)
        check("what the other server damaged comes from here", how == "ok" and "damaged in 3 places" in said and "taken from the first copy" in said, (how, said))
        spoil_in(away, there[5])
        how, said = presses(b, o, f"verify second copy {copy}", verify_there)
        check("also what only its drive has changed", how == "ok" and "damaged in one place" in said and "taken from the first copy" in said, (how, said))
        check("the copy in the other server is whole", state(o, copy, "/backups/copy") == 0, state(o, copy, "/backups/copy"))
        b.shot(f"{SHOTS}/the-other-server.png")
    # Sealed again each time, so the files are others: what they have is compared by restoring it.
    check("and nothing else was written there", {f: s for f, s in sums(there).items() if f not in [*there[:3], there[5]]} == {f: s for f, s in whole.items() if f not in [*there[:3], there[5]]})
    restored("the other server", f"/backups/copy/{copy}", 203)
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for x in reversed(running):
    x.stop()
if failures:
    for log in ("oxhive.log", "far.log"):
        if os.path.exists(f"{ROOT}/{log}"):
            print(f"==== {log}\n{run('tail', '-n', '80', f'{ROOT}/{log}')}")
end()
