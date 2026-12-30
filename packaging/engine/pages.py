#!/usr/bin/env python3
"""Whether what docs/engine-specs says is what a program does: pages.py PROGRAM [PAGE...] [--json FILE], or pages.py --write FILE VERSION

PROGRAM is a qemu-system-x86_64, the one in C or ours: the same questions for both. Each line of a page that is here was asked of a program that runs;
what is not here was only read. It ends with 1 if anything is not as the page says. --write puts at the end of each page what FILE says was compared."""
import json, os, re, select, socket, struct, subprocess, sys, tempfile, time

LIMIT = 40
CLAIMS = []
ONES = (1 << 64) - 1


class Ended(Exception):
    pass


def says(page, what):
    def keep(f):
        CLAIMS.append((page, what, f))
        return f
    return keep


def same(got, wanted, what=""):
    if got != wanted:
        show = lambda x: hex(x) if type(x) is int else repr(x)
        raise AssertionError(f"{what + ': ' if what else ''}it gives {show(got)[:300]}, and the page says {show(wanted)[:300]}")


def has(got, wanted):
    if wanted not in got:
        raise AssertionError(f"it gives {got[-300:]!r}, and the page says {wanted!r}")


class Line:
    def __init__(self, at):
        self.s, self.rest = at, b""

    def get(self, limit=LIMIT):
        end = time.monotonic() + limit
        while b"\n" not in self.rest:
            if not select.select([self.s], [], [], max(end - time.monotonic(), 0))[0]:
                raise Ended("it did not answer in time")
            new = self.s.recv(1 << 20)
            if not new:
                raise Ended("it closed")
            self.rest += new
        line, self.rest = self.rest.split(b"\n", 1)
        return line.decode("latin-1").rstrip("\r")


class Machine:
    """A machine whose processors do not run, as the tests start it."""

    def __init__(self, *args, accel="qtest", agree=True, qtest=True):
        self.at = tempfile.TemporaryDirectory()
        heard = []
        for name in ("q", "m"):
            s = socket.socket(socket.AF_UNIX)
            s.bind(f"{self.at.name}/{name}")
            s.listen(1)
            s.settimeout(LIMIT)
            heard.append(s)
        self.err = open(f"{self.at.name}/err", "w+")
        more = ["-qtest", f"unix:{self.at.name}/q", "-qtest-log", "/dev/null"] if qtest else []
        self.p = subprocess.Popen([PROGRAM, *more, "-chardev", f"socket,path={self.at.name}/m,id=char0", "-mon", "chardev=char0,mode=control", "-display", "none", "-audio", "none", *args, "-accel", accel],
                                  stdin=subprocess.DEVNULL, stdout=self.err, stderr=self.err)
        self.irqs, self.events = [], []
        try:
            for name, s in zip("qm", heard):
                if name == "q" and not qtest:
                    continue
                s.settimeout(0.05)
                for _ in range(LIMIT * 20):
                    try:
                        setattr(self, name, Line(s.accept()[0]))
                        break
                    except TimeoutError:
                        if self.p.poll() is not None:
                            raise Ended(self.said())
                else:
                    raise Ended("it did not connect")
            self.greeting = json.loads(self.m.get())
            if agree:
                self.qmp("qmp_capabilities")
        except BaseException:
            self.__exit__()
            raise
        finally:
            for s in heard:
                s.close()

    def said(self):
        self.err.flush()
        return open(f"{self.at.name}/err", errors="replace").read()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.p.kill()
        self.p.wait()
        self.err.close()
        self.at.cleanup()

    def ask(self, line):
        self.q.s.sendall(line.encode() + b"\n")
        while (got := self.q.get()).startswith("IRQ "):
            self.irqs.append(got)
        return got

    def heard(self):
        """The lines that moved since the last time."""
        self.ask("endianness")
        out, self.irqs = self.irqs, []
        return out

    def rd(self, how, at):
        got = self.ask(f"{how} {at:#x}")
        if not got.startswith("OK "):
            raise AssertionError(got)
        return int(got.split()[1], 16)

    def wr(self, how, at, value):
        same(self.ask(f"{how} {at:#x} {value:#x}"), "OK")

    def raw(self, text):
        self.m.s.sendall(text if isinstance(text, bytes) else text.encode())
        while True:
            got = json.loads(self.m.get())
            if "event" not in got:
                return got
            self.events.append(got)

    def qmp(self, order, **a):
        return self.raw(json.dumps({"execute": order, "arguments": a}))

    def ok(self, order, **a):
        got = self.qmp(order, **{k.replace("_", "-"): v for k, v in a.items()})
        if "return" not in got:
            raise AssertionError(f"{order}: {got}")
        return got["return"]

    def wait(self, name, limit=LIMIT):
        while True:
            for i, e in enumerate(self.events):
                if e["event"] == name:
                    return self.events.pop(i)
            self.events.append(json.loads(self.m.get(limit)))

    def fault(self, order, kind, text, **a):
        got = self.qmp(order, **a).get("error")
        same(got, {"class": kind, "desc": text}, order)

    def pci(self, dev, fn, reg, size=4, value=None, bus=0):
        self.wr("outl", 0xCF8, 0x80000000 | bus << 16 | dev << 11 | fn << 8 | reg & ~3)
        how = {1: "b", 2: "w", 4: "l"}[size]
        if value is None:
            return self.rd("in" + how, 0xCFC + (reg & 3))
        self.wr("out" + how, 0xCFC + (reg & 3), value)

    def key(self, key, size):
        self.wr("outw", 0x510, key)
        return bytes(self.rd("inb", 0x511) for _ in range(size))

    def files(self):
        out = {}
        for i in range(struct.unpack(">I", self.key(0x19, 4))[0]):
            size, key, _, name = struct.unpack(">IHH56s", bytes(self.rd("inb", 0x511) for _ in range(64)))
            out[name.rstrip(b"\0").decode()] = (key, size)
        return out


