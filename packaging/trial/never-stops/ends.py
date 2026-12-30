#!/usr/bin/env python3
"""A move that always ends, with a guest that writes its memory without rest: python3 ends.py [ways] [cut] [dies]

With QEMU alone, as root, with KVM. The memory goes through a door of ours that lets RATE MiB/s (118, as 1 Gbit/s gives) through, and that can be cut."""
from lib import *

RATE = int(os.environ.get("RATE", 118)) << 20
LIMIT = int(os.environ.get("LIMIT", 120))


class Door:
    """Listens, and passes on what comes to another place at that speed at most, all the connections together."""

    def __init__(self, port, to):
        self.l = socket.create_server(("127.0.0.1", port))
        self.to, self.open, self.pairs = to, True, []
        self.lock, self.free = threading.Lock(), time.monotonic()
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                a, _ = self.l.accept()
            except OSError:
                return
            try:
                b = socket.create_connection(("127.0.0.1", self.to), 5)
            except OSError:
                a.close()
                continue
            for s in (a, b):
                s.settimeout(None)
                s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            self.pairs += [a, b]
            threading.Thread(target=self.go, args=(a, b, True), daemon=True).start()
            threading.Thread(target=self.go, args=(b, a, False), daemon=True).start()

    def go(self, a, b, slow):
        try:
            while d := a.recv(1 << 17):
                if slow:
                    with self.lock:
                        self.free = max(self.free, time.monotonic()) + len(d) / RATE
                        wait = self.free - time.monotonic()
                    if wait > 0:
                        time.sleep(wait)
                b.sendall(d)
            b.shutdown(socket.SHUT_WR)
        except OSError:
            pass

    def cut(self):
        for s in self.pairs:
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            s.close()
        self.pairs = []

    def close(self):
        self.l.close()
        self.cut()


WAYS = {
    "only slowed down (as today)": dict(auto_converge=True),
    "several connections": dict(auto_converge=True, multifd=True),
    "a limit for each processor": dict(dirty_limit=True),
    "the rest afterwards": dict(postcopy_ram=True),
    "the rest afterwards, what is asked for first": dict(postcopy_ram=True, postcopy_preempt=True),
}
PORT = [5000]


def pair(caps, use=1024):
    accel = "kvm,dirty-ring-size=4096" if "dirty_limit" in caps else "kvm"
    args = machine(2048, None, 0, use, accel=accel)
    old = Qemu(args)
    new = Qemu([*args, "-S", "-incoming", "defer"])
    for q in (old, new):
        q.set(**caps, events=True)
        if "multifd" in caps:
            q("migrate-set-parameters", **{"multifd-channels": 4})
    PORT[0] += 2
    new("migrate-incoming", uri=f"tcp:127.0.0.1:{PORT[0]}")
    door = Door(PORT[0] + 1, PORT[0])
    old("migrate-set-parameters", **{"max-bandwidth": 0, "downtime-limit": 300, **({"max-postcopy-bandwidth": 0} if "postcopy_ram" in caps else {})})
    return old, new, door


def go_after(old, new, door, seconds):
    """Copies for a while with the guest here, and then it goes there, with what is left behind it."""
    old("migrate", uri=f"tcp:127.0.0.1:{PORT[0] + 1}")
    time.sleep(seconds)
    t = time.monotonic()
    old("migrate-start-postcopy")
    old.until("postcopy-active", limit=30)
    # `-S`: it waits to be told, as in Oxhive.
    new.until("postcopy-active", limit=30)
    new("cont")
    return t


def slowness(h, a, b):
    """How much the guest wrote in each second, against what it did before, in %."""
    at = [x for x in h.at if a <= x[0] <= b]
    out, k = [], 0
    while k < len(at) - 1:
        e = next((i for i in range(k, len(at)) if at[i][0] >= at[k][0] + 1), None)
        if e is None:
            break
        out.append((at[e][2] - at[k][2]) / (at[e][0] - at[k][0]))
        k = e
    return out


def ways(h):
    for name, caps in WAYS.items():
        old, new, door = pair(caps)
        try:
            h.begin()
            time.sleep(3)
            usual = h.speed(5)[0]
            t = time.monotonic()
            if "postcopy_ram" in caps:
                s = go_after(old, new, door, 2048 / (RATE >> 20) + 2)
                old.until("completed", "failed", limit=LIMIT, every=0.02)
            else:
                old("migrate", uri=f"tcp:127.0.0.1:{PORT[0] + 1}")
                while old.moving() not in ("completed", "failed") and time.monotonic() < t + LIMIT:
                    time.sleep(0.02)
            state, e = old.moving(), time.monotonic()
            if state == "completed":
                new.until("completed")
                if "postcopy_ram" not in caps:
                    new("cont")
            time.sleep(0.5)
            pace = [round(100 * v / usual) for v in slowness(h, t, e)]
            say(f"  {name}: {state} after {e - t:.1f} s; the longest silence {h.silence(t):.0f} ms; its pace each second, in % of before ({usual / 256:.0f} MiB/s): {pace[:70]}")
            if state == "completed":
                old.end()
                h.right("  and it is whole:", passes=1)
        except (Refused, TimeoutError, OSError) as e:
            check(False, name, repr(e), read(old.log)[-300:], read(new.log)[-300:])
        h.close()
        door.close(), old.end(), new.end()


def cut(h):
    """The network is cut with the machine divided between both, and comes back."""
    for preempt in (False, True):
        caps = dict(postcopy_ram=True, **({"postcopy_preempt": True} if preempt else {}))
        old, new, door = pair(caps)
        try:
            h.begin()
            t = go_after(old, new, door, 3)
            time.sleep(1.5)
            door.cut()
            c = time.monotonic()
            old.until("postcopy-paused", limit=30)
            new.until("postcopy-paused", limit=30)
            say(f"  both know it after {time.monotonic() - c:.1f} s")
            time.sleep(5)
            again = PORT[0] + 500
            new("migrate-recover", uri=f"tcp:127.0.0.1:{again}")
            door.to = again
            old("migrate", uri=f"tcp:127.0.0.1:{PORT[0] + 1}", resume=True)
            old.until("completed", limit=90, every=0.02)
            new.until("completed", limit=30)
            old.end()
            check(True, "it ends after the cut, asked for first:" if preempt else "it ends after the cut:", f"the longest silence was {h.silence(c):.0f} ms")
            h.right("  and it is whole:", passes=1)
        except (Refused, TimeoutError, OSError) as e:
            check(False, "cut", preempt, repr(e), old.moving() if old.p.poll() is None else "", read(old.log)[-300:], read(new.log)[-300:])
        h.close()
        door.close(), old.end(), new.end()


def dies(h):
    """The old one dies with the machine divided between both. It is lost, and what is looked at is how that is seen."""
    old, new, door = pair(dict(postcopy_ram=True))
    h.begin()
    go_after(old, new, door, 3)
    time.sleep(1)
    old.end()
    c = time.monotonic()
    time.sleep(15)
    say("  after the death of the old one the new one says", new.moving(), new.status())
    say(f"  the guest was heard for {max((a[0] for a in h.at), default=c) - c:.2f} s more")
    check(h.silence(c, time.monotonic()) > 5000, "and it is stopped for good: what was only in the dead one is lost")
    h.on = False
    door.close(), new.end()


if __name__ == "__main__":
    parts({"ways": ways, "cut": cut, "dies": dies})
