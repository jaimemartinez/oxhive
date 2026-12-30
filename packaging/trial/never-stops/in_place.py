#!/usr/bin/env python3
"""Changes the QEMU of a running machine where it is: python3 in_place.py [ways] [cuts]

With QEMU alone, as root, with KVM. The new QEMU gets the file of the memory of the old one, and the rest of the machine goes as in a move
to another node whose disks stay. OLD_QEMU and NEW_QEMU say which programs, if they are not the same one. TURNS: how many changes one after another."""
import signal
from lib import *

TURNS = int(os.environ.get("TURNS", 10))
SHARED = {"x_ignore_shared": True, "late_block_activate": True, "events": True}


def begin(mib, way="ignore", rate=0, use=None, exe=None):
    d = new_disk()
    if way == "cpr":
        mem, ram, more = None, ["-object", f"memory-backend-memfd,id=pc.ram,size={mib}M,share=on"], ["aux"]
    else:
        mem = Memory(mib)
        ram, more = mem.args(), []
    args = machine(mib, d, rate, use, ram=ram, more=more)
    return Qemu(args, exe=exe, keep=[mem.fd] if mem else []), mem, args


def start_new(args, mem, exe=None):
    new = Qemu([*args, "-S", "-incoming", "defer"], exe=exe or NEW, keep=[mem.fd])
    new.set(**SHARED)
    return new


def tie(old, new, hold=False):
    old.set(**SHARED, pause_before_switchover=hold)
    old("migrate-set-parameters", **{"max-bandwidth": 0, "downtime-limit": 1000})
    a, b = socket.socketpair()
    new("getfd", fd=b.fileno(), fdname="m")
    old("getfd", fd=a.fileno(), fdname="m")
    a.close(), b.close()
    new("migrate-incoming", uri="fd:m")


def change(old, args, mem, compare=False, exe=None):
    """The whole change. Gives the new one, and what each part took in ms."""
    t0 = time.monotonic()
    new = start_new(args, mem, exe)
    tie(old, new, hold=compare)
    t1 = time.monotonic()
    old("migrate", uri="fd:m")
    if compare:
        old.until("pre-switchover")
        before = mem.pages()
        old("migrate-continue", state="pre-switchover")
    if old.until("completed", "failed") == "failed":
        raise Refused(old("query-migrate").get("error-desc"))
    new.until("completed")
    if compare:
        after = mem.pages()
        other = sorted(p for p in before.keys() | after.keys() if before.get(p) != after.get(p))
        check(not other, f"the {len(before)} pages of the memory are the same byte for byte before the guest goes on:", len(other), "others", [hex(p << 12) for p in other[:12]])
    new("cont")
    t3 = time.monotonic()
    down = old("query-migrate").get("downtime")
    old.end()
    return new, {"ready": (t1 - t0) * 1000, "change": (t3 - t1) * 1000, "stopped": down, "began": t1}


def change_cpr(old, args):
    t0 = time.monotonic()
    main, side = f"{AT}/main.sock", f"{AT}/cpr.sock"
    for p in (main, side):
        if os.path.exists(p):
            os.unlink(p)

    def sock(kind, p):
        return {"channel-type": kind, "addr": {"transport": "socket", "type": "unix", "path": p}}
    new = Qemu([*args, "-S", "-incoming", json.dumps(sock("cpr", side)), "-incoming", json.dumps(sock("main", main))], exe=NEW, talk=False)
    while not os.path.exists(side):
        if new.p.poll() is not None:
            raise ConnectionError(read(new.log))
        time.sleep(0.001)
    old("migrate-set-parameters", mode="cpr-transfer")
    t1 = time.monotonic()
    old("migrate", channels=[sock("main", main), sock("cpr", side)])
    new.connect()
    if old.until("completed", "failed") == "failed":
        raise Refused(old("query-migrate").get("error-desc"))
    new.until("completed")
    new("cont")
    t3 = time.monotonic()
    down = old("query-migrate").get("downtime")
    old.end()
    return new, {"ready": (t1 - t0) * 1000, "change": (t3 - t1) * 1000, "stopped": down, "began": t1}


