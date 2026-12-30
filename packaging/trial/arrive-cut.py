#!/usr/bin/env python3
"""The power goes while the disk of a machine arrives from its backup, on a drive that loses what it was not told to keep.

    CI=true python3 packaging/trial/arrive-cut.py target/debug/oxhive-vm [--unwaited | --before] [--short]

Only the disk is on that drive, in a location. The data folder of Oxhive is on another one, as in a computer with a small drive for the
system: there nothing that Oxhive writes for itself makes the drive of the disk keep anything. It is cut at some of the times that the
drive is told to keep something, and once the disk is called whole. Then Oxhive starts again, and in the end the disk has to be the same
as the one of the backup, and it has to open: with the machine off, and with it running. The same with a full copy of a machine, and with a
disk that is moved there, off and running: there the original is deleted.
With --unwaited the program is one that does not wait for the drive, nor does its QEMU: something has to be missing, or this tries nothing.
With --before what it finds is only printed, and it does only what arrives. With --only=copy it does only the kinds with that in their name.
With --short there are two cuts of each kind: it only shows that the trial itself works.
BROKE is not FAILED: the trial could not go on, because a drive was not let go of or could not be mounted, and it says nothing of Oxhive.
It needs QEMU, e2fsprogs, nbd-client, and the module nbd.
"""
import glob, json, os, random, shutil, signal, socket, subprocess, sys, threading, time
import failing, forgetful
from failing import ROOT, case, check, end, run, say, sudo, until
from server import Oxhive

BIN, HOW = os.path.abspath(sys.argv[1]), sys.argv[2:]
SHORT = "--short" in HOW
MIB, AT, RAW, FIRST = 300, f"{ROOT}/forgetful", f"{ROOT}/forgetful.img", f"{ROOT}/first.img"


class Broke(Exception):
    """The trial, and not what it tries."""


