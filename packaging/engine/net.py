#!/usr/bin/env python3
"""Tries each network card of our engine with a whole Debian 13 and the driver that its kernel has for it. The other end is a tap of this computer, with a small server of DHCP of this same program and the network of the kernel.

    packaging/engine/net.py ENGINE IMG IMAGE OUT [--cards e1000,rtl8139...] [--size 100000000] [--kernel DEB]

With each card the guest asks for its address, takes 100 MB and gives 100 MB, with the same sum at both ends; its cable is taken away and given back; while it takes another 100 MB the machine goes to another process, by a file, and
the transfer ends with the same sum; it starts again, asks for its address and takes some more. It runs as root in a Debian 13, with KVM (net.sh). In OUT it leaves what each guest said, and `cards.txt` with a line for each one.

With --kernel, that package is put first in a copy of the image, by the engine itself: the kernel of the image is the one for clouds, which has not the drivers of the oldest cards.

A card that the kernel of Debian has no driver for is said to be so, and is not a failure; one that does not do something is said, and the rest are tried."""
import argparse, hashlib, json, os, re, socket, struct, subprocess, sys, threading, time, traceback
import debian

TAP, HERE, THERE = "oxtry0", "198.18.7.1", "198.18.7.2"
# The card as it is asked for, its driver in Linux, whether it knows that its cable is taken away, and how much goes, in parts of the whole: those of the old bus move two bytes at a time.
CARDS = {
    "e1000": ("e1000", "e1000", True, 1), "e1000-82544gc": ("e1000,model=82544gc", "e1000", True, 1), "e1000-82545em": ("e1000,model=82545em", "e1000", True, 1), "e1000e": ("e1000e", "e1000e", True, 1),
    "rtl8139": ("rtl8139", "8139cp", True, 1), "pcnet": ("pcnet", "pcnet32", True, 1), "eepro100-i82557b": ("eepro100,model=i82557b", "e100", True, 1), "eepro100-i82559c": ("eepro100,model=i82559c", "e100", True, 1),
    "eepro100-i82551": ("eepro100,model=i82551", "e100", True, 1), "eepro100-i82801": ("eepro100,model=i82801", "e100", True, 1), "tulip": ("tulip", "tulip", False, 1), "vmxnet3": ("vmxnet3", "vmxnet3", True, 1),
    "igb": ("igb", "igb", True, 1), "ne2k_pci": ("ne2k_pci", "ne2k-pci", False, 20), "ne2k_isa": ("ne2k_isa", "ne", False, 20), "virtio-net-pci": ("virtio-net-pci", "virtio_net", True, 1),
}


def sh(*a, **k):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **k).stdout


class Dhcp(threading.Thread):
    """Gives everybody the same address."""

    def __init__(self):
        super().__init__(daemon=True)
        self.given = []
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, TAP.encode() + b"\0")
        self.s.bind(("", 67))

    def run(self):
        while True:
            got = self.s.recv(2048)
            if len(got) < 244 or got[0] != 1 or got[236:240] != b"\x63\x82\x53\x63":
                continue
            options, at = {}, 240
            while at + 1 < len(got) and got[at] != 255:
                if got[at] == 0:
                    at += 1
                    continue
                options[got[at]] = got[at + 2 : at + 2 + got[at + 1]]
                at += 2 + got[at + 1]
            kind = {1: 2, 3: 5}.get(options.get(53, b"\0")[0])
            if kind is None:
                continue
            here, there = socket.inet_aton(HERE), socket.inet_aton(THERE)
            head = bytes([2, 1, 6, 0]) + got[4:8] + b"\0\0" + got[10:12] + b"\0" * 4 + there + here + b"\0" * 4 + got[28:44] + b"\0" * 192
            said = [(53, bytes([kind])), (54, here), (51, struct.pack(">I", 3600)), (1, socket.inet_aton("255.255.255.0"))]
            self.s.sendto(head + got[236:240] + b"".join(bytes([n, len(v)]) + v for n, v in said) + b"\xff", ("255.255.255.255", 68))
            if kind == 5:
                self.given.append(got[28:34].hex(":"))


