#!/usr/bin/env python3
"""What QEMU leaves of a disk that is arriving when the power goes while its machine saves things.

    python3 packaging/trial/arrive-qemu.py [--cuts N] [--lazy] [--rehearse]

It needs only QEMU, and no root. The disk is a qcow2 with a backup behind, copied in the background (`block-stream`) as Oxhive does, and it is
in a drive that loses half of what it was not told to keep (forgetful.py). Meanwhile a user writes a small part of it and asks to keep it
again and again. At one of those times the power goes. What the disk says then that it has, outside that part, has to be as in the backup:
what it says that it lacks is read from the backup and does no harm, but a piece that is said to be there and is not is never asked for again.
arrive-cut.py does not see this: its machine has no system, so nothing is flushed between the beginning and the end.
QEMU avoids it because it writes first which places are in use, waits for the drive, and only then what is in them. With --lazy the disk is of
the kind that leaves the first for later (`lazy_refcounts`, which Oxhive does not use): it is the control, and there something has to be wrong."""
import argparse, json, os, random, shutil, socket, subprocess, sys, tempfile, threading, time
import forgetful

MIB, OWN = 96, 1 << 20


class Cuts(forgetful.Drive):
    """The power goes at the flush number `at`, before it does it."""
    flushes, at = 0, None

    def flush(self, at=0, n=None):
        if n is None:
            self.flushes += 1
            if self.at and self.flushes >= self.at:
                raise ConnectionError("the power goes")
        super().flush(at, n)


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        for _ in range(100):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.05)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, command, /, **args):
        self.f.write(json.dumps({"execute": command, "arguments": args}) + "\n")
        self.f.flush()
        while line := self.f.readline():
            a = json.loads(line)
            if "error" in a:
                raise SystemExit(f"{command}: {a['error']['desc']}")
            if "return" in a:
                return a["return"]
        raise ConnectionError("QEMU ended")


def one(d, seed, lazy):
    """How many clusters the disk says that it has and are not as in the backup, and how many it had."""
    rnd = random.Random(seed)
    raw, full, door = f"{d}/drive.raw", f"{d}/full.raw", f"{d}/door"
    with open(raw, "wb") as f:
        f.truncate((MIB + 32) << 20)
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-o", f"lazy_refcounts={'on' if lazy else 'off'}", "-u", "-b", "nothing", "-F", "raw", f"{d}/new.qcow2", f"{MIB}M"], check=True)
    with open(f"{d}/new.qcow2", "rb") as a, open(raw, "r+b") as b:
        b.write(a.read())
    drive, listening = Cuts(raw, 0.5, seed), forgetful.open_door(door)
    drive.at, cut = rnd.randrange(4, 60), threading.Event()

    def attend():
        s, _ = listening.accept()
        try:
            forgetful.serve(s, drive)
        except OSError:
            q.kill()
            q.wait()
            drive.power_cut()
            cut.set()
        s.close()

    q = subprocess.Popen(["qemu-system-x86_64", "-machine", "none", "-nodefaults", "-display", "none", "-qmp", f"unix:{d}/qmp,server=on,wait=off"])
    try:
        t = threading.Thread(target=attend, daemon=True)
        t.start()
        m = Qmp(f"{d}/qmp")
        m("blockdev-add", **{"driver": "raw", "node-name": "from", "read-only": True, "file": {"driver": "file", "filename": full}})
        m("blockdev-add", **{"driver": "qcow2", "node-name": "disk", "backing": "from", "file": {"driver": "nbd", "server": {"type": "unix", "path": door}}})
        m("nbd-server-start", addr={"type": "unix", "data": {"path": f"{d}/user"}})
        m("block-export-add", type="nbd", id="user", **{"node-name": "disk", "writable": True, "name": ""})
        u = forgetful.User(f"{d}/user")
        m("block-stream", device="disk", **{"job-id": "arrive", "speed": 48 << 20})
        try:
            while not cut.is_set():
                u.ask(1, rnd.randrange(OWN // 4096) * 4096, data=os.urandom(4096))
                u.ask(3)
                time.sleep(0.02)
        except OSError:
            pass
        if not cut.wait(30):
            raise SystemExit("the power did not go")
    finally:
        q.kill()
        q.wait()
    listening.close()
    os.unlink(f"{d}/qmp")
    os.unlink(f"{d}/user")
    # Alone, without what is behind: only what it says that it has.
    image = f'json:{json.dumps({"driver": "qcow2", "backing": None, "file": {"driver": "file", "filename": raw}})}'
    r = subprocess.run(["qemu-img", "map", "--output=json", image], text=True, stdout=subprocess.PIPE, check=True)
    has = [(e["start"], e["start"] + e["length"]) for e in json.loads(r.stdout) if e["present"]]
    subprocess.run(["qemu-img", "convert", "-O", "raw", image, f"{d}/got.raw"], check=True)
    bad = all_ = 0
    with open(f"{d}/got.raw", "rb") as a, open(full, "rb") as b:
        for start, end in has:
            for at in range(max(start, OWN), end, 65536):
                a.seek(at)
                b.seek(at)
                all_, bad = all_ + 1, bad + (a.read(65536) != b.read(65536))
    return bad, all_, drive.at


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--cuts", type=int, default=10)
    a.add_argument("--lazy", action="store_true")
    a.add_argument("--rehearse", action="store_true", help="only to see that the trial works: two cuts prove nothing")
    o = a.parse_args()
    d, wrong = tempfile.mkdtemp(prefix="oxhive-arrive-"), 0
    try:
        with open(f"{d}/full.raw", "wb") as f:
            for _ in range(MIB):
                f.write(os.urandom(1 << 20))
        for seed in range(o.cuts):
            bad, all_, at = one(d, seed, o.lazy)
            wrong += bad > 0
            print(f"cut {seed}, at flush {at}: {bad} pieces are said to be there and are not, of {all_}", flush=True)
    finally:
        shutil.rmtree(d, ignore_errors=True)
    print(f"END: {wrong} of {o.cuts} cuts left pieces that would be taken for good")
    sys.exit(not o.rehearse and bool(wrong) != o.lazy)


main()