def within(limit, *cmd):
    """What is wrong with it, or None. One that waits for a drive that is gone cannot even be killed, so it is left behind."""
    p = subprocess.Popen(["sudo", "-n", *cmd], text=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        said = p.communicate(timeout=limit)[0]
        return f"{' '.join(cmd)}: {p.returncode} {said.strip()[-600:]}" if p.returncode else None
    except subprocess.TimeoutExpired:
        return f"{' '.join(cmd)}: no answer in {limit} s"


def must(limit, *cmd):
    wrong = within(limit, *cmd)
    if wrong:
        raise Broke(wrong)


def unmount():
    began, wrong = time.time(), "not tried"
    while wrong and time.time() - began < 30:
        wrong = within(15, "umount", AT)
        if wrong:
            # A program that got its files open does not say in its command line where they are.
            within(15, "fuser", "-k", "-M", "-m", AT)
            time.sleep(0.5)
    if wrong:
        held = subprocess.run(["sudo", "-n", "fuser", "-v", "-M", "-m", AT], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30).stdout
        raise Broke(f"{wrong}. Held by: {held.strip()[-600:]}")


class Cuts(forgetful.Drive):
    """The power goes when it is told to keep something for the time number `at`, before it does."""
    flushes, at, line = 0, None, None

    def flush(self, *a):
        self.flushes += 1
        if self.at and self.flushes >= self.at:
            raise ConnectionError("the power goes")
        super().flush(*a)


def in_use(n):
    return os.path.exists(f"/sys/block/nbd{n}/pid")


turn = 0


def plug(seed):
    """In the next device each time: one that the system has not let go of yet is of no use."""
    global turn
    n = next((n % 16 for n in range(turn, turn + 16) if not in_use(n % 16)), None)
    if n is None:
        raise Broke("no device of NBD is free")
    turn = n + 1
    d = Cuts(RAW, 0.5, seed)
    d.gone, d.number, d.device = threading.Event(), n, f"/dev/nbd{n}"
    door = f"{ROOT}/door{n}"
    if os.path.exists(door):
        os.unlink(door)
    listening = forgetful.open_door(door)

    def attend():
        s, _ = listening.accept()
        d.line = s
        try:
            forgetful.serve(s, d)
            for b in list(d.apart):
                d.keep(b)
            s.close()
        except OSError:
            # The programs first: with the power nobody is left to see the error of the drive and to write it down on the other one.
            slay()
            d.power_cut()
            s.close()
            # The system goes on waiting for the answers that will not come, and with it all that has the drive open, until it is taken away.
            d.wrong = within(30, "nbd-client", "-d", d.device)
            d.gone.set()
        listening.close()

    d.wrong, d.thread = None, threading.Thread(target=attend, daemon=True)
    d.thread.start()
    must(30, "nbd-client", "-unix", door, d.device, "-b", "4096", "-C", "1")
    # ext4 tells the drive to keep all that it has every 5 s, whoever waits for it. Here it is left for later, to see who does not wait.
    must(60, "mount", "-o", "commit=300,lazytime", d.device, AT)
    return d


def unplug(d):
    if d.wrong:
        raise Broke(d.wrong)
    unmount()
    if not d.gone.is_set():
        must(30, "nbd-client", "-d", d.device)
    d.thread.join(60)
    began = time.time()
    while d.thread.is_alive() or in_use(d.number):
        if time.time() - began > 30:
            raise Broke(f"{d.device} is not free 30 s after it was taken away")
        time.sleep(0.05)


def slay():
    """Oxhive and what it started, as when the power goes: all that has the folders of this trial in its command line."""
    for pid in subprocess.run(["pgrep", "-f", f"{ROOT}/(data|backups)"], text=True, stdout=subprocess.PIPE).stdout.split():
        try:
            os.kill(int(pid), signal.SIGKILL)
        except ProcessLookupError:
            pass
    time.sleep(1)


def fresh():
    """Both drives as they were at the beginning."""
    shutil.copyfile(FIRST, RAW)
    shutil.rmtree(f"{ROOT}/data", ignore_errors=True)
    run("cp", "-a", f"{ROOT}/first", f"{ROOT}/data")


def compare(o, id):
    """None if it is the same."""
    try:
        o.do("POST", f"/vms/{id}/power/stop")
    except SystemExit:
        pass
    o.p.terminate()
    o.p.wait(60)
    with open(f"{ROOT}/data/vms/{id}/config.json") as f:
        place = json.load(f)["disks"][0].get("place")
    disk = glob.glob(f"{AT}/**/{os.path.basename(place['file'])}", recursive=True) if place else [f"{ROOT}/data/vms/{id}/disk-0.qcow2"]
    if not disk or not os.path.exists(disk[0]):
        return "the disk is not there"
    r = subprocess.run(["qemu-img", "compare", "-f", "raw", "-F", "qcow2", f"{ROOT}/full.raw", disk[0]], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return r.stdout.strip()[-200:] if r.returncode else None


# What is done, whether the machine runs, and the machine that has the disk in the end.
KINDS = {"it arrives, off": (104, False), "it arrives, running": (104, True), "a full copy": (104, False), "it is moved, off": (100, False), "it is moved, running": (100, True)}


def begin(o, backup, kind):
    """Only what arrives goes on after this."""
    id, runs = KINDS[kind]
    if kind.startswith("it arrives"):
        o.do("POST", f"/backups/{backup}/run", {"id": id, "locations": ["big"]})
        if not runs:
            o.do("POST", f"/vms/{id}/power/stop")
    elif kind == "a full copy":
        o.do("POST", "/vms/100/clone", {"name": "copy", "id": id, "locations": ["big"]})
    else:
        if runs:
            o.do("POST", f"/vms/{id}/power/start")
        o.do("POST", f"/vms/{id}/disks/0/move", {"location": "big"})


def round(o0, kind, seed, at=None, after=None):
    """How it ends. It is cut when the drive is told for the time number `at`, or `after` s once it is done. Without them, how many
    times the drive was told."""
    fresh()
    d = plug(seed)
    o = Oxhive(BIN, 18190, f"{ROOT}/data", o0.secret)
    began, id = d.flushes, KINDS[kind][0]

    said = None

    def whole():
        nonlocal said
        s, v, _ = o.call("GET", f"/vms/{id}")
        said = (s, v.get("arriving") if s == 200 else v)
        return s == 200 and v.get("arriving") is None

    def ends(what, f):
        try:
            until(what, f, 180)
        except SystemExit as e:
            raise SystemExit(f"{kind}: {e}. The last answer: {json.dumps(said)[:400]}")

    if at:
        d.at = began + at
    try:
        begin(o, o0.backup, kind)
    except (SystemExit, ValueError):
        # The cut is noticed here before the drive has been taken away.
        if not d.gone.wait(40 if at else 0):
            raise
    ends("it is whole, or the power goes", lambda: d.gone.is_set() or whole())
    if at is None and after is None:
        count, wrong = d.flushes - began, compare(o, id)
        check(f"{kind}: without a cut it is the same", not wrong, wrong)
        unplug(d)
        return count
    if not d.gone.is_set():
        time.sleep(after or 0)
        try:
            d.line.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        if not d.gone.wait(60):
            raise Broke("the drive did not notice the cut")
    slay()
    unplug(d)
    must(60, "mount", "-o", "loop", RAW, AT)
    o = Oxhive(BIN, 18190, f"{ROOT}/data", o0.secret)
    if o.call("GET", f"/vms/{id}")[0] != 200:
        # The cut came before there was a machine: nothing was promised.
        o.p.terminate()
        o.p.wait(60)
        slay()
        unmount()
        return "no machine yet"
    ends("it is whole", whole)
    wrong = compare(o, id)
    slay()
    unmount()
    return f"DIFFERENT: {wrong}" if wrong else "same"


def many(o0, kind):
    """What each round ended with."""
    count = round(o0, kind, 1)
    say(f"       {kind}: the drive is told {count} times to keep what it has")
    some = sorted(set(random.Random(7).sample(range(1, count + 1), min(count, 8))) | {n for n in range(count - 3, count + 1) if n > 0})
    ends, late = {}, (0, 0, 0, 0.3, 0.3, 1)
    if kind == "a full copy":
        # Before the last time there is no machine yet, so what counts is what comes after.
        some, late = some[-3:], late * 2
    if "--unwaited" in HOW:
        some = some[-2:]
    if SHORT:
        some, late = some[-1:], late[:1]
    for name, n, more in [(f"at {n}", n, {"at": n}) for n in some] + [(f"{s} s after it is done, {i}", 100 + i, {"after": s}) for i, s in enumerate(late)]:
        try:
            ends[name] = round(o0, kind, n, **more)
        except SystemExit as e:
            ends[name] = f"it does not end: {str(e)[-600:]}"
            slay()
            while os.path.ismount(AT):
                unmount()
            # One that was not cut is still there.
            for i in filter(in_use, range(16)):
                must(30, "nbd-client", "-d", f"/dev/nbd{i}")
        say(f"       cut {name}: {ends[name]}")
    return ends


def cuts():
    try:
        cut_and_look()
    except Broke as e:
        say("BROKE ", e)
        failing.failures.append(f"BROKE, and it says nothing of Oxhive: {e}")


def cut_and_look():
    sudo("modprobe", "nbd")
    with open(RAW, "wb") as f:
        f.truncate(4 << 30)
    run("mkfs.ext4", "-q", "-b", "4096", "-E", f"lazy_itable_init=0,lazy_journal_init=0,root_owner={os.getuid()}:{os.getgid()}", RAW)
    os.makedirs(AT)
    sudo("mount", "-o", "loop", RAW, AT)
    o = Oxhive(BIN, 18190, f"{ROOT}/data")
    o.prepare(MIB)
    o.do("POST", "/storage", {"name": "big", "path": AT})
    o.p.terminate()
    o.p.wait(60)
    unmount()
    os.rename(RAW, FIRST)
    os.rename(f"{ROOT}/data", f"{ROOT}/first")

    for how in KINDS:
        if "--before" in HOW and not how.startswith("it arrives") or not all(h[7:] in how for h in HOW if h.startswith("--only=")):
            continue
        ends = many(o, how)
        lost = [e for e in ends.values() if e.startswith("DIFFERENT")]
        if "--before" in HOW:
            say(f"       {how}, the program from before: {len(lost)} of {len(ends)} cuts left something wrong")
        elif "--unwaited" in HOW:
            say(f"       {how}, without waiting for the drive: {len(lost)} of {len(ends)} cuts left something wrong")
            if not SHORT:
                check(f"the control, {how}: without waiting for the drive something is missing", lost)
        else:
            check(f"{how}: after some of the cuts the machine was there", list(ends.values()).count("same") >= (1 if SHORT else 5), ends)
            check(f"{how}: whatever is called whole is the same as the original", all(e in ("same", "no machine yet") for e in ends.values()), ends)


try:
    case(cuts)
finally:
    slay()
    within(30, "umount", "-l", AT)
    for i in filter(in_use, range(16)):
        within(30, "nbd-client", "-d", f"/dev/nbd{i}")
    if failing.failures:
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-5000:])
    end()