class Transfers:
    """5001 gives as many bytes as it is asked for, and 5002 takes them until the end."""

    def __init__(self, size):
        self.data = os.urandom(size)
        self.took, self.gave, self.bell = [], [], threading.Condition()
        for port, what in ((5001, self.give), (5002, self.take)):
            s = socket.create_server((HERE, port), backlog=8)
            threading.Thread(target=self.serve, args=(s, what), daemon=True).start()

    def serve(self, s, what):
        while True:
            c, _ = s.accept()
            threading.Thread(target=self.one, args=(c, what), daemon=True).start()

    def one(self, c, what):
        try:
            with c:
                what(c)
        except OSError as e:
            print(f"a transfer broke: {e}", flush=True)

    def give(self, c):
        n = int(c.makefile("r").readline())
        began = time.monotonic()
        for at in range(0, n, 65536):
            c.sendall(memoryview(self.data)[at : min(at + 65536, n)])
            self.now = at
        c.shutdown(socket.SHUT_WR)
        while c.recv(4096):
            pass
        self.gave.append((n, time.monotonic() - began))

    def take(self, c):
        h, n, began = hashlib.sha256(), 0, time.monotonic()
        while got := c.recv(1 << 18):
            h.update(got)
            n += len(got)
        with self.bell:
            self.took.append((h.hexdigest(), n, time.monotonic() - began))
            self.bell.notify_all()

    def sum(self, n):
        return hashlib.sha256(memoryview(self.data)[:n]).hexdigest()

    def last_taken(self, before):
        with self.bell:
            assert self.bell.wait_for(lambda: len(self.took) > before, 60), "what the guest gave did not end"
            return self.took[-1]


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        for _ in range(500):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.02)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, name, /, **arguments):
        self.f.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
        self.f.flush()
        while True:
            got = json.loads(self.f.readline() or '{"error": "it ended"}')
            assert "error" not in got, (name, got)
            if "return" in got:
                return got["return"]