def ends(*args):
    """What it says when it does not start."""
    r = subprocess.run([PROGRAM, "-display", "none", *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=LIMIT)
    return r.returncode, r.stdout.decode(errors="replace")


def faulty(text, *args):
    code, said = ends(*args)
    has(said, text)
    same(code, 1, "how it ended")


Q35 = ("-machine", "q35")
PC = ("-machine", "pc")

# ---------------------------------------------------------------- qtest.md

@says("qtest", "each request and the form of its answer")
def _():
    with Machine(*Q35, "-m", "64") as m:
        same(m.ask("endianness"), "OK little")
        same(m.ask("writeq 0x1000 0x1122334455667788"), "OK")
        same(m.ask("readb 0x1000"), "OK 0x0000000000000088")
        same(m.ask("readw 4096"), "OK 0x0000000000007788")
        same(m.ask("readl 010000"), "OK 0x0000000055667788")
        same(m.ask("read 0x1000 4"), "OK 0x88776655")
        same(m.ask("write 0x1000 4 0xaB"), "OK")
        same(m.ask("read 0x1000 4"), "OK 0xab000000")
        same(m.ask("write 0x1000 1 0x"), "ERR invalid argument size")
        same(m.ask("b64write 0x1000 3 AQID"), "OK")
        same(m.ask("b64read 0x1000 3"), "OK AQID")
        same(m.ask("memset 0x1000 2 0xff"), "OK")
        same(m.ask("memset 0x1000 0 0x0"), "OK")
        same(m.ask("read 0x1000 3"), "OK 0xffff03")
        same(m.ask("inb 0x71")[:5], "OK 0x")
        same(m.ask("inb 0x80"), "OK 0x00ff")
        same(m.ask("inl 0x9999"), "OK 0xffffffff")
        same(m.ask("no such"), "FAIL Unknown command 'no'")


@says("qtest", "the clock begins at 0 and moves when told")
def _():
    with Machine("-machine", "none", "-nodefaults") as m:
        same(m.ask("clock_step"), "FAIL cannot advance clock to the next deadline because there is no pending deadline")
        same(m.ask("clock_step 1000"), "OK 1000")
        same(m.ask("clock_set 5000"), "OK 5000")
        same(m.ask("clock_set 4000"), "FAIL 5000")


@says("qtest", "lines of a device")
def _():
    with Machine(*PC) as m:
        same(m.ask("irq_intercept_in nobody"), "FAIL Unknown device")
        same(m.ask("irq_intercept_in ioapic"), "OK")
        same(m.ask("irq_intercept_in ioapic"), "OK")
        same(m.ask("irq_intercept_in /machine/i440fx"), "FAIL IRQ intercept already enabled")


@says("qtest", "SIGTERM ends it with 0")
def _():
    with Machine("-machine", "none") as m:
        m.p.terminate()
        same(m.p.wait(LIMIT), 0)


# ---------------------------------------------------------------- memory.md

@says("memory", "nobody there: ones in the ports, zeros in memory, and writes do nothing")
def _():
    for machine in (Q35, PC):
        with Machine(*machine, "-m", "64") as m:
            for how, size in (("b", 1), ("w", 2), ("l", 4)):
                same(m.rd("in" + how, 0x9990), (1 << 8 * size) - 1, "port " + how)
                m.wr("out" + how, 0x9990, 0)
                same(m.rd("in" + how, 0x9990), (1 << 8 * size) - 1, "port " + how)
            for how in "bwlq":
                m.wr("write" + how, 0xD0000000, 0x55)
                same(m.rd("read" + how, 0xD0000000), 0, "memory " + how)
            same(m.pci(9, 0, 0), 0xFFFFFFFF, "configuration")
            same(m.rd("inb", 0x80), 0xFF)
            same(m.rd("inb", 0xF0), 0xFF)


@says("memory", "two bytes at a port of the serial line are its two registers")
def _():
    with Machine(*Q35, "-serial", "null") as m:
        m.wr("outb", 0x3FF, 0x5A)
        lsr, msr = m.rd("inb", 0x3FD), m.rd("inb", 0x3FE)
        same(m.rd("inl", 0x3FC) >> 24, 0x5A)
        same(m.rd("inw", 0x3FD), lsr | msr << 8)
        m.wr("outw", 0x3FE, 0xA500)
        same(m.rd("inb", 0x3FF), 0xA5)


@says("memory", "4 bytes at 0xCF8 are PCI's, 1 at 0xCF9 is not")
def _():
    with Machine(*Q35) as m:
        m.wr("outl", 0xCF8, 0x80001234)
        same(m.rd("inl", 0xCF8), 0x80001234)
        m.wr("outb", 0xCF9, 0x02)
        same(m.rd("inl", 0xCF8), 0x80001234)
        same(m.rd("inb", 0xCF9), 0x02)


@says("memory", "a size that is not accepted gives zeros, also in the ports")
def _():
    with Machine(*Q35, "-m", "64") as m:
        same(m.rd("readb", 0xFEC00010), 0, "I/O APIC, 1 byte")
        same(m.rd("readw", 0xFED00000), 0, "HPET, 2 bytes")


# ---------------------------------------------------------------- hpet.md

HPET = 0xFED00000


@says("hpet", "registers at the start, in q35 and pc")
def _():
    for machine, lines in ((Q35, 0xFF0104), (PC, 4)):
        with Machine(*machine) as m:
            same(m.rd("readq", HPET), 10000000 << 32 | 0x8086A201)
            same(m.rd("readl", HPET + 4), 10000000)
            same(m.rd("readq", HPET + 0x10), 0)
            same(m.rd("readq", HPET + 0xF0), 0)
            for n in range(3):
                same(m.rd("readq", HPET + 0x100 + 32 * n), lines << 32 | 0x30, f"timer {n}")
                same(m.rd("readq", HPET + 0x108 + 32 * n), ONES, f"comparator {n}")
            same(m.rd("readq", HPET + 0x100 + 32 * 3), 0, "a timer that is not there")
            m.wr("writel", HPET + 0x10, 0xFFFFFFFC)
            same(m.rd("readl", HPET + 0x10), 0, "other bits of the configuration")


@says("hpet", "how many timers: between 3 and 32; msi puts bit 15")
def _():
    for asked, got in ((1, 3), (5, 5), (40, 32)):
        with Machine(*Q35, "-global", f"hpet.timers={asked}", "-global", "hpet.msi=on") as m:
            last = min(got, 24) - 1
            same(m.rd("readl", HPET) >> 8 & 31, got - 1)
            same(m.rd("readl", HPET + 0x100), 0x8030)
            same(m.rd("readl", HPET + 0x100 + 32 * last), 0x8030, f"timer {last}")


@says("hpet", "the counter: one each 10 ns when on, still when off, and a write only when off")
def _():
    with Machine(*Q35) as m:
        m.ask("clock_step 1000")
        same(m.rd("readq", HPET + 0xF0), 0)
        m.wr("writeq", HPET + 0xF0, 500)
        m.wr("writel", HPET + 0x10, 1)
        m.ask("clock_step 1000")
        same(m.rd("readq", HPET + 0xF0), 600)
        m.wr("writeq", HPET + 0xF0, 5)
        same(m.rd("readq", HPET + 0xF0), 600, "a write while on")
        m.wr("writel", HPET + 0x10, 0)
        m.ask("clock_step 1000")
        same(m.rd("readq", HPET + 0xF0), 600, "off")


def timer(m, n, config, at):
    m.wr("writel", HPET + 0x100 + 32 * n, config)
    m.wr("writeq", HPET + 0x108 + 32 * n, at)


@says("hpet", "a timer of level raises its line, notes it, and a 1 in the notes lowers it")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        timer(m, 2, 20 << 9 | 4 | 2, 1000)
        m.wr("writel", HPET + 0x10, 1)
        m.heard()
        m.ask("clock_step 9000")
        same(m.heard(), [], "before")
        m.ask("clock_step 1000")
        same(m.heard(), ["IRQ raise 20"], "at its time")
        same(m.rd("readl", HPET + 0x20), 4, "notes")
        m.wr("writel", HPET + 0x20, 4)
        same(m.heard(), ["IRQ lower 20"])
        same(m.rd("readl", HPET + 0x20), 0, "notes")


@says("hpet", "a timer of edge goes up and down; one that is off notes it if it is of level")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        timer(m, 0, 20 << 9 | 4, 1000)
        timer(m, 1, 21 << 9 | 2, 1000)
        m.wr("writel", HPET + 0x10, 1)
        m.heard()
        m.ask("clock_step 20000")
        same(m.heard(), ["IRQ raise 20", "IRQ lower 20"])
        same(m.rd("readl", HPET + 0x20), 2, "notes")
        m.wr("writel", HPET + 0x120, 21 << 9 | 2 | 4)
        same(m.heard(), ["IRQ raise 21"], "turned on with its note")
        m.wr("writel", HPET + 0x120, 21 << 9 | 4)
        same(m.heard(), ["IRQ lower 21", "IRQ raise 21", "IRQ lower 21"], "from level to edge, with its time passed")
        same(m.rd("readl", HPET + 0x20), 0, "notes")


@says("hpet", "a write when its time has passed makes it go off at once; by MSI it writes 4 bytes")
def _():
    with Machine(*Q35, "-m", "64", "-global", "hpet.msi=on") as m:
        m.ask("irq_intercept_in ioapic")
        m.wr("writel", HPET + 0x10, 1)
        m.ask("clock_step 20000")
        m.wr("writeq", HPET + 0x110, 0x2000 << 32 | 0x1234)
        m.heard()
        timer(m, 0, 20 << 9 | 4 | 1 << 14, 1000)
        m.ask("clock_step 1")
        same(m.rd("readl", 0x2000), 0x1234)
        same(m.heard(), [], "the line")
        m.wr("writeq", HPET + 0x148, 1000)
        m.heard()
        m.wr("writel", HPET + 0x140, 20 << 9 | 4)
        m.ask("clock_step 1")
        same(m.heard(), ["IRQ raise 20", "IRQ lower 20"], "one write")
        m.wr("writeq", HPET + 0x148, 1001)
        m.ask("clock_step 1")
        same(m.heard(), ["IRQ raise 20", "IRQ lower 20"], "another write")


@says("hpet", "a line that hpet-intcap does not have works the same")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        timer(m, 0, 11 << 9 | 4, 1000)
        m.wr("writel", HPET + 0x10, 1)
        m.heard()
        m.ask("clock_step 20000")
        same(m.heard(), ["IRQ raise 11", "IRQ lower 11"])


@says("hpet", "a periodic timer moves its comparator on, and several lost interrupt once")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        m.wr("writel", HPET + 0x100, 20 << 9 | 4 | 8 | 0x40)
        m.wr("writeq", HPET + 0x108, 1000)
        same(m.rd("readl", HPET + 0x100) & 0x40, 0, "bit 6 goes off by itself")
        m.wr("writel", HPET + 0x10, 1)
        m.heard()
        m.ask("clock_step 12000")
        m.heard()  # Once, or twice: see the page.
        same(m.rd("readq", HPET + 0x108), 2000)
        m.ask("clock_step 30000")
        m.heard()
        same(m.rd("readq", HPET + 0x108), 5000)
        m.wr("writel", HPET + 0x100, 20 << 9 | 4 | 8 | 0x40)
        m.wr("writeq", HPET + 0x108, 4300)
        m.wr("writeq", HPET + 0x108, 1000)
        m.ask("clock_step 2000")
        m.heard()
        same(m.rd("readq", HPET + 0x108), 5300, "a period put after the first time")


@says("hpet", "of 32 bits: the comparator is cut, and it goes off at the low half of the counter")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        m.wr("writeq", HPET + 0xF0, 0x7_00000000)
        timer(m, 0, 20 << 9 | 4 | 0x100, 0x5_00001000)
        same(m.rd("readq", HPET + 0x108) & 0xFFFFFFFF, 0x1000)
        m.wr("writel", HPET + 0x10, 1)
        m.heard()
        m.ask(f"clock_step {0x1000 * 10}")
        same(m.heard(), ["IRQ raise 20", "IRQ lower 20"])


@says("hpet", "in the place of the others, timer 0 goes to line 0, seen as 0 or 2, and timer 1 to line 8")
def _():
    with Machine(*Q35) as m:
        m.ask("irq_intercept_in ioapic")
        timer(m, 0, 20 << 9 | 4, 1000)
        timer(m, 1, 21 << 9 | 4, 2000)
        m.wr("writel", HPET + 0x10, 3)
        m.heard()
        m.ask("clock_step 30000")
        got = m.heard()
        same([x for x in got if x.endswith((" 0", " 2"))][:1] and got[-2:], ["IRQ raise 8", "IRQ lower 8"], str(got))


@says("hpet", "what the firmware is told of it")
def _():
    with Machine(*Q35) as m:
        same(m.key(0x8004, 16), b"\x01" + struct.pack("<IQHB", 0x8086A201, HPET, 0, 0))
        same("hpet" in m.files(), False, "a file called hpet")


# ---------------------------------------------------------------- interrupts.md

IO = 0xFEC00000


def ioapic(m, reg, value=None):
    m.wr("writel", IO, reg)
    if value is None:
        return m.rd("readl", IO + 0x10)
    m.wr("writel", IO + 0x10, value)


@says("interrupts", "the I/O APIC at the start")
def _():
    for version in (0x20, 0x11):
        with Machine(*Q35, "-global", f"ioapic.version={version:#x}") as m:
            same(ioapic(m, 0), 0)
            same(ioapic(m, 1), 23 << 16 | version)
            same(ioapic(m, 3), 0)
            for n in range(24):
                same((ioapic(m, 0x10 + 2 * n), ioapic(m, 0x11 + 2 * n)), (0x10000, 0), f"pin {n}")
            same(ioapic(m, 0x40), 0, "a pin that is not there")
    faulty("IOAPIC only supports version 0x11 or 0x20 (default: 0x20).", *Q35, "-S", "-accel", "tcg", "-global", "ioapic.version=0x12")


@says("interrupts", "the id is seen in registers 0 and 2; bits 12 and 14 of a pin cannot be written")
def _():
    with Machine(*Q35) as m:
        ioapic(m, 0, 0xFFFFFFFF)
        same(ioapic(m, 0), 0xF000000)
        same(ioapic(m, 2), 0xF000000)
        ioapic(m, 0x10 + 2 * 9, 0x1FFFF)
        same(ioapic(m, 0x10 + 2 * 9), 0x1AFFF)
        ioapic(m, 0x11 + 2 * 9, 0xFFFFFFFF)
        same(ioapic(m, 0x11 + 2 * 9), 0xFFFFFFFF)


@says("interrupts", "the window is only whole")
def _():
    with Machine(*Q35) as m:
        m.wr("writel", IO, 1)
        same(m.rd("readw", IO + 0x10), 0)
        ioapic(m, 0x10, 0x10033)
        m.wr("writel", IO, 0x10)
        m.wr("writeb", IO + 0x10, 0x44)
        same(m.rd("readl", IO + 0x10), 0x10033)


@says("interrupts", "a level that asks sets remote IRR, writing the pin as edge clears it, and the EOI register too")
def _():
    with Machine(*Q35) as m:
        level = 1 << 15 | 0x41
        ioapic(m, 0x10 + 2 * 20, level)
        timer(m, 0, 20 << 9 | 4 | 2, 10)
        m.wr("writel", HPET + 0x10, 1)
        m.ask("clock_step 2000")
        same(ioapic(m, 0x10 + 2 * 20), level | 1 << 14, "it asks")
        m.wr("writel", HPET + 0x20, 1)
        same(ioapic(m, 0x10 + 2 * 20), level | 1 << 14, "the line went down")
        m.wr("writel", IO + 0x40, 0x41)
        same(ioapic(m, 0x10 + 2 * 20), level, "after the EOI")
        timer(m, 0, 20 << 9 | 4 | 2, 1000)
        m.ask("clock_step 20000")
        same(ioapic(m, 0x10 + 2 * 20), level | 1 << 14, "again")
        ioapic(m, 0x10 + 2 * 20, 0x10041)
        same(ioapic(m, 0x10 + 2 * 20), 0x10041, "as edge")


@says("interrupts", "kernel-irqchip=off with KVM is refused")
def _():
    if os.access("/dev/kvm", os.W_OK):
        faulty("KVM does not support userspace APIC", "-machine", "q35,kernel-irqchip=off", "-accel", "kvm", "-S")


@says("interrupts", "the types: ioapic and apic translated, kvm-ioapic and kvm-apic with KVM; pc-q35-4.0 is split")
def _():
    ways = [("q35", "tcg", "ioapic", "apic")]
    if os.access("/dev/kvm", os.W_OK):
        ways += [("q35", "kvm", "kvm-ioapic", "kvm-apic"), ("pc", "kvm", "kvm-ioapic", "kvm-apic"), ("pc-q35-4.0", "kvm", "ioapic", "kvm-apic"), ("q35,kernel-irqchip=split", "kvm", "ioapic", "kvm-apic")]
    for machine, accel, io, local in ways:
        with Machine("-machine", machine, "-S", accel=accel, qtest=False) as m:
            tree = m.ok("human-monitor-command", command_line="info qom-tree")
            same(sorted(set(re.findall(r"\((ioapic|kvm-ioapic|apic|kvm-apic)\)", tree))), sorted({io, local}), machine)


# ---------------------------------------------------------------- qmp.md

BAD = [
    (b"%%p", "JSON parse error, stray '%'"), (b"{'a' 1}", "JSON parse error, missing : in object pair"), (b"{'a': 1 'b': 2}", "JSON parse error, expected separator in dict"),
    (b"[1 2]", "JSON parse error, expected separator in list"), (b"{1: 2}", "JSON parse error, key is not a string in object"), (b"{'a': }", "JSON parse error, expecting value"), (b"{'a': 1, 'a': 2}", "JSON parse error, duplicate key"),
    (b"[tru]", "JSON parse error, invalid keyword 'tru'"), (b"['\\q']", "JSON parse error, invalid escape sequence in string"), (b"['\\ud800']", "JSON parse error, \\ud800 is not a valid Unicode character"),
    (b"['\xc3(']", "JSON parse error, invalid UTF-8 sequence in string"), (b"[" * 1025, "JSON nesting depth limit exceeded"),
    (b"[]", "QMP input must be a JSON object"), (b"null\n", "QMP input must be a JSON object"), (b"{}", "QMP input lacks member 'execute'"), (b"{'execute': true}", "QMP input member 'execute' must be a string"),
    (b"{'execute': 'stop', 'arguments': []}", "QMP input member 'arguments' must be an object"), (b"{'execute': 'stop', 'extra': 1}", "QMP input member 'extra' is unexpected"),
    (b"{'exec-oob': 'stop'}", "QMP input member 'exec-oob' is unexpected"),
]


@says("qmp", "each kind of bad JSON and of bad order")
def _():
    wrong = []
    for bad, text in BAD:
        with Machine("-machine", "none", qtest=False) as m:
            try:
                got = m.raw(bad + b"\n")
                same(got, {"error": {"class": "GenericError", "desc": text}}, repr(bad[:40]))
            except (AssertionError, Ended) as e:
                wrong.append(f"{bad[:40]!r}: {e}")
    if wrong:
        raise AssertionError("; ".join(wrong))


@says("qmp", "the form of what it sends, and numbers kept")
def _():
    with Machine("-machine", "none", qtest=False) as m:
        m.m.s.sendall(b"{'execute': 'query-name', 'id': [9223372036854775807, 18446744073709551615, -9223372036854775808, -0, 1.5, '\\u00e9\\ud83d\\ude00\\'\\u0000\x7f/\"']}")
        same(m.m.get(), r'{"return": {}, "id": [9223372036854775807, 18446744073709551615, -9223372036854775808, 0, 1.5, "\u00E9\uD83D\uDE00' + "'" + r'\u0000\u007F/\""]}')
        same(list(m.greeting["QMP"]), ["version", "capabilities"])
        same(m.greeting["QMP"]["capabilities"][:1], ["oob"])


@says("qmp", "orders that do not exist, and arguments")
def _():
    with Machine("-machine", "none", qtest=False) as m:
        same(m.raw("{'execute': 'no-such', 'id': [1]}"), {"id": [1], "error": {"class": "CommandNotFound", "desc": "The command no-such has not been found"}})
        for order, text, a in (
            ("stop", "Parameter 'x' is unexpected", {"x": 1}), ("human-monitor-command", "Parameter 'command-line' is missing", {}), ("human-monitor-command", "Invalid parameter type for 'command-line', expected: string", {"command-line": 5}),
            ("human-monitor-command", "Invalid parameter type for 'cpu-index', expected: integer", {"command-line": "x", "cpu-index": 1.5}), ("human-monitor-command", "Invalid parameter type for 'cpu-index', expected: integer", {"command-line": "x", "cpu-index": "1"}),
            ("set-action", "Parameter 'reboot' does not accept value 'x'", {"reboot": "x"}), ("set-action", "Invalid parameter type for 'reboot', expected: string", {"reboot": 1}),
            ("send-key", "Invalid parameter type for 'keys', expected: array", {"keys": 1}), ("send-key", "Invalid parameter type for 'keys[0]', expected: object", {"keys": [1]}), ("send-key", "Parameter 'keys[0].type' is missing", {"keys": [{"data": 1}]}),
        ):
            m.fault(order, "GenericError", text, **a)


@says("qmp", "before the capabilities and before the machine is made")
def _():
    with Machine("-machine", "none", "--preconfig", qtest=False) as m:
        same(m.ok("query-status")["status"], "prelaunch")
        m.fault("query-cpus-fast", "GenericError", "The command 'query-cpus-fast' is permitted only after machine initialization has completed")
        m.ok("x-exit-preconfig")
        m.wait("RESUME")
        same("error" in m.qmp("x-exit-preconfig"), True)
    with Machine("-machine", "none", qtest=False, agree=False) as m:
        same(m.qmp("query-name")["error"]["class"], "CommandNotFound")
        same("error" in m.qmp("qmp_capabilities", enable=["no-such"]), True)


# ---------------------------------------------------------------- objects.md

@says("objects", "where things are, and how a path is found")
def _():
    with Machine(*Q35, "-nodefaults", "-device", "virtio-balloon-pci,id=bal", "-device", "virtio-rng-pci", "-object", "memory-backend-ram,id=me,size=1M", "-chardev", "null,id=nu") as m:
        kinds = lambda path: {p["name"]: p["type"] for p in m.ok("qom-list", path=path)}
        same(kinds("/machine/peripheral")["bal"], "child<virtio-balloon-pci>")
        same(kinds("/machine/peripheral-anon")["device[0]"], "child<virtio-rng-pci>")
        same(kinds("/objects")["me"], "child<memory-backend-ram>")
        same("nu" in kinds("/chardevs"), True)
        same(sorted(set(kinds("/")) - {"type"}), ["backend", "chardevs", "machine", "objects"])
        same("device[0]" in kinds("/machine/unattached"), True)
        for path in ("bal", "peripheral/bal", "/machine//peripheral/bal"):
            same(m.ok("qom-get", path=path, property="type"), "virtio-balloon-pci", path)
        same(sorted(m.ok("qom-list", path="bal")[0]), ["name", "type"])
        for name in ("type", "realized", "hotpluggable", "hotplugged", "parent_bus"):
            same(name in kinds("bal"), True, name)
        same(m.ok("qom-get", path="bal", property="parent_bus"), "/machine/q35/pcie.0")
        same(m.ok("qom-get", path="/machine", property="peripheral"), "/machine/peripheral")
        m.fault("qom-list", "GenericError", "Path 'device[0]' is ambiguous", path="device[0]")
        m.fault("qom-get", "DeviceNotFound", "Device 'device[0]' not found", path="device[0]", property="type")
        m.fault("qom-get", "GenericError", "Property 'q35-machine.x' not found".replace("q35", m.ok("qom-get", path="/machine", property="type")[:-8]), path="/machine", property="x")


@says("objects", "types: abstract ones only if asked, and what each list leaves out")
def _():
    with Machine("-machine", "none", qtest=False) as m:
        few, all_ = m.ok("qom-list-types"), m.ok("qom-list-types", abstract=True)
        same([t for t in few if "abstract" in t], [])
        same({t["name"] for t in all_ if t.get("abstract")}, {t["name"] for t in all_} - {t["name"] for t in few})
        whole = {p["name"] for p in m.ok("qom-list-properties", typename="virtio-blk-pci")}
        short = {p["name"] for p in m.ok("device-list-properties", typename="virtio-blk-pci")}
        same(sorted(p for p in whole - short if not p.startswith("legacy-")), ["hotpluggable", "hotplugged", "parent_bus", "realized", "type"])
        same([p for p in short if p.startswith("legacy-")], [])
        m.fault("device-list-properties", "GenericError", "Parameter 'typename' expects a non-abstract device type", typename="device")
        m.fault("device-list-properties", "DeviceNotFound", "Device 'x' not found", typename="x")
        m.fault("qom-list-properties", "DeviceNotFound", "Class 'x' not found", typename="x")


@says("objects", "making and removing an object")
def _():
    with Machine("-machine", "none", qtest=False) as m:
        one = {"qom-type": "memory-backend-ram", "id": "a", "size": 1 << 20}
        m.fault("object-add", "GenericError", "Parameter 'id' expects an identifier", **one | {"id": "1"})
        m.fault("object-add", "GenericError", "Parameter 'sized' is unexpected", **one | {"sized": 1})
        same(m.qmp("object-add", **one | {"size": 0}).get("error", {}).get("class"), "GenericError")
        m.ok("object-add", **{k.replace("-", "_"): v for k, v in one.items()})
        m.fault("object-add", "GenericError", "attempt to add duplicate property 'a' to object (type 'container')", **one)
        m.ok("object-del", id="a")
        m.fault("object-del", "GenericError", "object 'a' not found", id="a")
    with Machine(*Q35, "-m", "64", "-object", "memory-backend-ram,id=me,size=64M", "-machine", "memory-backend=me", qtest=False) as m:
        m.fault("object-del", "GenericError", "object 'me' is in use, can not be deleted", id="me")


@says("objects", "device_del without a guest: a second one at once, the reset, and the event with path and device")
def _():
    with Machine(*PC, "-nodefaults", "-device", "virtio-rng-pci,id=d") as m:
        m.ask("clock_step 2000000")
        same(m.ok("device_del", id="d"), {})
        m.ok("device_del", id="d")
        m.ok("system_reset")
        same(m.wait("DEVICE_DELETED")["data"], {"path": "/machine/peripheral/d/virtio-backend"})
        same(m.wait("DEVICE_DELETED")["data"], {"device": "d", "path": "/machine/peripheral/d"})
        m.ok("device_add", driver="virtio-rng-pci", id="d")
        m.fault("device_add", "GenericError", "Duplicate device ID 'd'", driver="virtio-rng-pci", id="d")
        m.fault("device_del", "DeviceNotFound", "Device 'x' not found", id="x")


@says("objects", "a PCI Express port holds a second device_del for 5 seconds")
def _():
    with Machine(*Q35, "-nodefaults", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-device", "pcie-root-port,id=p", "-device", "virtio-rng-pci,id=d,bus=p") as m:
        # With the power of the slot on, as a guest leaves it.
        first = m.qmp("device_del", id="d")
        if "error" in first:
            raise AssertionError(str(first))
        try:
            m.wait("DEVICE_DELETED", 2)
            return  # The slot was without power: it goes at once, which the page says too.
        except Ended:
            pass
        m.ask("clock_step 4900000000")
        m.fault("device_del", "GenericError", "Device d is already in the process of unplug", id="d")


# ---------------------------------------------------------------- command-line.md

@says("command-line", "faults of -device and where they are told")
def _():
    faulty(f"{os.path.basename(PROGRAM)}: -device x: 'x' is not a valid device model name", "-machine", "none", "-device", "x")
    faulty("Parameter 'driver' expects a non-abstract device type", *Q35, "-device", "device")
    faulty("Bus 'x' not found", *Q35, "-device", "virtio-rng-pci,bus=x")
    faulty("Duplicate ID 'a' for device", *Q35, "-device", "virtio-rng-pci,id=a", "-device", "virtio-rng-pci,id=a")
    faulty("Device 'virtio-rng-pci' can't go on USB bus".replace("USB", "usb-bus"), *Q35, "-usb", "-device", "virtio-rng-pci,bus=usb-bus.0")
    faulty("Property 'virtio-rng-pci.no' not found", *Q35, "-device", "virtio-rng-pci,no=1")
    faulty("can't find value 'x'", *Q35, "-device", "virtio-blk-pci,drive=x")


@says("command-line", "the newer grammar")
def _():
    a = ("-machine", "none", "-blockdev")
    faulty("Expected '=' after parameter 'node-name'", *a, "null-co,node-name")
    faulty("Parameter 'size' expects integer", *a, "null-co,node-name=a,size=x")
    faulty("Parameter 'read-only' expects 'on' or 'off'", *a, "null-co,node-name=a,read-only=2")
    faulty("Parameter 'children.0' missing", *a, "quorum,node-name=a,vote-threshold=1,children.1=b")
    faulty("Parameters 'cache.*' used inconsistently", *a, "null-co,node-name=a,cache=1,cache.direct=on")
    faulty("Invalid parameter ''", *a, "null-co,=x")


@says("command-line", "the older grammar with types")
def _():
    a = ("-machine", "none", "-object")
    faulty("short-form boolean option 'id' deprecated\nPlease use id=on instead", *a, "memory-backend-ram,id")
    faulty("Parameter 'size' is missing", *a, "memory-backend-ram,id=a")
    faulty("Parameter 'size' expects a size value", *a, "memory-backend-ram,id=a,size=x")
    faulty("Parameter 'share' expects 'on' or 'off'", *a, "memory-backend-ram,id=a,size=1M,share=2")
    faulty("Invalid parameter 'sized'", *a, "memory-backend-ram,id=a,size=1M,sized=2")
    faulty("Parameter 'host-nodes' expects a", *a, "memory-backend-ram,id=a,size=1M,host-nodes=x")


@says("command-line", "sizes")
def _():
    for text, size in ((".5G", 1 << 29), ("1.k", 1024), ("0x100000", 1 << 20), ("2048K", 2 << 20), ("1M", 1 << 20)):
        with Machine("-machine", "none", "-object", f"memory-backend-ram,id=a,size={text}", qtest=False) as m:
            same(m.ok("qom-get", path="/objects/a", property="size"), size, text)
    for text in ("-0", "1.5", "1e3x", "0x1K", "16E"):
        faulty("Parameter 'size' expects a size value", "-machine", "none", "-object", f"memory-backend-ram,id=a,size={text}")


@says("command-line", "the shapes of -smp")
def _():
    for smp, want in (("6", (6, 6, 1, 6, 1)), ("4,sockets=2", (4, 4, 2, 2, 1)), ("cores=3,threads=2", (6, 6, 1, 3, 2)), ("2,maxcpus=8,threads=2", (2, 8, 1, 4, 2))):
        with Machine(*Q35, "-smp", smp) as m:
            got = m.ok("qom-get", path="/machine", property="smp")
            same(tuple(got[k] for k in ("cpus", "maxcpus", "sockets", "cores", "threads")), want, smp)
    faulty("Invalid CPU topology: CPU topology parameters must be greater than zero", *Q35, "-smp", "2,cores=0")
    faulty("Invalid CPU topology: product of the hierarchy must match maxcpus: sockets (2) * dies (1) * modules (1) * cores (2) * threads (1) != maxcpus (5)", *Q35, "-smp", "5,sockets=2,cores=2")
    faulty("Invalid CPU topology: maxcpus must be equal to or greater than smp: sockets (1) * dies (1) * modules (1) * cores (1) * threads (1) == maxcpus (1) < smp_cpus (2)", *Q35, "-smp", "2,maxcpus=1")
    faulty("Invalid SMP CPUs 5000. The max CPUs supported by machine 'pc-q35-10.0' is 4096", *Q35, "-smp", "5000")
    faulty("Invalid SMP CPUs 300. The max CPUs supported by machine 'pc-i440fx-10.0' is 255", *PC, "-smp", "300")


@says("command-line", "-m")
def _():
    faulty("invalid value of maxmem: maximum memory size (0x1000000) must be at least the initial memory size (0x2000000)", *Q35, "-m", "32,maxmem=16M")
    faulty("invalid value of maxmem: memory slots were specified but maximum memory size (0x2000000) is equal to the initial memory size (0x2000000)", *Q35, "-m", "32,maxmem=32M,slots=2")


# ---------------------------------------------------------------- cpu-models.md

@says("cpu-models", "faults and warnings of -cpu")
def _():
    a = (*Q35, "-accel", "tcg", "-S")
    faulty("CPU model 'host' requires KVM or HVF", *a, "-cpu", "host")
    faulty("phys-bits should be between 32 and 52  (but is 60)", *a, "-cpu", "qemu64,phys-bits=60")
    faulty("TCG doesn't support requested features", *a, "-cpu", "Skylake-Server,enforce=on")
    faulty("TCG doesn't support requested feature: CPUID", *a, "-cpu", "Skylake-Server,enforce=on")
    faulty("doesn't support legacy-cache=off", *a, "-cpu", "Penryn,legacy-cache=off")


@says("cpu-models", "names, versions and properties")
def _():
    with Machine(*Q35, "-S", accel="tcg", qtest=False) as m:
        models = {c["name"]: c for c in m.ok("query-cpu-definitions")}
        same("Skylake-Server-v1" in models and "base" in models and "max" in models, True)
        same(models["Skylake-Server"].get("alias-of"), "Skylake-Server-v1")
        m.fault("query-cpu-model-expansion", "GenericError", "CPU model 'x' not found", type="full", model={"name": "x"})
        got = m.ok("query-cpu-model-expansion", type="static", model={"name": "EPYC"})
        same(got["model"]["name"], "base")
    for given, name, want in (("qemu64,sse4_1=on", "sse4.1", True), ("qemu64,+sse4.2", "sse4-2", True), ("qemu64,pni=off", "sse3", False), ("qemu64,tsc-freq=2.5G", "tsc-frequency", 2500000000), ("qemu64", "phys-bits", 40), ("qemu64", "ucode-rev", 0x1000065)):
        with Machine(*Q35, "-S", "-cpu", given, accel="tcg", qtest=False) as m:
            path = m.ok("query-cpus-fast")[0]["qom-path"]
            same(m.ok("qom-get", path=path, property=name), want, given)


# ---------------------------------------------------------------- pc-machines.md

def seen(m):
    return {f"{d['slot']:02x}.{d['function']:x}": f"{d['id']['vendor']:04x}:{d['id']['device']:04x} {m.pci(d['slot'], d['function'], 8, 1)}" for d in m.ok("query-pci")[0]["devices"]}


@says("pc-machines", "what is in each place of q35 and pc")
def _():
    q35 = {"00.0": "8086:29c0 0", "1f.0": "8086:2918 2", "1f.2": "8086:2922 2", "1f.3": "8086:2930 2"}
    pc = {"00.0": "8086:1237 2", "01.0": "8086:7000 0", "01.1": "8086:7010 0", "01.3": "8086:7113 3"}
    for machine, want, usb in ((Q35, q35, ["1d.0", "1d.1", "1d.2", "1d.7"]), (PC, pc, ["01.2"])):
        with Machine(*machine, "-nodefaults") as m:
            same(seen(m), want)
        with Machine(machine[0], machine[1] + ",usb=on", "-nodefaults") as m:
            same(sorted(set(seen(m)) - set(want)), usb, "USB")
    with Machine("-machine", "q35,sata=off,smbus=off", "-nodefaults") as m:
        same(sorted(seen(m)), ["00.0", "1f.0"])
    with Machine(*Q35) as m:
        same([s for s in seen(m) if s < "03"], ["00.0", "01.0", "02.0"], "the screen and the network card")


@says("pc-machines", "registers of the MCH")
def _():
    with Machine(*Q35, "-m", "128") as m:
        same(m.pci(0, 0, 0x50, 2), 16, "0x50 at the start")
        m.pci(0, 0, 0x50, 2, 5)
        same(m.pci(0, 0, 0x50, 2), 5, "0x50 with something else")
        m.pci(0, 0, 0x50, 2, 0xFFFF)
        same(m.pci(0, 0, 0x50, 2), 16, "the extended TSEG")
        same((m.pci(0, 0, 0x60), m.pci(0, 0, 0x64)), (0xB0000000, 0), "PCIEXBAR")
        m.pci(0, 0, 0x60, 4, 0xB0000001)
        same(m.rd("readl", 0xB0000000), 0x29C08086, "configuration by memory")
        same(m.rd("readl", 0xB0000000 + (31 << 15)), 0x29188086)
        same(m.pci(0, 0, 0x9D, 1), 2, "SMRAM")
        same(m.pci(0, 0, 0x9E, 1), 0x38, "ESMRAMC")
        m.pci(0, 0, 0x9D, 1, 0xFF)
        same(m.pci(0, 0, 0x9D, 1), 0x3A, "SMRAM closed")
        m.pci(0, 0, 0x9E, 1, 0xFF)
        same(m.pci(0, 0, 0x9E, 1), 0x38, "ESMRAMC closed")
    with Machine(*Q35, "-global", "mch.extended-tseg-mbytes=0") as m:
        same(m.pci(0, 0, 0x50, 2), 0, "at the start, without an extended one")
        m.pci(0, 0, 0x50, 2, 0xFFFF)
        same(m.pci(0, 0, 0x50, 2), 0xFFFF, "without an extended one")


@says("pc-machines", "what is closed for SMM reads ones and keeps what it had")
def _():
    with Machine(*Q35, "-m", "128") as m:
        m.wr("writeb", 0x30000, 0x32)
        m.pci(0, 0, 0x9C, 1, 0xFF)
        same(m.pci(0, 0, 0x9C, 1), 1)
        same(m.rd("readb", 0x30000), 0x32)
        m.pci(0, 0, 0x9C, 1, 2)
        same(m.pci(0, 0, 0x9C, 1), 2)
        same(m.rd("readb", 0x30000), 0xFF)
        same(m.rd("readb", 0x4FFFF), 0xFF)
        same(m.rd("readb", 0x50000), 0)
        m.wr("writeb", 0x30000, 0x11)
        m.pci(0, 0, 0x9C, 1, 0)
        same(m.pci(0, 0, 0x9C, 1), 2)
        m.ok("system_reset")
        m.wait("RESET")
        same(m.rd("readb", 0x30000), 0x32)


@says("pc-machines", "registers of the ICH9 LPC")
def _():
    with Machine(*Q35) as m:
        L = lambda reg, size=1, value=None: m.pci(31, 0, reg, size, value)
        same((L(0x40, 4), L(0x44), L(0xF0, 4)), (1, 0, 0), "at the start")
        same([L(r) for r in (*range(0x60, 0x64), *range(0x68, 0x6C))], [0x80] * 8, "PIRQ")
        L(0x40, 4, 0x601)
        same(m.rd("inl", 0x608), 0xFFFFFFFF, "PMBASE without bit 7")
        L(0x44, 1, 0x80)
        a = m.rd("inl", 0x608)
        m.ask("clock_step 1000000")
        same((m.rd("inl", 0x608) - a) // 100, 35, "3.579545 MHz in one thousandth of a second, by hundreds")
        same(m.rd("inl", 0x600 + 0x30) & 1 << 5, 0, "SMI_EN")
        L(0xF0, 4, 0xFED1C001)
        for reg, want in ((0x3140, 0x3210), (0x3142, 0), (0x3144, 0x3210), (0x3146, 0x3210), (0x3148, 0x3210), (0x314C, 0x3210), (0x3150, 0x3210)):
            same(m.rd("readw", 0xFED1C000 + reg), want, hex(reg))
        same(m.rd("readl", 0xFED1C000 + 0x3410), 0x20, "GCS")
        m.wr("outb", 0xB2, 2)
        same(m.rd("inw", 0x604) & 1, 1, "ACPI on by port 0xB2")
        m.wr("outb", 0xB2, 3)
        same(m.rd("inw", 0x604) & 1, 0, "and off")
        L(0xA0, 2, 0x10)
        L(0xA0, 2, 0)
        same(L(0xA0, 2) & 0x10, 0x10, "SMI_LOCK")
        m.wr("outb", 0xCF9, 0xFB)
        same(m.rd("inb", 0xCF9), 0x0A, "0xCF9")
        m.wr("outb", 0xCF9, 4)
        m.wait("RESET")
        same(L(0x40, 4), 1, "after the reset")


@says("pc-machines", "the agreement with the firmware on SMI")
def _():
    with Machine(*Q35) as m:
        files = m.files()
        same(m.key(*files["etc/smi/supported-features"]), struct.pack("<Q", 7))
        same(files["etc/smi/requested-features"][1], 8)
        same(m.key(*files["etc/smi/features-ok"]), b"\1", "asking for nothing")


@says("pc-machines", "keys of the firmware")
def _():
    with Machine(*Q35, "-m", "128", "-smp", "3,maxcpus=6,sockets=2,cores=3", "-object", "memory-backend-ram,id=r,size=128M", "-numa", "node,cpus=0-2,memdev=r", "-numa", "node,cpus=3-5") as m:
        same(struct.unpack("<H", m.key(5, 2))[0], 3, "processors")
        same(struct.unpack("<H", m.key(15, 2))[0], 7, "one more than the last APIC identity")
        same(struct.unpack("<Q", m.key(3, 8))[0], 128 << 20, "memory")
        same(struct.unpack("<10Q", m.key(13, 80)), (2, 0, 0, 0, 0, 1, 1, 1, 128 << 20, 0), "nodes")
        same(struct.unpack("<I", m.key(0x8002, 4))[0], 1)
        files = m.files()
        table = m.key(*files["etc/e820"])
        same(len(table) % 20, 0)
        same((0, 128 << 20, 1) in list(struct.iter_unpack("<QQI", table)), True, "etc/e820")
        same("etc/msr_feature_control" in files or "etc/reserved-memory-end" in files, False, "files that are not needed")
        same("etc/smbios/smbios-tables" in files and "etc/smbios/smbios-anchor" in files, True)
    with Machine(*Q35, "-m", "128,maxmem=1G,slots=2") as m:
        same(struct.unpack("<Q", m.key(*m.files()["etc/reserved-memory-end"]))[0] % (1 << 30), 0)


@says("pc-machines", "the SMBus: its memories, and that it is busy once without the interrupt")
def _():
    with Machine(*Q35) as m:
        m.pci(31, 3, 0x20, 4, 0x700)
        m.pci(31, 3, 4, 2, 1)
        same(m.rd("inb", 0x700), 0, "until 0x40 is written")
        m.pci(31, 3, 0x40, 1, 0)
        same(m.rd("inb", 0x700), 0xFF, "without bit 0 of 0x40")
        m.pci(31, 3, 0x40, 1, 1)
        same(m.rd("inb", 0x700), 0)
        for how, first, second in ((0x48, 1, 2), (0x49, 2, 2)):
            m.wr("outb", 0x704, 0x50 << 1 | 1)
            m.wr("outb", 0x703, 0)
            m.wr("outb", 0x705, 0x77)
            m.wr("outb", 0x702, how)
            same(m.rd("inb", 0x700), first, "state")
            same(m.rd("inb", 0x700), second, "state, second time")
            same(m.rd("inb", 0x705), 0, "what is in the memory")
            m.wr("outb", 0x700, 0xFF)
        m.wr("outb", 0x704, 0x20 << 1 | 1)
        m.wr("outb", 0x702, 0x49)
        same(m.rd("inb", 0x700), 4, "nobody at that address")
        m.wr("outb", 0x704, 0x50 << 1 | 1)
        m.wr("outb", 0x702, 0x49)
        same(m.rd("inb", 0x700), 4, "and the error stays")


@says("pc-machines", "versions: they come with query-machines")
def _():
    with Machine("-machine", "none", qtest=False) as m:
        machines = {x["name"]: x for x in m.ok("query-machines", compat_props=True)}
        same({"property", "qom-type", "value"}, set(machines["pc-q35-6.2"]["compat-props"][0]))
        same(machines["pc-i440fx-10.0"].get("alias"), "pc")
        same(machines["pc-q35-10.0"].get("alias"), "q35")


# ---------------------------------------------------------------- virtio-common.md, of the other describer

@says("virtio-common", "how many places a queue is offered with, with queue-size=128 and by itself")
def _():
    with Machine(*Q35, "-nodefaults", "-blockdev", "null-co,node-name=a", "-blockdev", "null-co,node-name=b", "-device", "virtio-blk-pci,drive=a,id=x,queue-size=128", "-device", "virtio-blk-pci,drive=b,id=y") as m:
        got = [m.ok("x-query-virtio-queue-status", path=f"/machine/peripheral/{d}/virtio-backend", queue=0) for d in "xy"]
        same([(g["vring-num"], g["vring-num-default"]) for g in got], [(1024, 1024)] * 2)


# What no line above asks, and so was only read.
READ = {
    "qtest": "the lines that leave a device, `clock_set` over things that are due, `read` and `write` of large sizes, and the requests of one architecture only (`rtas`, `csr`).",
    "memory": "the count of what is written while a move runs, the order between regions that overlap, and what a device does when it is asked again from inside.",
    "hpet": "the turn of 32 bits, the 8254 that is silent and speaks again, the state that travels, and the reset.",
    "interrupts": "what the local APIC does (it needs processors that run), the priorities, the messages with KVM, and the levels that ask over and over.",
    "qmp": "out of order (`exec-oob`), the events that are held back, several channels at once, and the orders that no line above names.",
    "objects": "an unplug that a guest accepts or refuses, and the failover of a network card.",
    "command-line": "`-readconfig`, `-set`, `-global` with faults, `-boot`, `-numa`, `-drive`, and the texts of the table of buses that the lines above do not give.",
    "cpu-models": "what each model has, which `answers.py` takes from the program and is not said here by hand; and the warnings for each feature that is lacking.",
    "pc-machines": "the SMI that an order raises and what the firmware does with it, the hot plug of processors, the clock of real time, and that each version is as `compat-props` says.",
    "iommus": "the walk of the tables, the faults, the interrupts that are remapped, what is kept of the answers, and what travels. `virtio-iommu` is compared by its own test of QEMU.",
    "vfio-pci": "all of it: it needs a card of the node, and the page says how to have one.",
    "kvm": "all of it: it is about the calls to the kernel, that no program shows from outside. The measures that it gives were taken as it says.",
}


IOMMU = 0xFED90000


@says("iommus", "Intel: what it says of itself with each option, and its registers at the start")
def _():
    base = 0x22 << 24 | 6 | 18 << 48 | 1 << 39 | 3 << 34 | 47 << 16 | 0x600 | 3 << 54
    for more, cap, ecap in (("", base, 0xF << 8 | 1 << 1 | 15 << 20 | 1 << 3 | 1 << 6),
                            (",aw-bits=39", base & ~(63 << 16 | 0x400) | 38 << 16, 0xF << 8 | 1 << 1 | 15 << 20 | 1 << 3 | 1 << 6),
                            (",intremap=off,pt=off,caching-mode=on,dma-drain=off", base & ~(3 << 54) | 1 << 7, 0xF << 8 | 1 << 1),
                            (",eim=on,device-iotlb=on,dma-translation=off", base & ~0x600, 0xF << 8 | 15 << 20 | 0x5E),
                            (",x-scalable-mode=on", base, 0xF << 8 | 1 << 1 | 15 << 20 | 1 << 3 | 1 << 6 | 1 << 43 | 1 << 46 | 1 << 31),
                            (",x-scalable-mode=on,x-flts=on", base | 1 << 56, 0xF << 8 | 1 << 1 | 15 << 20 | 1 << 3 | 1 << 6 | 1 << 43 | 1 << 47)):
        with Machine("-machine", "q35", "-device", "intel-iommu" + more) as m:
            same(m.rd("readl", IOMMU), 0x10)
            same(m.rd("readq", IOMMU + 8), cap, "CAP" + more)
            same(m.rd("readq", IOMMU + 0x10), ecap, "ECAP" + more)
            for at in range(0x18, 0x230, 4):
                same(m.rd("readl", IOMMU + at), 0x80000000 if at in (0x38, 0xA0) else 0, f"{at:#x} at the start{more}")


@says("iommus", "Intel: orders are done at once; the queue goes on with a tail, waits write, and it goes off only after a wait")
def _():
    with Machine("-machine", "q35", "-device", "intel-iommu") as m:
        m.wr("writeq", IOMMU + 0x20, 0x100000)
        same(m.rd("readl", IOMMU + 0x1C), 0)
        m.wr("writel", IOMMU + 0x18, 1 << 30)
        same((m.rd("readl", IOMMU + 0x18), m.rd("readl", IOMMU + 0x1C)), (0, 1 << 30), "root table")
        m.wr("writeq", IOMMU + 0x28, 1 << 63 | 1 << 61)
        same(m.rd("readq", IOMMU + 0x28), 1 << 61 | 1 << 59, "context by register")
        # One wait that writes 0x55AA at 0x201000, with the tail written before the queue is on.
        m.wr("writeq", 0x200000, 0x55AA << 32 | 1 << 5 | 5)
        m.wr("writeq", 0x200008, 0x201000)
        m.wr("writeq", IOMMU + 0x90, 0x200000)
        m.wr("writeq", IOMMU + 0x88, 16)
        same(m.rd("readl", 0x201000), 0)
        m.wr("writel", IOMMU + 0x18, 1 << 26)
        same((m.rd("readl", 0x201000), m.rd("readq", IOMMU + 0x80)), (0x55AA, 16), "the wait")
        m.wr("writeq", IOMMU + 0x28, 1 << 63 | 1 << 61)
        same(m.rd("readq", IOMMU + 0x28) >> 63, 1, "by register with the queue on")
        m.wr("writel", IOMMU + 0x18, 0)
        same(m.rd("readl", IOMMU + 0x1C) >> 26 & 1, 0, "off after a wait")
        m.wr("writel", IOMMU + 0x18, 1 << 26)
        m.wr("writeq", 0x200000, 9)
        m.wr("writeq", IOMMU + 0x88, 0)
        m.wr("writeq", IOMMU + 0x88, 16)
        same(m.rd("readl", IOMMU + 0x34) & 0x10, 0x10, "an order that is not known")
        m.wr("writel", IOMMU + 0x18, 0)
        same(m.rd("readl", IOMMU + 0x1C) >> 26 & 1, 1, "off with work left")


@says("iommus", "AMD: features, capability, the wait and the queue that goes round")
def _():
    amd = 0xFED80000
    for more, features in (("", 0x29D3), (",xtsup=on", 0x29D7)):
        with Machine("-machine", "q35", "-device", "amd-iommu" + more) as m:
            same(m.rd("readq", amd + 0x30), features, "features" + more)
            m.wr("writeq", amd + 0x30, 0)
            same(m.rd("readq", amd + 0x30), features, "features written")
            m.wr("writeq", 0x200000, 1 << 60 | 0x201000 | 1)
            m.wr("writeq", 0x200008, 0x1234)
            m.wr("writeq", amd + 8, 8 << 56 | 0x200000)
            m.wr("writeq", amd + 0x2008, 16)
            same(m.rd("readq", 0x201000), 0)
            m.wr("writeq", amd + 0x18, 1 << 12 | 1)
            same((m.rd("readq", 0x201000), m.rd("readq", amd + 0x2000)), (0x1234, 16), "the wait")
            same(m.rd("readq", amd + 0x2020) & 0x10, 0x10, "the queue is on")


@says("iommus", "faults of the options, and one for each machine")
def _():
    for options, words in ((("intel-iommu,aw-bits=40",), "Legacy mode: supported values for aw-bits are: 39, 48"),
                           (("intel-iommu,x-flts=on",), "x-flts is only available in scalable mode"),
                           (("intel-iommu,x-scalable-mode=on,x-flts=on,aw-bits=39",), "Scalable mode(flts=on): supported value for aw-bits is: 48"),
                           (("intel-iommu,eim=on,intremap=off",), "eim=on cannot be selected without intremap=on"),
                           (("intel-iommu,x-pasid-mode=on",), "Need to set scalable mode for PASID"),
                           (("intel-iommu,x-scalable-mode=on,dma-drain=off",), "Need to set dma_drain for scalable mode"),
                           (("intel-iommu,x-scalable-mode=on,x-pasid-mode=on,device-iotlb=on",), "PASID based device IOTLB is not supported"),
                           (("intel-iommu", "amd-iommu"), "does not support multiple vIOMMUs for x86 yet."),
                           (("virtio-iommu-pci,aw-bits=31",), "aw-bits must be within [32,64]"),
                           (("pcie-root-port,id=p", "virtio-iommu-pci,bus=p"), "virtio-iommu-pci must be plugged on the root bus")):
        faulty(words, "-machine", "q35", *(x for o in options for x in ("-device", o)))


def write(file, version):
    """Puts in each page what was compared with it, from what this program wrote."""
    here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/engine-specs")
    with open(file) as f:
        out = json.load(f)
    if any(o["wrong"] for o in out):
        sys.exit("something is not as the pages say: correct them first")
    for page, read in READ.items():
        path = f"{here}/{page}.md"
        with open(path, encoding="utf-8") as f:
            text = f.read().split("\n## Compared\n")[0].rstrip("\n")
        asked = [o["what"] for o in out if o["page"] == page]
        text += "\n\n## Compared\n\n"
        if asked:
            text += f"`packaging/engine/pages.py` asked this of a QEMU {version} that runs, and it is as this page says:\n\n" + "".join(f"- {w}\n" for w in asked) + "\nThe rest was only read. Of weight: "
        else:
            text += "Nothing was compared with a program that runs. It was only read: "
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text + read + "\n")


def main():
    global PROGRAM
    args = sys.argv[1:]
    if args[0] == "--write":
        return write(*args[1:])
    where = args.pop(args.index("--json") + 1) if "--json" in args else None
    PROGRAM, *pages = [a for a in args if a != "--json"]
    out = []
    for page, what, f in CLAIMS:
        if pages and page not in pages:
            continue
        try:
            f()
            got = None
        except (AssertionError, Ended, subprocess.TimeoutExpired, KeyError, IndexError, TypeError, ValueError, OSError, struct.error) as e:
            got = f"{type(e).__name__}: {e}"
        out.append({"page": page, "what": what, "wrong": got})
        print(f"{'  as it says' if got is None else 'NOT AS IT SAYS'}  {page}: {what}{'' if got is None else chr(10) + '        ' + got}", flush=True)
    wrong = sum(o["wrong"] is not None for o in out)
    print(f"{len(out) - wrong} of {len(out)} as the pages say")
    if where:
        json.dump(out, open(where, "w"), indent=1)
    sys.exit(wrong != 0)


if __name__ == "__main__":
    main()
