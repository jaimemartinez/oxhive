"""The other end of two cards, with groups of LACP of Linux, for way.py and way_cluster.py."""
import re, subprocess, threading, time


def ip(*a):
    r = subprocess.run(["ip", *a], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise OSError(f"ip {' '.join(a)}: {r.stdout.strip()}")


class Switch:
    """`lacp` has both cards in one group, `one` only the first, `two` has a group for each, as two switches that know nothing
    of each other, and `none` does not speak it.

    ports   the two taps, which are there already
    bridge  where all goes on
    mac     the one that the group of the node says: that of its first card
    slow    it asks the node to speak each 30 seconds, as many real ones do. Then it goes on for a minute and a half with a card that
            does not speak any more, and with 3 seconds if not
    lit     whether each of the two cards is on inside. What it cannot tell raises OSError or ValueError
    pull    what tells card 1 or 2 inside that it has a cable or not"""

    def __init__(self, kind, ports, bridge, mac, lit, pull, slow=False):
        self.taps, self.bridge, self.mac, self.lit, self.pull = dict(zip((1, 2), ports)), bridge, mac, lit, pull
        self.off, self.end = set(), False
        self.groups = {f"waygroup{i}": l for i, l in enumerate({"lacp": [(1, 2)], "one": [(1,)], "two": [(1,), (2,)], "none": []}[kind])}
        for g, those in self.groups.items():
            ip("link", "add", g, "type", "bond", "mode", "802.3ad", "miimon", "100", "lacp_rate", "slow" if slow else "fast")
            for n in those:
                ip("link", "set", self.taps[n], "down")
                ip("link", "set", self.taps[n], "master", g)
        alone = [p for n, p in self.taps.items() if not any(n in l for l in self.groups.values())]
        for l in [*self.groups, *alone]:
            ip("link", "set", l, "master", bridge)
        for g in self.groups:
            ip("link", "set", g, "up")
        self.light = {1: None, 2: None}
        self.thread = threading.Thread(target=self.lights, daemon=True)
        self.thread.start()

    def lights(self):
        """A port has light only while the card at the other end is on, and QEMU does not carry that."""
        while not self.end:
            try:
                for n, on in zip((1, 2), self.lit()):
                    self.set(n, on and n not in self.off)
            except (OSError, ValueError):
                pass
            time.sleep(0.2)

    def set(self, n, on):
        if self.light[n] != on:
            ip("link", "set", self.taps[n], "up" if on else "down")
            self.light[n] = on

    def cable(self, n, on):
        (self.off.discard if on else self.off.add)(n)
        self.pull(n, on)
        if not on:
            self.set(n, False)

    def apart(self, n):
        """Somebody takes that port out of its group, and it works alone."""
        ip("link", "set", self.taps[n], "nomaster")
        ip("link", "set", self.taps[n], "master", self.bridge)
        # Out of a group Linux leaves it off.
        self.light[n] = None

    def together(self, n):
        """And puts it back in its group."""
        ip("link", "set", self.taps[n], "down")
        ip("link", "set", self.taps[n], "master", next(g for g, l in self.groups.items() if n in l))
        self.light[n] = None

    def ports(self):
        """How many cards work, as the switch sees it."""
        with open("/proc/net/bonding/waygroup0") as f:
            said = f.read()
        return int(re.search(r"Number of ports: (\d+)", said)[1]) if self.mac in re.search(r"Partner Mac Address: (\S+)", said)[1] else 0

    def close(self):
        self.end = True
        self.thread.join()
        for g in self.groups:
            subprocess.run(["ip", "link", "del", g])