def ways(h):
    """How long it is stopped, with both ways, taking turns."""
    big = int(os.environ.get("BIG", 4096))
    for mib, load, rate, use in ((1024, "at rest", 8, 64), (1024, "writes without rest", 0, 512), (big, "writes without rest", 0, 512)):
        for way in ("ignore", "cpr"):
            old, mem, args = begin(mib, way, rate, use)
            heard, stopped, ready = [], [], []
            try:
                h.begin()
                for i in range(TURNS):
                    old, t = change(old, args, mem) if way == "ignore" else change_cpr(old, args)
                    time.sleep(1.5)
                    heard.append(h.silence(t["began"])), stopped.append(t["stopped"]), ready.append(t["ready"])
                say(f"  {mib} MiB, {load}, {way}: longest silence from outside {spread(heard)}; as QEMU says {spread(stopped)}; the new one was ready in {spread(ready)}")
                h.right(f"{mib} MiB, {load}, {way}, {TURNS} changes one after another:")
                if way == "ignore":
                    old, _ = change(old, args, mem, compare=True)
                    h.right("  and after the compared one:", passes=1)
            except (Refused, OSError, TimeoutError) as e:
                check(False, mib, load, way, repr(e), read(old.log)[-500:])
            h.close()
            old.end()
            if mem:
                mem.close()
            say("  ", sh(f"qemu-img check {AT}/disk.qcow2 | head -1"))


def cuts(h):
    """The new one fails at each moment: the old one goes on, with its memory and its disk."""
    old, mem, args = begin(1024)
    h.begin()

    def after(what, began):
        if old.status() != "running":
            say("  it was", old.moving(), old.status(), "and is told to go on")
            old("cont")
        time.sleep(1)
        check(old.status() == "running", what, "the old one runs; the longest silence was", f"{h.silence(began):.0f} ms")
        h.right("  and it is whole:", passes=1)

    for turn in range(3):
        t = time.monotonic()
        try:
            start_new([*args, "-device", "there-is-no-such-device"], mem)
            check(False, "it started with a device that does not exist")
        except ConnectionError:
            pass
        after("the new one does not start:", t)

        t, new = time.monotonic(), start_new(args, mem)
        tie(old, new, hold=True)
        new.end()
        try:
            old("migrate", uri="fd:m")
            say("  it says", old.until("failed", "completed", "pre-switchover", limit=10))
            if old.moving() == "pre-switchover":
                old("migrate-continue", state="pre-switchover")
                say("  and then", old.until("failed", "completed", limit=10))
        except Refused as e:
            say("  refused:", e)
        after("the new one ends before anything is sent:", t)

        t, new = time.monotonic(), start_new(args, mem)
        tie(old, new, hold=True)
        old("migrate", uri="fd:m")
        old.until("pre-switchover")
        new.end()
        old("migrate-continue", state="pre-switchover")
        old.until("failed", "completed", "cancelled", limit=10)
        after("the new one ends with the guest stopped:", t)

        t, new = time.monotonic(), start_new(args, mem)
        tie(old, new, hold=True)
        old("migrate", uri="fd:m")
        old.until("pre-switchover")
        new.p.send_signal(signal.SIGSTOP)
        old("migrate-continue", state="pre-switchover")
        time.sleep(0.5)
        say("  the new one hangs, and the old one says", old.moving(), old.status())
        # First it is certain that it is gone, and only then the old one goes on.
        new.end()
        if old.moving() not in ("failed", "completed", "cancelled"):
            old("migrate_cancel")
            old.until("failed", "completed", "cancelled", limit=10)
        after("the new one hangs while it takes the machine:", t)

        t, new = time.monotonic(), start_new(args, mem)
        tie(old, new)
        old("migrate", uri="fd:m")
        old.until("completed")
        new.until("completed")
        new.end()
        after("the new one has everything and ends before it is told to run:", t)
    # And after so many failures a good one.
    old, t = change(old, args, mem, compare=True)
    h.right("after all of them, one that goes well:")
    h.close()
    old.end()
    mem.close()
    say("  ", sh(f"qemu-img check {AT}/disk.qcow2 | head -1"))


if __name__ == "__main__":
    parts({"ways": ways, "cuts": cuts})