class Try:
    def __init__(self, a, name, start, at, dhcp, transfers):
        self.a, self.name, self.at, self.dhcp, self.t = a, name, at, dhcp, transfers
        self.card, self.driver, self.knows, part = CARDS[name]
        self.size = a.size // part
        self.start_with, self.out, self.starts, self.said = start, f"{a.out}/{name}", 0, {}
        os.makedirs(self.out, exist_ok=True)

    def note(self, what, value):
        self.said[what] = value
        print(f"{self.name}: {what}: {value}", flush=True)

    def begin(self, more=()):
        for n in ("serial", "qmp"):
            if os.path.exists(f"{self.at}/{n}"):
                os.remove(f"{self.at}/{n}")
        args = [self.a.engine, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1024", "-nodefaults", "-display", "none", *self.start_with()]
        args += ["-drive", f"file={self.at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0"]
        args += ["-netdev", f"tap,id=net0,ifname={TAP},script=no,downscript=no{getattr(self.a, 'outside', '')}", "-device", f"{self.card}{getattr(self.a, 'more', '')},netdev=net0,mac=52:54:00:77:00:01,id=card0"]
        args += ["-serial", f"unix:{self.at}/serial,server=on,wait=off", "-qmp", f"unix:{self.at}/qmp,server=on,wait=off", *more]
        self.starts += 1
        with open(f"{self.out}/order-{self.starts}.txt", "w") as f:
            f.write(" ".join(args) + "\n")
        self.p = subprocess.Popen(args, stderr=open(f"{self.out}/engine-{self.starts}.txt", "w"))
        self.serial = debian.Serial(f"{self.at}/serial", time.monotonic(), f"{self.out}/serial-{self.starts}.txt")
        self.qmp = Qmp(f"{self.at}/qmp")

    def enter(self):
        self.serial.until(debian.LOGIN, 300)
        self.serial.s.sendall(b"root\n")
        self.serial.until(debian.PROMPT, 60)
        self.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'; dmesg -n 4")

    def ask(self, order, limit=60):
        return self.serial.ask(order, limit)

    def address(self):
        """Its name, once it has the address that the server gives."""
        self.ask("udevadm settle; [ -d /sys/module/ne ] || modprobe ne io=0x300 irq=9 2>/dev/null" if self.card == "ne2k_isa" else "udevadm settle")
        names = self.ask("ls /sys/class/net").split()
        names = [n for n in names if n not in ("lo", "sit0")]
        if not names:
            return None
        n = names[0]
        given = len(self.dhcp.given)
        for seconds in range(60):
            if f"inet {THERE}/" in self.ask(f"ip -4 -o addr show dev {n}"):
                return n
            if seconds == 25:
                # The image asks only by some names.
                self.note("asks by itself", "no")
                self.ask(f"mkdir -p /run/systemd/network; printf '[Match]\\nName={n}\\n[Network]\\nDHCP=ipv4\\n' >/run/systemd/network/01-try.network; networkctl reload; networkctl up {n}")
            time.sleep(1)
        raise AssertionError(f"no address; the server gave {len(self.dhcp.given) - given} meanwhile. {self.ask(f'ip -s addr show dev {n}; networkctl status {n} --no-pager | tail -20')}")

    def takes(self, size, limit=200):
        before = len(self.t.gave)
        got = self.ask(f"exec 3<>/dev/tcp/{HERE}/5001; echo {size} >&3; sha256sum <&3; exec 3>&-", limit)
        assert self.t.sum(size) in got, f"it took {size} bytes with another sum: {got[-500:]}"
        assert self.wait(lambda: len(self.t.gave) > before, 10), "what the guest took did not end here"
        return self.t.gave[-1][1]

    def gives(self, size):
        before = len(self.t.took)
        got = self.ask(f"head -c {size} /dev/urandom >/dev/shm/up; sha256sum /dev/shm/up; cat /dev/shm/up >/dev/tcp/{HERE}/5002; rm /dev/shm/up", 600)
        its, n, seconds = self.t.last_taken(before)
        assert n == size and its in got, f"it gave {n} of {size} bytes: {its}, {got[-500:]}"
        return seconds

    def reaches(self, limit=5):
        return "yes" in self.ask(f"timeout {limit} bash -c 'exec 3<>/dev/tcp/{HERE}/5001; echo 1 >&3; head -c 1 <&3 | wc -c' | grep -q 1 && echo yes || echo no", limit + 20)

    def cable(self, n):
        self.qmp("set_link", name="net0", up=False)
        carrier = lambda: self.ask(f"cat /sys/class/net/{n}/carrier")[-1:]
        if self.knows:
            assert self.wait(lambda: carrier() == "0", 15), "it does not see that its cable is gone"
        assert not self.reaches(4), "something goes through without a cable"
        self.qmp("set_link", name="net0", up=True)
        if self.knows:
            assert self.wait(lambda: carrier() == "1", 15), "it does not see that its cable is back"
        assert self.wait(self.reaches, 60), "nothing goes through after its cable is back"

    def wait(self, what, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if what():
                return True
            time.sleep(0.5)
        return False

    def ahead(self):
        """How far the clock of the guest is ahead of the one of this computer, in seconds: as well as the serial port lets it be known."""
        best = None
        for _ in range(8):
            a = time.time()
            got = float(re.search(r"\d+\.\d+", self.ask("date +%s.%N"))[0])
            b = time.time()
            if best is None or b - a < best[0]:
                best = (b - a, got - (a + b) / 2)
        return best[1]

    def move(self):
        size = len(self.t.data) if self.size == self.a.size else self.size
        ahead = self.ahead()
        self.t.now = 0
        self.serial.s.sendall(f"(exec 3<>/dev/tcp/{HERE}/5001; echo {size} >&3; sha256sum <&3 >/root/sum; echo done >>/root/sum) & :\n".encode())
        self.serial.until(debian.PROMPT, 30)
        assert self.wait(lambda: self.t.now > size // 5, 120), "the transfer before the move does not go on"
        at = self.t.now
        file = f"{self.at}/machine"
        began = time.monotonic()
        self.qmp("migrate", uri=f"file:{file}")
        while (now := self.qmp("query-migrate"))["status"] not in ("completed", "failed"):
            time.sleep(0.05)
        assert now["status"] == "completed", now
        assert self.qmp("query-status")["status"] == "postmigrate"
        self.qmp("quit")
        assert self.p.wait(60) == 0
        self.begin(["-incoming", f"file:{file}"])
        while self.qmp("query-status")["status"] != "running":
            time.sleep(0.02)
        self.note("stopped while it moved, ms, by a file of MiB", (round((time.monotonic() - began) * 1000), os.path.getsize(file) >> 20))
        self.note("moved after so many of so many bytes", (at, size))
        os.remove(file)
        # Its console answers with the same shell.
        self.ask("")
        assert self.wait(lambda: "done" in self.ask("cat /root/sum"), 600), "the transfer did not end after the move"
        assert self.t.sum(size) in self.ask("cat /root/sum; rm /root/sum"), "it ended with another sum"
        self.note("the clock of the guest jumped, s", round(self.ahead() - ahead, 3))

    def whole(self):
        disk = f"{self.at}/disk.qcow2"
        if os.path.exists(disk):
            os.remove(disk)
        sh(self.a.img, "create", "-f", "qcow2", "-b", self.a.image, "-F", "qcow2", disk)
        self.begin()
        self.enter()
        n = self.address()
        if n is None:
            self.note("driver", "the kernel of Debian has none for it")
            self.note("devices", self.ask("cat /sys/bus/pci/devices/*/modalias; ls /lib/modules/$(uname -r)/kernel/drivers/net/ethernet/8390 2>/dev/null; dmesg | grep -iE 'e100|firmware' | tail -5"))
            self.end()
            return
        self.note("driver", self.ask(f"basename $(readlink /sys/class/net/{n}/device/driver)"))
        self.steps = [
            ("takes", lambda: self.note("takes, Mbit/s", round(self.size * 8e-6 / self.takes(self.size)))), ("gives", lambda: self.note("gives, Mbit/s", round(self.size * 8e-6 / self.gives(self.size)))), ("cable", lambda: self.cable(n)), ("move", self.move),
            *([("functions", lambda: self.functions(n))] if self.name == "igb" else []), ("after the move", lambda: (self.takes(self.size // 10), self.gives(self.size // 10), self.cable(n))), ("restart", self.restart), ("counts", lambda: self.counts(n)),
        ]
        for what, step in self.steps:
            step()
            self.said[what] = "good"
        self.end()

    def functions(self, n):
        """Its virtual functions, each one in a network of its own: they reach this computer and each other through the switch of the card, and they go away again."""
        where = self.ask(f"readlink -f /sys/class/net/{n}/device").splitlines()[-1]
        assert "failed" not in self.ask(f"echo 2 >{where}/sriov_numvfs || echo failed; udevadm settle"), self.ask("dmesg | tail -20")
        found = lambda: self.ask(f"for v in 0 1; do basename $(readlink {where}/virtfn$v/driver) $(ls {where}/virtfn$v/net); done").split()
        assert self.wait(lambda: len(found()) == 2, 20), (found(), self.ask("dmesg | tail -20"))
        self.note("drivers of its functions", self.ask(f"for v in 0 1; do basename $(readlink {where}/virtfn$v/driver); done").split())
        for v in (0, 1):
            self.ask(f"i=$(ls {where}/virtfn{v}/net); ip netns add f{v}; ip link set $i netns f{v}; ip -n f{v} addr add {HERE[:-1]}{v + 3}/24 dev $i; ip -n f{v} link set $i up")
        size = self.size // 10
        for v in (0, 1):
            got = self.ask(f"sleep 3; ip netns exec f{v} bash -c 'exec 3<>/dev/tcp/{HERE}/5001; echo {size} >&3; sha256sum <&3'", 200)
            assert self.t.sum(size) in got, f"its function {v} took {size} bytes with another sum: {got[-500:]} {self.ask(f'ip netns exec f{v} ip -s addr')}"
        for to in (HERE[:-1] + "4", THERE):
            assert ", 0% packet loss" in self.ask(f"ip netns exec f0 ping -c 5 -i 0.2 -W 2 {to}"), f"a function does not reach {to}"
        assert "failed" not in self.ask(f"ip netns del f0; ip netns del f1; echo 0 >{where}/sriov_numvfs || echo failed; udevadm settle")
        assert "0" == self.ask(f"ls -d {where}/virtfn* 2>/dev/null | wc -l").split()[-1], "its functions are still there"
        self.takes(size)

    def restart(self):
        self.serial.s.sendall(b"reboot\n")
        self.enter()
        assert self.address(), "without a card after the restart"
        self.takes(self.size // 10)
        self.gives(self.size // 10)

    def counts(self, n):
        """What the driver says that went wrong."""
        bad = self.ask(f"dmesg | grep -E '[Tt]imed out|[Hh]ang$|[Hh]ung|[Rr]eset adapter|BUG|Call Trace' | tail -5; for c in rx_errors tx_errors rx_dropped tx_dropped rx_crc_errors rx_fifo_errors; do v=$(cat /sys/class/net/{n}/statistics/$c); [ $v = 0 ] || echo $c=$v; done")
        self.note("what the driver counts as wrong", bad or "nothing")

    def watch(self):
        """Who uses the processor, and where its processors are, when a guest says nothing more."""

        def used():
            out = {}
            for t in os.listdir(f"/proc/{self.p.pid}/task"):
                with open(f"/proc/{self.p.pid}/task/{t}/stat") as f:
                    name, rest = f.read().split("(", 1)[1].rsplit(")", 1)
                out[f"{name} {t}"] = [int(n) for n in rest.split()[11:13]]
            return out

        before = used()
        time.sleep(1)
        print("in a second, ticks of the program and of the kernel:", {k: [a - b for a, b in zip(v, before.get(k, v))] for k, v in used().items()}, flush=True)
        for order in ("info registers -a", "info network", "info irq", "info lapic"):
            try:
                print(self.qmp("human-monitor-command", **{"command-line": order})[:3000], flush=True)
            except AssertionError as e:
                print(order, str(e)[:200], flush=True)

    def end(self):
        self.serial.s.sendall(b"poweroff\n")
        assert self.p.wait(120) == 0, "it did not end well"
        print(sh(self.a.img, "check", f"{self.at}/disk.qcow2").strip().splitlines()[-1], flush=True)


def with_kernel(a, start, at, dhcp, transfers):
    """The same image with another kernel, and only that one."""
    out, disk = f"{at}/whole.qcow2", f"{at}/disk.qcow2"
    for f in (out, disk):
        if os.path.exists(f):
            os.remove(f)
    sh(a.img, "create", "-f", "qcow2", "-b", a.image, "-F", "qcow2", disk)
    with open(a.kernel, "rb") as f:
        data = f.read()
    s = socket.create_server((HERE, 5004))

    def give():
        with s.accept()[0] as c:
            c.sendall(data)

    threading.Thread(target=give, daemon=True).start()
    one = Try(a, "virtio-net-pci", start, at, dhcp, transfers)
    one.begin()
    one.enter()
    assert one.address(), "no card"
    got = one.ask(f"cat </dev/tcp/{HERE}/5004 >/root/k.deb; sha256sum /root/k.deb", 120)
    assert hashlib.sha256(data).hexdigest() in got, "the package did not arrive whole"
    got = one.ask("rm /boot/vmlinuz-* /boot/initrd.img-*; dpkg -i --force-depends /root/k.deb 2>&1 | tail -15; rm /root/k.deb; ls /boot; sync", 600)
    print(got, flush=True)
    assert "initrd.img-" in got, "it has no first disk"
    one.end()
    os.rename(disk, out)
    a.image = out
    return debian.direct(a.img, out, at)[0]


def tap():
    """Ours alone: what an earlier trial left goes first."""
    subprocess.run(("ip", "link", "del", TAP), stderr=subprocess.DEVNULL)
    sh("ip", "tuntap", "add", "dev", TAP, "mode", "tap", "vnet_hdr")
    sh("ip", "addr", "add", f"{HERE}/24", "dev", TAP)
    sh("ip", "link", "set", TAP, "up")


def main():
    a = argparse.ArgumentParser()
    for n in ("engine", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--cards", default=",".join(CARDS))
    a.add_argument("--size", type=int, default=100_000_000)
    a.add_argument("--kernel", type=os.path.abspath)
    a = a.parse_args()
    at = "/var/tmp/net"
    os.makedirs(at, exist_ok=True)
    os.makedirs(a.out, exist_ok=True)
    start, _ = debian.direct(a.img, a.image, at)
    tap()
    dhcp, transfers = Dhcp(), Transfers(a.size)
    dhcp.start()
    if a.kernel:
        start = with_kernel(a, start, at, dhcp, transfers)
    failed = []
    lines = []
    for name in a.cards.split(","):
        began = time.monotonic()
        print(f"== {name}", flush=True)
        one = Try(a, name, start, at, dhcp, transfers)
        try:
            one.whole()
            line = f"ok   {name}: {one.said.get('driver')}, {round(time.monotonic() - began)} s"
        except BaseException as e:
            if isinstance(e, KeyboardInterrupt):
                raise
            failed.append(name)
            traceback.print_exc(file=sys.stdout)
            line = f"FAIL {name}: after {[s for s in one.said if one.said[s] == 'good']}: {str(e)[:300]!r}"
            for n in range(1, one.starts + 1):
                with open(f"{one.out}/engine-{n}.txt") as f:
                    print(f"the engine said, start {n}:", f.read()[-1500:])
            try:
                if one.p.poll() is None:
                    one.watch()
                print(one.ask("dmesg | tail -30; ip -s link", 20), flush=True)
            except BaseException as e:
                print(f"the guest does not answer: {str(e)[-500:]}")
            if one.p.poll() is None:
                one.p.kill()
                one.p.wait()
        print(line, flush=True)
        lines.append(line + "".join(f"\n        {k}: {v}" for k, v in one.said.items() if v != "good"))
        with open(f"{a.out}/cards.txt", "w") as f:
            f.write("\n".join(lines) + "\n")
    print("\n".join(lines))
    sys.exit(f"failed: {', '.join(failed)}" if failed else 0)


if __name__ == "__main__":
    main()
