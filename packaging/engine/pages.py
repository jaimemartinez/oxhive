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


class Absent(Exception):
    """It cannot be asked here."""


def says(page, what):
    def keep(f):
        CLAIMS.append((page, what, f))
        return f
    return keep


# What our engine does in another way on purpose, in the claims that were done. Each one is proved by apart.py.
OURS, APART = False, []


def same(got, wanted, what="", ours=None):
    """`ours`: what our engine gives instead, on purpose. Nothing else is taken for it."""
    if OURS and ours is not None:
        APART.append(what)
        wanted = ours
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

    def __init__(self, *args, accel="qtest", agree=True, qtest=True, program=None):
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
        self.p = subprocess.Popen([program or PROGRAM, *more, "-chardev", f"socket,path={self.at.name}/m,id=char0", "-mon", "chardev=char0,mode=control", "-display", "none", "-audio", "none", *args, "-accel", accel],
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


# ---------------------------------------------------------------- ahci.md, and the drives of IDE

# A program that was built without the processors of the tests, as that of Debian, does it with STOPPED=1.
STILL = {"args": ("-S",), "accel": "tcg"} if os.environ.get("STOPPED") else {"args": (), "accel": "qtest"}


class WithDrives(Machine):
    """`hd` is 1 MiB and `cd` 64 KiB, of zeros, in files: whoever runs it can say others."""

    def __init__(self, *args, program=None, **files):
        self.files = tempfile.TemporaryDirectory()
        drives = []
        for name, size in (("hd", 1 << 20), ("cd", 1 << 16)):
            at = files.get(name)
            if at is None:
                at = f"{self.files.name}/{name}"
                with open(at, "wb") as f:
                    f.truncate(size)
            setattr(self, name, at)
            drives += ["-drive", f"if=none,id={name},format=raw,file={at}" + (",readonly=on" if name == "cd" else "")]
        super().__init__(*args, *drives, *STILL["args"], accel=STILL["accel"], program=program)

    def __exit__(self, *_):
        super().__exit__()
        self.files.cleanup()


class Ahci(WithDrives):
    """A q35 with a disk in port 0 and a CD in port 2, with the ports running as a driver leaves them."""
    AT, LIST, FIS, TABLE, DATA = 0xE0000000, 0x100000, 0x108000, 0x110000, 0x200000

    def __init__(self, *more, start=True, **files):
        super().__init__(*Q35, "-m", "64", "-nodefaults", "-device", "ide-hd,drive=hd,bus=ide.0,serial=A1", "-device", "ide-cd,drive=cd,bus=ide.2", *more, **files)
        try:
            self.pci(31, 2, 0x24, 4, self.AT)
            self.pci(31, 2, 4, 2, 7)
            self.set(4, 2)
            for n in (0, 2) if start else ():
                self.begin(n)
        except BaseException:
            self.__exit__()
            raise

    def get(self, at):
        return self.rd("readl", self.AT + at)

    def set(self, at, value):
        self.wr("writel", self.AT + at, value)

    def port(self, n, at, value=None):
        at += 0x100 + 0x80 * n
        return self.get(at) if value is None else self.set(at, value)

    def begin(self, n):
        self.port(n, 0, self.LIST + 0x400 * n)
        self.port(n, 8, self.FIS + 0x100 * n)
        self.port(n, 0x14, 0xFFFFFFFF)
        self.port(n, 0x18, 0x10)
        self.port(n, 0x18, 0x11)

    def clean(self, n):
        """What it said."""
        got = self.port(n, 0x10)
        self.port(n, 0x10, got)
        self.set(8, 1 << n)
        return got

    def put(self, at, data):
        self.ask(f"write {at:#x} {len(data):#x} 0x{bytes(data).hex()}")

    def take(self, at, size):
        return bytes.fromhex(self.ask(f"read {at:#x} {size:#x}").split()[1][2:])

    def give(self, n, fis, pieces=(), packet=b"", slot=0, active=False):
        table = self.TABLE + 0x1000 * n + 0x100 * slot
        head = self.LIST + 0x400 * n + 32 * slot
        self.put(head, struct.pack("<HHIQ", 5 | (0x20 if packet else 0), len(pieces), 0, table))
        self.put(table, (bytes(fis) + bytes(64))[:64] + (bytes(packet) + bytes(16))[:16])
        for i, (at, size) in enumerate(pieces):
            self.put(table + 0x80 + 16 * i, struct.pack("<QII", at, 0, size - 1))
        if active:
            self.port(n, 0x34, 1 << slot)
        self.port(n, 0x38, 1 << slot)
        # Its answer does not come in the same write.
        for _ in range(200):
            if not (self.port(n, 0x38) if not active else self.port(n, 0x34)) >> slot & 1 or self.port(n, 0x10):
                break
            time.sleep(0.01)
        return struct.unpack("<I", self.take(head + 4, 4))[0]


def wide(code, at=0, count=0, feature=0):
    a = at.to_bytes(6, "little")
    return [0x27, 0x80, code, feature & 255, a[0], a[1], a[2], 0x40, a[3], a[4], a[5], feature >> 8, count & 255, count >> 8]


def queued(write, tag, at, count, device=0x40):
    f = wide(0x61 if write else 0x60, at, tag << 3, count)
    f[7] = device
    return f


@says("ahci", "the general registers, and those of each port before and after it receives")
def _():
    with Ahci(start=False) as m:
        same([m.get(at) for at in (0, 4, 8, 12, 16, 20)], [0xC0141F05, 0x80000002, 0, 0x3F, 0x10000, 0])
        same([m.port(0, at) for at in (0x10, 0x14, 0x18, 0x20, 0x24, 0x28, 0x2C, 0x30, 0x34, 0x38)], [0, 0, 6, 0x7F, 0xFFFFFFFF, 0x113, 0, 0, 0, 0], "a disk")
        same([m.port(1, at) for at in (0x18, 0x20, 0x24, 0x28)], [6, 0x7F, 0xFFFFFFFF, 0], "nobody")


@says("ahci", "the first message of a disk")
def _():
    with Ahci() as m:
        same([m.port(0, at) for at in (0x24, 0x20, 0x10)], [0x101, 0x130, 1])
        same(m.take(m.FIS + 0x40, 16).hex(), "344030010100" "00a00000000001000000")


@says("ahci", "the first message of a CD")
def _():
    with Ahci() as m:
        same([m.port(2, at) for at in (0x24, 0x20, 0x10)], [0xEB140101, 0x170, 1])


@says("ahci", "which bits of the order of a port stay")
def _():
    with Ahci(start=False) as m:
        m.port(1, 0x18, 0xFFFFFFE6)
        same(m.port(1, 0x18), 0x0F820006, "without starting")
        m.port(1, 0x14, 0xFFFFFFFF)
        same(m.port(1, 0x14), 0xFDC000FF, "the mask")
        m.wr("writeb", m.AT + 0x115, 0xFF)
        same(m.port(0, 0x14), 0, "a write in the middle")


@says("ahci", "a disk says what it is: how many bytes, the message and the interrupts")
def _():
    with Ahci() as m:
        same(m.give(0, wide(0xEC), [(m.DATA, 512)]), 512)
        same([m.port(0, 0x38), m.port(0, 0x20), m.clean(0)], [0, 0x50, 3])
        same(m.take(m.FIS + 0x20, 4).hex(), "5f405800")
        same(m.take(m.FIS + 0x20 + 15, 3).hex(), "580002")


@says("ahci", "by program and by memory: the causes that it says")
def _():
    with Ahci() as m:
        for code, count, cause in ((0x24, 1, 3), (0x24, 4, 3), (0x25, 4, 1), (0x34, 1, 3), (0x34, 4, 3), (0x35, 4, 1), (0xEA, 0, 1)):
            moved = m.give(0, wide(code, 0, count), [(m.DATA, 512 * count)] if count else [])
            same([moved, m.port(0, 0x20), m.clean(0)], [512 * count, 0x50, cause], f"{code:#x} of {count}")


@says("ahci", "outside of the disk: the state and the causes; and an order that is given after is done, though the port was not stopped")
def _():
    with Ahci() as m:
        m.clean(0)
        m.give(0, wide(0x25, 2047, 2), [(m.DATA, 1024)])
        same([m.port(0, 0x20), m.clean(0), m.port(0, 0x38)], [0x441, 0x40000000, 1])
        moved = m.give(0, wide(0xEC), [(m.DATA, 512)], slot=1)
        same([moved, m.port(0, 0x38), m.port(0, 0x20)], [512, 1, 0x441], "the one after", ours=[0, 3, 0x441])


@says("ahci", "less room than what is asked for, without a queue")
def _():
    with Ahci() as m:
        m.clean(0)
        moved = m.give(0, wide(0x25, 0, 2), [(m.DATA, 512)])
        same([moved, m.port(0, 0x20), m.clean(0), m.port(0, 0x38)], [0, 0x50, 1, 0], "too little room", ours=[0, 0x441, 0x41000000, 1])


@says("ahci", "more room than what is asked for")
def _():
    with Ahci() as m:
        same([m.give(0, wide(0x25, 0, 2), [(m.DATA, 4096)]), m.port(0, 0x20), m.clean(0), m.port(0, 0x38)], [1024, 0x50, 1, 0])


@says("ahci", "the queue: how many bytes, the message and the interrupt")
def _():
    with Ahci() as m:
        m.clean(0)
        moved = m.give(0, queued(False, 3, 0, 8), [(m.DATA, 4096)], slot=3, active=True)
        same([moved, m.port(0, 0x38), m.port(0, 0x34), m.port(0, 0x20), m.clean(0)], [0, 0, 0, 0x150, 8])
        same(m.take(m.FIS + 0x58, 8).hex(), "a140500108000000")


@says("ahci", "an error in the queue, and that there is no page that says which one")
def _():
    with Ahci() as m:
        m.clean(0)
        m.give(0, queued(False, 3, 1 << 30, 8), [(m.DATA, 4096)], slot=3, active=True)
        same([m.port(0, 0x38), m.port(0, 0x34), m.port(0, 0x20), m.clean(0)], [0, 8, 0x441, 0x40000000])
        m.port(0, 0x18, 0x10)
        m.port(0, 0x18, 0x11)
        m.give(0, wide(0x2F, 0x10, 1), [(m.DATA, 512)])
        same([m.port(0, 0x20), m.take(m.DATA, 4)[0]], [0x441, 0], "the page", ours=[0x50, 3])


@says("ahci", "reset by the control of the link, and by two messages")
def _():
    with Ahci() as m:
        m.port(0, 0x18, 0x10)
        m.port(0, 0x2C, 1)
        m.port(0, 0x2C, 0)
        same([m.port(0, 0x24), m.port(0, 0x20)], [0x101, 0x130], "link")
        m.port(0, 0x18, 0x11)
        m.clean(0)
        for on in (4, 0):
            f = [0x27, 0] + [0] * 13 + [on]
            m.give(0, f)
        same([m.port(0, 0x24), m.port(0, 0x20), m.port(0, 0x38)], [0x101, 0x130, 0], "messages")


@says("ahci", "reset of all of it")
def _():
    with Ahci() as m:
        m.set(4, 1)
        same([m.get(4), m.port(0, 0), m.port(0, 8), m.port(0, 0x14), m.port(0, 0x18), m.port(0, 0x20), m.port(0, 0x24)], [0x80000000, m.LIST, m.FIS, 0, 6, 0x7F, 0xFFFFFFFF])


def packet(dma, limit=0):
    return [0x27, 0x80, 0xA0, dma, 0, limit & 255, limit >> 8, 0xA0]


@says("ahci", "a CD: its size, its names and its sectors")
def _():
    with Ahci() as m:
        for dma, cause in ((0, 3), (1, 1)):
            same([m.give(2, packet(dma, 0xFFFE), [(m.DATA, 8)], [0x25]), m.port(2, 0x20), m.clean(2)], [8, 0x50, cause], f"its size, {dma}")
            same(m.take(m.DATA, 8).hex(), "0000001f00000800")
            same([m.give(2, packet(dma, 0xFFFE), [(m.DATA, 6144)], [0x28, 0, 0, 0, 0, 1, 0, 0, 3]), m.port(2, 0x20), m.clean(2)], [6144, 0x50, cause], f"three sectors, {dma}")
        same(m.give(2, packet(1), [(m.DATA, 96)], [0x12, 0, 0, 0, 96]), 36)
        same(m.take(m.DATA + 8, 24), b"QEMU    QEMU DVD-ROM    ")
        for code, page in ((0x46, "0000 0010 0000 0008 0000 0308 0010 0000 0008 0100"), (0x43, "0012 0101 0014 0100 0000 0000 0016 aa00 0000 0020"),
                           (0x51, "0020 0e01 0101 0120 0000 0000 0000 0000 0000 0000 0000 0000 0000 0000 0000 0000 0000"), (0x4A, "0004 0410 0002 0000"),
                           (0x5A, "001c 7000 0000 0000 2a14 3b00 7160 2900 02c0 0002 0200 02c0 0000 0000 0000")):
            p = [code, code == 0x4A, 0x2A if code == 0x5A else 0, 0, 0x10 if code == 0x4A else 0, 0, 0, 0, 64]
            m.give(2, packet(1), [(m.DATA, 64)], p)
            page = page.replace(" ", "")
            same(m.take(m.DATA, len(page) // 2).hex(), page, f"{code:#x}")


@says("ahci", "a wrong packet, and what is said of it")
def _():
    with Ahci() as m:
        m.clean(2)
        m.give(2, packet(1), [(m.DATA, 8)], [0xFF])
        same([m.port(2, 0x20), m.clean(2)], [0x5041, 0x40000000])
        m.port(2, 0x18, 0x10)
        m.port(2, 0x18, 0x11)
        m.give(2, packet(1), [(m.DATA, 18)], [3, 0, 0, 0, 18])
        same(m.take(m.DATA, 18).hex(), "f00005000000000a00000000200000000000")


class Ide(WithDrives):
    """A pc with a disk as the first one and a CD as the third one."""

    def __init__(self, **files):
        super().__init__(*PC, "-m", "64", "-nodefaults", "-device", "ide-hd,drive=hd,bus=ide.0,serial=A1", "-device", "ide-cd,drive=cd,bus=ide.1", **files)

    def give(self, base, code, *registers):
        for n, r in enumerate(registers):
            self.wr("outb", base + 1 + n, r)
        self.wr("outb", base + 7, code)
        self.free(base)

    def free(self, base):
        for _ in range(200):
            if not self.rd("inb", base + 0x206) & 0x80:
                return
            time.sleep(0.01)

    def all(self, base):
        return [self.rd("inb", base + n) for n in range(1, 7)] + [self.rd("inb", base + 0x206)]

    def words(self, base, count):
        return b"".join(self.rd("inw", base).to_bytes(2, "little") for _ in range(count))


@says("ide", "the registers after the machine starts, and after a reset")
def _():
    with Ide() as m:
        same(m.all(0x1F0), [0, 1, 1, 0, 0, 0xA0, 0x50], "disk")
        same(m.all(0x170), [0, 1, 1, 0x14, 0xEB, 0xA0, 0x50], "CD")
        for base in (0x1F0, 0x170):
            m.wr("outb", base + 0x206, 4)
            m.wr("outb", base + 0x206, 0)
            m.free(base)
        same(m.all(0x1F0), [1, 1, 1, 0, 0, 0xA0, 0x50], "disk, after a reset")
        same(m.all(0x170), [1, 1, 1, 0x14, 0xEB, 0xA0, 0], "CD, after a reset")


@says("ide", "the second drive of a cable, that is not there")
def _():
    with Ide() as m:
        m.wr("outb", 0x1F6, 0xB0)
        same(m.all(0x1F0), [0, 1, 1, 0xFF, 0xFF, 0xB0, 0])
        same(m.rd("inw", 0x1F0), 0)


@says("ide", "all that a disk says of itself")
def _():
    with Ide() as m:
        m.give(0x1F0, 0xEC, 0, 0, 0, 0, 0, 0xA0)
        same(m.rd("inb", 0x1F7), 0x58)
        w = struct.unpack("<256H", m.words(0x1F0, 256))
        want = {0: 0x40, 1: 2, 3: 16, 4: 32256, 5: 512, 6: 63, 10: 0x4131, 11: 0x2020, 20: 3, 21: 512, 22: 4, 27: 0x5145, 47: 0x8010, 48: 1, 49: 0xB00, 51: 0x200, 52: 0x200, 53: 7, 54: 2, 55: 16, 56: 63,
                57: 2016, 58: 0, 59: 0x110, 60: 2048, 61: 0, 62: 7, 63: 7, 64: 3, 65: 120, 66: 120, 67: 120, 68: 120, 69: 0x4000, 75: 0, 76: 0, 80: 0xF0, 81: 0x16, 82: 0x4021, 83: 0x7400, 84: 0x4000,
                85: 0x4021, 86: 0x3400, 87: 0x4000, 88: 0x203F, 93: 0x6001, 100: 2048, 101: 0, 106: 0x6000, 169: 1, 217: 0}
        same({n: w[n] for n in want if w[n] != want[n]}, {}, "words that are others")
        same({n: v for n, v in enumerate(w) if v and n not in want and not 10 <= n < 47}, {}, "words that are not expected")
        same(m.all(0x1F0), [0, 0, 0, 0, 0, 0xA0, 0x50])


@says("ide", "all that a CD says of itself")
def _():
    with Ide() as m:
        m.give(0x170, 0xA1, 0, 0, 0, 0, 0, 0xA0)
        w = struct.unpack("<256H", m.words(0x170, 256))
        want = {0: 0x85C0, 20: 3, 21: 512, 22: 4, 48: 1, 49: 0x300, 53: 7, 62: 7, 63: 7, 64: 3, 65: 0xB4, 66: 0xB4, 67: 0x12C, 68: 0xB4, 71: 30, 72: 30, 80: 0x1E, 88: 0x203F}
        same({n: w[n] for n in want if w[n] != want[n]}, {}, "words that are others")
        same({n: v for n, v in enumerate(w) if v and n not in want and not 10 <= n < 47}, {}, "words that are not expected")


@says("ide", "the shape of a disk that has partitions, by how the first good one ends")
def _():
    for shape, *parts in (((160, 8, 32), (7, 32, 2000)), ((160, 8, 32), (7, 0xE0, 2000)), ((602, 4, 17), (7, 32, 0), (3, 17, 9)), ((602, 4, 17), (0, 32, 9), (3, 17, 9)),
                          ((602, 4, 17), (7, 0, 9), (3, 17, 9)), ((40, 16, 63), (254, 63, 9), (3, 17, 9)), ((602, 4, 17), (1, 1, 9), (3, 17, 9)), ((40, 16, 63), (255, 255, 9))):
        with tempfile.NamedTemporaryFile() as f:
            f.truncate(40960 * 512)
            f.seek(446)
            f.write(b"".join(struct.pack("<5xBB5xI", *p) for p in parts))
            f.seek(510)
            f.write(b"\x55\xaa")
            f.flush()
            with Ide(hd=f.name) as m:
                m.give(0x1F0, 0xEC, 0, 0, 0, 0, 0, 0xA0)
                says = struct.unpack("<256H", m.words(0x1F0, 256))
                same((says[1], says[3], says[6]), shape, f"{parts}")


@says("ide", "how healthy it is, and its thresholds")
def _():
    with Ide() as m:
        sums = []
        for feature in (0xD0, 0xD1, 0xD5):
            m.give(0x1F0, 0xB0, feature, 1, 6 if feature == 0xD5 else 0, 0x4F, 0xC2, 0xA0)
            page = m.words(0x1F0, 256)
            sums.append((sum(page) & 255, page[0]))
            if feature == 0xD0:
                same(page[2:14].hex(), "010300646400000000000000", "the first line")
                same(page[362:376].hex(), "8200200100190300010002360100", "the end")
        same(sums, [(0, 1)] * 3)


@says("ide", "sectors by program: where the registers are left")
def _():
    with Ide() as m:
        m.give(0x1F0, 0x20, 0, 2, 10, 0, 0, 0xE0)
        same(m.all(0x1F0), [0, 1, 11, 0, 0, 0xE0, 0x58], "the first")
        m.words(0x1F0, 256)
        m.free(0x1F0)
        same(m.all(0x1F0), [0, 0, 12, 0, 0, 0xE0, 0x58], "the second")
        m.words(0x1F0, 256)
        same(m.all(0x1F0), [0, 0, 12, 0, 0, 0xE0, 0x50], "the end")
        m.give(0x1F0, 0x20, 0, 1, 0, 0, 0, 0xEF)
        same(m.all(0x1F0), [4, 1, 0, 0, 0, 0xEF, 0x41], "outside")


@says("ide", "a packet by program, in pieces")
def _():
    with Ide() as m:
        m.give(0x170, 0xA0, 0, 0, 0, 0xB8, 0x0B, 0xA0)
        same(m.all(0x170), [0, 1, 0, 0xB8, 0x0B, 0xA0, 0x58], "waiting for it")
        for w in (0x28, 0, 0, 0, 1, 0):
            m.wr("outw", 0x170, w)
        got = []
        for _ in range(8):
            m.free(0x170)
            got.append(m.all(0x170)[1:5] + [m.rd("inb", 0x376)])
            if not got[-1][-1] & 8:
                break
            m.words(0x170, (got[-1][2] | got[-1][3] << 8) // 2)
        same(got, [[2, 0, 0, 8, 0x58], [3, 0, 0, 8, 0x50]])


@says("ide", "the bus master: its registers, and more or less room than what is asked for")
def _():
    with Ide() as m:
        m.pci(1, 1, 0x20, 4, 0xC000)
        m.pci(1, 1, 4, 2, 5)
        same([m.pci(1, 1, 0), m.pci(1, 1, 8), m.pci(1, 1, 6, 2)], [0x70108086, 0x01018000, 0x0280])
        for size, status, state in ((1024, 4, 0x50), (4096, 5, 0x50), (512, 0, 0x50)):
            m.ask(f"write 0x100000 8 0x{struct.pack('<II', 0x200000, size | 1 << 31).hex()}")
            m.wr("outl", 0xC004, 0x100000)
            m.give(0x1F0, 0xC8, 0, 2, 0, 0, 0, 0xE0)
            same([m.rd("inb", 0x3F6), m.rd("inb", 0xC002)], [0x58, 0], "before it starts")
            m.wr("outb", 0xC000, 9)
            for _ in range(50):
                if m.rd("inb", 0xC002) != 1:
                    break
                time.sleep(0.01)
            same([m.rd("inb", 0xC002), m.rd("inb", 0x3F6)], [status, state], f"room for {size}")
            m.wr("outb", 0xC000, 0)
            m.wr("outb", 0xC002, 4)


# ---------------------------------------------------------------- the pages of the devices that a machine of Oxhive has first

def disks(*more, on="pcie.0"):
    return (*Q35, "-nodefaults", "-blockdev", "null-co,node-name=a,size=1073741824,read-zeroes=on", *more)


def listed(m, dev, bus=0, fn=0):
    """The capabilities of a card, in the order in which the guest finds them: (where, which)."""
    at, out = m.pci(dev, fn, 0x34, 1, bus=bus), []
    while at and len(out) < 48:
        out.append((at, m.pci(dev, fn, at, 1, bus=bus)))
        at = m.pci(dev, fn, at + 1, 1, bus=bus)
    return out


def bar(m, dev, n, at, ports=False, fn=0):
    """Puts a region of a card at a place, opens it, and gives back its size."""
    reg = 0x10 + 4 * n
    m.pci(dev, fn, reg, 4, 0xFFFFFFFF)
    size = m.pci(dev, fn, reg) & ~(3 if ports else 15)
    m.pci(dev, fn, reg, 4, at)
    m.pci(dev, fn, 4, 2, 7)
    return (size ^ 0xFFFFFFFF) + 1 & 0xFFFFFFFF


@says("virtio-common", "who each one says it is, with the old interface and only with the new one")
def _():
    kinds = (("virtio-net-pci", 0x1000, 1, 0x0200), ("virtio-blk-pci,drive=a", 0x1001, 2, 0x0100), ("virtio-balloon-pci", 0x1002, 5, 0x00FF), ("virtio-serial-pci", 0x1003, 3, 0x0780),
             ("virtio-scsi-pci", 0x1004, 8, 0x0100), ("virtio-rng-pci", 0x1005, 4, 0x00FF))
    for kind, old, number, cls in kinds:
        for legacy in (True, False):
            with Machine(*disks("-device", f"{kind},id=x,addr=5,disable-legacy={'off' if legacy else 'on'}")) as m:
                got = [m.pci(5, 0, 0, 2), m.pci(5, 0, 2, 2), m.pci(5, 0, 8, 1), m.pci(5, 0, 0xA, 2), m.pci(5, 0, 0x2C, 2), m.pci(5, 0, 0x2E, 2), m.pci(5, 0, 0x3D, 1)]
                same([hex(x) for x in got], [hex(x) for x in ([0x1AF4, old, 0, cls, 0x1AF4, number, 1] if legacy else [0x1AF4, 0x1040 + number, 1, cls, 0x1AF4, 0x1100, 1])], f"{kind} {'old' if legacy else 'new'}")


@says("virtio-common", "its regions and where its capabilities are, on the root bus and under a port")
def _():
    with Machine(*disks("-device", "virtio-blk-pci,drive=a,addr=5")) as m:
        same([(hex(a), hex(k)) for a, k in listed(m, 5)], [("0x98", "0x11"), ("0x84", "0x9"), ("0x70", "0x9"), ("0x60", "0x9"), ("0x50", "0x9"), ("0x40", "0x9")], "on the root bus")
        same(bar(m, 5, 4, 0xE0000000), 0x4000, "the new interface")
    with Machine(*disks("-device", "pcie-root-port,id=p,addr=3,chassis=1", "-device", "virtio-blk-pci,drive=a,bus=p")) as m:
        m.pci(3, 0, 0x18, 4, 0x00010100)
        same(sorted(a for a, _ in listed(m, 0, bus=1)), [0x40, 0x7C, 0x84, 0x94, 0xA4, 0xB4, 0xC8, 0xDC], "under a port")
        same(m.pci(0, 0, 2, 2, bus=1), 0x1042, "under a port only the new one")


@says("virtio-common", "the common registers: what is not admitted is not taken")
def _():
    with Machine(*disks("-device", "virtio-blk-pci,drive=a,addr=5,num-queues=2")) as m:
        bar(m, 5, 4, 0xE0000000)
        at = 0xE0000000
        # It is only told of a device that broke to a driver that agreed on VirtIO 1.
        m.wr("writel", at + 8, 1)
        m.wr("writel", at + 0xC, 1)
        same(m.rd("readw", at + 0x12), 2, "queues")
        size = m.rd("readw", at + 0x18)
        for wrong in (0, 2048):
            m.wr("writew", at + 0x18, wrong)
            same(m.rd("readw", at + 0x18), size, f"size {wrong}")
        m.wr("writew", at + 0x10, 99)
        same(m.rd("readw", at + 0x10), 0xFFFF, "a message that is not there")
        m.wr("writew", at + 0x16, 1)
        same(m.rd("readw", at + 0x1E), 1, "the place of the notices of queue 1")
        m.wr("writew", at + 0x16, 7)
        same(m.rd("readw", at + 0x18), 0, "a queue that is not there")
        m.wr("writew", at + 0x16, 0)
        m.wr("writew", at + 0x1C, 3)
        same(m.rd("readb", at + 0x14) & 0x40, 0x40, "NEEDS_RESET after enabling with 3")
        m.wr("writeb", at + 0x14, 0)
        same(m.rd("readb", at + 0x14), 0, "after a reset")
        same(m.rd("readl", at + 0x2000 + 0x800), 0xFFFFFFFF, "beyond its configuration")


@says("virtio-common", "faults of the options")
def _():
    card = ("-blockdev", "null-co,node-name=a", "-device")
    faulty("device cannot work as neither modern nor legacy mode is enabled", *Q35, *card, "virtio-blk-pci,drive=a,disable-legacy=on,disable-modern=on")
    # Those that never had the old interface have only the new one, whatever is asked for.
    with Machine(*Q35, "-nodefaults", "-device", "virtio-gpu-pci,addr=5,disable-legacy=off") as m:
        same((hex(m.pci(5, 0, 0)), m.pci(5, 0, 8, 1)), ("0x10501af4", 1), "virtio-gpu-pci with disable-legacy=off")
    faulty("either all items in iothread-vq-mapping must have vqs or none of them must have it", *Q35, "-object", "iothread,id=t", "-object", "iothread,id=u", *card,
           '{"driver":"virtio-blk-pci","drive":"a","num-queues":2,"iothread-vq-mapping":[{"iothread":"t","vqs":[0]},{"iothread":"u"}]}')
    faulty('IOThread "t" object does not exist', *Q35, *card, '{"driver":"virtio-blk-pci","drive":"a","iothread-vq-mapping":[{"iothread":"t"}]}')


@says("virtio-blk", "faults of the options")
def _():
    card = ("-blockdev", "null-co,node-name=a", "-device")
    for options, text in (("", "drive property not set"), (",drive=a,num-queues=0", "num-queues property must be larger than 0"), (",drive=a,queue-size=2", "invalid queue-size property (2), must be > 2"),
                          (",drive=a,queue-size=100", "invalid queue-size property (100), must be a power of 2 (max 1024)"),
                          (",drive=a,max-discard-sectors=0", "invalid max-discard-sectors property (0), must be between 1 and 4194303"),
                          (",drive=a,logical_block_size=4096,physical_block_size=512", "logical_block_size > physical_block_size not supported"),
                          (",drive=a,min_io_size=700", "min_io_size must be a multiple of logical_block_size"),
                          (",drive=a,discard_granularity=700", "discard_granularity must be a multiple of logical_block_size")):
        faulty(text, *Q35, *card, "virtio-blk-pci" + options)


@says("virtio-blk", "its configuration: size, pieces, geometry, blocks and queues")
def _():
    with Machine(*disks("-device", "virtio-blk-pci,drive=a,addr=5,num-queues=3,queue-size=128"), "-smp", "2") as m:
        bar(m, 5, 4, 0xE0000000)
        at = 0xE0002000
        same(m.rd("readq", at), 0x200000, "sectors")
        same((m.rd("readl", at + 8), m.rd("readl", at + 12)), (0, 126), "size_max and seg_max")
        same((m.rd("readw", at + 16), m.rd("readb", at + 18), m.rd("readb", at + 19)), (2080, 16, 63), "geometry")
        same(m.rd("readl", at + 20), 512, "block")
        same(m.rd("readw", at + 34), 3, "queues")
        same((m.rd("readl", at + 36), m.rd("readl", at + 40), m.rd("readl", at + 48), m.rd("readl", at + 52)), (4194303, 1, 4194303, 1), "discard and zeroes")
        same(m.rd("readl", at + 57), 0xFFFFFFFF, "after byte 57")


@says("virtio-net", "faults of the options")
def _():
    for options, text in (("rx_queue_size=100", "Invalid rx_queue_size (= 100), must be a power of 2 between 256 and 1024."), ("tx_queue_size=512", "Invalid tx_queue_size (= 512)"),
                          ("duplex=x", "'duplex' must be 'half' or 'full'"), ("speed=-2", "'speed' must be between 0 and INT_MAX")):
        faulty(text, *Q35, "-netdev", "hubport,id=h,hubid=0", "-device", "virtio-net-pci,netdev=h," + options)


@says("virtio-net", "its configuration, what it is after a reset, and what query-rx-filter says of broadcast")
def _():
    with Machine(*Q35, "-nodefaults", "-netdev", "hubport,id=h,hubid=0", "-device", "virtio-net-pci,netdev=h,id=n,addr=5,host_mtu=1400,speed=1000,duplex=full") as m:
        bar(m, 5, 4, 0xE0000000)
        at = 0xE0002000
        same(m.ask(f"read {at:#x} 6"), "OK 0x525400123456", "address")
        same((m.rd("readw", at + 6), m.rd("readw", at + 10), m.rd("readl", at + 12), m.rd("readb", at + 16)), (1, 1400, 1000, 1), "link, MTU, speed, duplex")
        same(m.rd("readw", 0xE0000012), 3, "queues")
        got = m.ok("query-rx-filter", name="n")[0]
        same({k: got[k] for k in ("promiscuous", "main-mac", "unicast", "multicast", "vlan")}, {"promiscuous": True, "main-mac": "52:54:00:12:34:56", "unicast": "normal", "multicast": "normal", "vlan": "all"})
        same(got["broadcast-allowed"], False, "broadcast, which passes")
        m.ok("set_link", name="n", up=False)
        same(m.rd("readw", at + 6), 0, "link down")


def ahci(m):
    bar(m, 31, 5, 0xE0000000, fn=2)
    return 0xE0000000


@says("ahci", "who it is, its regions and its capabilities")
def _():
    with Machine(*Q35) as m:
        same([hex(x) for x in (m.pci(31, 2, 0), m.pci(31, 2, 8), m.pci(31, 2, 0x3D, 1), m.pci(31, 2, 0x90, 1))], ["0x29228086", "0x1060102", "0x1", "0x40"])
        same([(hex(a), hex(k)) for a, k in listed(m, 31, fn=2)], [("0x80", "0x5"), ("0xa8", "0x12")])
        same(bar(m, 31, 5, 0xE0000000, fn=2), 0x1000)
        same(bar(m, 31, 4, 0xC001, True, 2), 32)
        m.wr("outl", 0xC010, 0)
        same(m.rd("inl", 0xC014), 0xC0141F05, "by its index")


@says("ahci", "the general registers, and those of a port with a disk, with a reader and with nothing")
def _():
    with Machine(*disks("-device", "ide-hd,bus=ide.0,drive=a", "-device", "ide-cd,bus=ide.1")) as m:
        at = ahci(m)
        same([hex(m.rd("readl", at + r)) for r in (0, 4, 8, 0xC, 0x10, 0x14, 0x24)], [hex(x) for x in (0xC0141F05, 0x80000000, 0, 0x3F, 0x10000, 0, 0)], "general")
        for port, state in ((0, 0x113), (1, 0x113), (2, 0)):
            p = at + 0x100 + 0x80 * port
            same([hex(m.rd("readl", p + r)) for r in (0x10, 0x14, 0x18, 0x24, 0x28, 0x30, 0x34, 0x38, 0x3C)], [hex(x) for x in (0, 0, 6, ONES >> 32, state, 0, 0, 0, 0)], f"port {port}")
            same(m.rd("readl", p + 0x20) & 0xFF, 0x7F, f"task of port {port}")
            m.wr("writel", p + 0x14, 0xFFFFFFFF)
            same(m.rd("readl", p + 0x14), 0xFDC000FF, "the mask of the interrupts")
        # The guest begins to receive: the first message, with the signature.
        for port, sign in ((0, 0x101), (1, 0xEB140101)):
            p = at + 0x100 + 0x80 * port
            m.wr("writel", p + 8, 0x100000)
            m.wr("writel", p + 0x18, m.rd("readl", p + 0x18) | 0x10)
            m.ask("clock_step 100000000")
            same(m.rd("readl", p + 0x24), sign, f"signature of port {port}")
        m.wr("writel", at + 4, 0x80000001)
        same(m.rd("readl", at + 4), 0x80000000, "reset at once")


@says("ahci", "faults of the options")
def _():
    a = ("-blockdev", "null-co,node-name=a", "-blockdev", "null-co,node-name=b", "-device")
    faulty("Can't create IDE unit 1, bus supports only 1 units", *Q35, "-nodefaults", *a, "ide-hd,bus=ide.0,drive=a", "-device", "ide-hd,bus=ide.0,unit=1,drive=b")
    faulty("No drive specified", *Q35, "-nodefaults", "-device", "ide-hd,bus=ide.0")
    faulty("logical_block_size must be 512 for IDE", *Q35, "-nodefaults", *a, "ide-hd,bus=ide.0,drive=a,logical_block_size=4096,physical_block_size=4096,discard_granularity=0")
    faulty("discard_granularity must be a multiple of logical_block_size", *Q35, "-nodefaults", *a, "ide-hd,bus=ide.0,drive=a,logical_block_size=4096,physical_block_size=4096")


@says("e1000e", "who it is, its regions and its capabilities")
def _():
    with Machine(*Q35, "-nodefaults", "-device", "e1000e,addr=5") as m:
        same([hex(x) for x in (m.pci(5, 0, 0), m.pci(5, 0, 8), m.pci(5, 0, 0x2C), m.pci(5, 0, 0x3D, 1))], ["0x10d38086", "0x2000000", "0x8086", "0x1"])
        same(sorted((hex(a), hex(k)) for a, k in listed(m, 5)), sorted([("0xc8", "0x1"), ("0xd0", "0x5"), ("0xe0", "0x10"), ("0xa0", "0x11")]))
        same([bar(m, 5, 0, 0xE0000000), bar(m, 5, 1, 0xE0020000), bar(m, 5, 2, 0xC001, True), bar(m, 5, 3, 0xE0040000)], [0x20000, 0x20000, 32, 0x4000])


@says("e1000e", "registers after a reset, the semaphore, the EEPROM and the PHY")
def _():
    with Machine(*Q35, "-nodefaults", "-device", "e1000e,addr=5") as m:
        at = 0xE0000000
        bar(m, 5, 0, at)
        for reg, value in ((0x1000, 0x140014), (0x1008, 0x28), (0x5B50, 1), (0xB634, 0x88F7), (0xB638, 0x319), (0xC4, 0), (0xE8, 0), (0x38, 0x8100)):
            same(m.rd("readl", at + reg), value, f"register {reg:#x}")
        same(m.rd("readl", at + 0x5B50) & 1, 1, "the semaphore is taken")
        def word(n):
            m.wr("writel", at + 0x14, n << 2 | 1)
            got = m.rd("readl", at + 0x14)
            same(got & 2, 2, "the EEPROM ended")
            return got >> 16
        words = [word(n) for n in range(64)]
        same(words[:3], [0x5452, 0x1200, 0x5634], "the address")
        same((words[11], words[13], sum(words) & 0xFFFF), (0, 0x10D3, 0xBABA), "subsystem, device and sum")
        def phy(n):
            m.wr("writel", at + 0x20, 2 << 26 | 1 << 21 | n << 16)
            return m.rd("readl", at + 0x20) & 0xFFFF
        same((phy(2), phy(3)), (0x141, 0xCB1), "the PHY")
        same(m.rd("readl", at + 0x7FFC), 0, "a register that is not there")


@says("usb-xhci", "who it is, its region and its capabilities")
def _():
    for kind, who in (("qemu-xhci", (0x000D1B36, 1)), ("nec-usb-xhci", (0x01941033, 3))):
        with Machine(*Q35, "-nodefaults", "-device", f"{kind},addr=5") as m:
            same([hex(x) for x in (m.pci(5, 0, 0), m.pci(5, 0, 8), m.pci(5, 0, 0x3D, 1), m.pci(5, 0, 0xC, 1), m.pci(5, 0, 0x60, 1))], [hex(x) for x in (who[0], 0x0C033000 | who[1], 1, 0, 0x30)], kind)
            caps = dict((k, a) for a, k in listed(m, 5))
            same((caps.get(0x11), caps.get(0x10), caps.get(5)), (0x90, 0xA0, 0x70 if kind[0] == "n" else None), kind)
            same(bar(m, 5, 0, 0xE0000000), 0x4000)


@says("usb-xhci", "the capability registers, with other ports and without streams")
def _():
    for more, p2, p3, params in (("", 4, 4, 0x87001), (",p2=2,p3=15,streams=off", 2, 15, 0x80001)):
        with Machine(*Q35, "-nodefaults", "-device", "qemu-xhci,addr=5" + more) as m:
            at = 0xE0000000
            bar(m, 5, 0, at)
            wanted = {0: 0x01000040, 4: p2 + p3 << 24 | 16 << 8 | 64, 8: 0xF, 0xC: 0, 0x10: params, 0x14: 0x2000, 0x18: 0x1000, 0x20: 0x02000402, 0x24: 0x20425355, 0x28: p2 << 8 | p3 + 1, 0x2C: 0,
                      0x30: 0x03000002, 0x34: 0x20425355, 0x38: p3 << 8 | 1, 0x3C: 0, 0x44: 1, 0x48: 1}
            same({hex(k): hex(m.rd("readl", at + k)) for k in wanted}, {hex(k): hex(v) for k, v in wanted.items()}, more or "by itself")
            m.wr("writel", at + 0x40, 0xFFFFFFFC)
            same(m.rd("readl", at + 0x40), 0xC0C, "USBCMD keeps bits 0 to 3, 10 and 11")
            m.wr("writel", at + 0x78, 0xFFFFFFFF)
            same(m.rd("readl", at + 0x78), 0xFF, "CONFIG keeps 8 bits")


@says("usb-xhci", "a port: which one a device shows itself in, and its speed")
def _():
    # A tablet is of USB 2: port p3 + 1. Power, connected, not enabled, polling, speed 3 (high) and the change noted.
    with Machine(*Q35, "-nodefaults", "-device", "qemu-xhci,addr=5,id=x", "-device", "usb-tablet,bus=x.0,port=1") as m:
        at = 0xE0000000
        bar(m, 5, 0, at)
        ports = [m.rd("readl", at + 0x440 + 0x10 * n) for n in range(8)]
        same([p & 1 for p in ports], [0, 0, 0, 0, 1, 0, 0, 0], "connected")
        same([p >> 5 & 15 for p in ports], [5, 5, 5, 5, 7, 5, 5, 5], "state of the link")
        same((ports[4] >> 10 & 15, ports[4] >> 9 & 1, ports[4] >> 17 & 1, ports[4] >> 1 & 1), (3, 1, 1, 0), "speed, power, change, enabled")
        m.wr("writel", at + 0x480, 1 << 9 | 1 << 4)
        got = m.rd("readl", at + 0x480)
        same((got >> 1 & 1, got >> 5 & 15, got >> 21 & 1, got >> 4 & 1), (1, 0, 1, 0), "after its reset, in the same write")


ARM = ("-machine", "virt,iommu=smmuv3", "-cpu", "cortex-a57", "-nodefaults")
SMMU, ECAM = 0x09050000, 0x4010000000


def arm(*args):
    program = PROGRAM.replace("qemu-system-x86_64", "qemu-system-aarch64")
    if not os.path.exists(program) or program == PROGRAM:
        raise Absent("there is no qemu-system-aarch64 beside it")
    return Machine(*args, program=program)


@says("smmuv3", "what it says that it is, by its `stage`, that the version of the machine decides")
def _():
    for machine, idr0, idr3 in (("virt", 0x0D44101B, 0x1414), ("virt-9.1", 0x0D44101A, 0x1404)):
        with arm("-machine", machine + ",iommu=smmuv3", "-cpu", "cortex-a57") as m:
            wanted = {0: idr0, 4: 0x02730010, 8: 0, 0xC: idr3, 0x10: 0, 0x14: 0x74, 0x18: 0, 0x1C: 1, 0x20: 0, 0x24: 0, 0x44: 0x1000, 0x60: 0, 0x64: 0, 0x90: 19, 0xA0: 19}
            same({hex(k): hex(m.rd("readl", SMMU + k)) for k in wanted}, {hex(k): hex(v) for k, v in wanted.items()}, machine)
            same([m.rd("readl", SMMU + 0xFD0 + 4 * n) for n in range(12)], [4, 0, 0, 0, 0x84, 0xB4, 0xF0, 0x10, 0x0D, 0xF0, 5, 0xB1])


@says("smmuv3", "its registers: `GBPA` with and without `UPDATE`, what `CR0ACK` does not have, and the second page")
def _():
    with arm(*ARM) as m:
        m.wr("writel", SMMU + 0x44, 1 << 20)
        same(m.rd("readl", SMMU + 0x44), 0x1000, "without UPDATE")
        m.wr("writel", SMMU + 0x44, 1 << 31 | 1 << 20)
        same(m.rd("readl", SMMU + 0x44), 1 << 20, "with UPDATE")
        m.wr("writel", SMMU + 0x20, 0xFFFFFFFE)
        same(m.rd("readl", SMMU + 0x24), 0x3DE, "CR0ACK")
        m.wr("writeq", SMMU + 0x80, 0x4000000040100000)
        same(m.rd("readq", SMMU + 0x10080), 0x4000000040100000, "the second page")
        same(m.rd("readq", SMMU), 0, "the first two registers in one read of 8 bytes")


@says("smmuv3", "how it is refused")
def _():
    program = PROGRAM.replace("qemu-system-x86_64", "qemu-system-aarch64")
    if not os.path.exists(program):
        raise Absent("there is no qemu-system-aarch64 beside it")
    r = subprocess.run([program, "-display", "none", "-machine", "virt,iommu=x"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=LIMIT)
    has(r.stderr, "Invalid iommu value")
    has(r.stderr, "Valid values are none, smmuv3.")


@says("smmuv3", "a card that reads and writes through it: what is found, each kind of event with its bytes, and an order that is not one")
def _():
    with arm(*ARM, "-device", "edu,addr=2,dma_mask=0xffffffffffffffff") as m:
        # The card, that is stream 16, with its region at the beginning of the window of PCI.
        m.wr("writel", ECAM + (2 << 15) + 0x10, 0x10000000)
        m.wr("writew", ECAM + (2 << 15) + 4, 6)
        table, events, orders, context, tables, data = 0x40100000, 0x40200000, 0x40300000, 0x40600000, 0x40500000, 0x40400000

        def move(iova, write):
            """4 bytes between that address and the card."""
            m.wr("writeq", 0x10000080, 0x40000 if write else iova)
            m.wr("writeq", 0x10000088, iova if write else 0x40000)
            m.wr("writeq", 0x10000090, 4)
            m.wr("writeq", 0x10000098, 3 if write else 1)
            m.ask("clock_step 200000000")
            same(m.rd("readq", 0x10000098) & 1, 0, "the card ended")

        seen = 0

        def event(wanted, what):
            nonlocal seen
            same(m.rd("readl", SMMU + 0x100A8), seen + 1, f"{what}: events written")
            same([hex(m.rd("readl", events + 32 * seen + 4 * n)) for n in range(8)], [hex(x) for x in wanted], what)
            seen += 1
            m.wr("writel", SMMU + 0x100AC, seen)

        m.wr("writeq", SMMU + 0x80, table)
        m.wr("writeq", SMMU + 0x90, orders | 4)
        m.wr("writeq", SMMU + 0xA0, events | 4)
        m.wr("writel", SMMU + 0x88, 3)
        m.wr("writel", SMMU + 0x20, 0xD)
        move(0x1000, False)
        event([2, 16, 0, 0, 0, 0, 0, 0], "a stream out of the table")
        m.wr("writel", SMMU + 0x88, 5)
        move(0x1000, False)
        event([4, 16, 0, 0, 0, 0, 0, 0], "an entry that is not valid")
        # Stage 1, pages of 4 KiB, 25 bits of address: one table, of blocks of 2 MiB.
        ste = table + 64 * 16
        m.wr("writeq", ste, context | 5 << 1 | 1)
        move(0x1000, False)
        event([10, 16, 0, 0, 0, 0, 0, 0], "a context that is not valid")
        m.wr("writeq", context, 39 | 1 << 30 | 1 << 31 | 4 << 32 | 1 << 41 | 1 << 45 | 1 << 46 | 7 << 48)
        m.wr("writeq", context + 8, tables)
        for n, entry in enumerate((data | 1 << 10 | 1, 0, data | 1 << 10 | 1 << 7 | 1, data | 1)):
            m.wr("writeq", tables + 8 * n, entry)
        m.wr("writel", data + 0x1000, 0x12345678)
        move(0x1000, False)
        move(0x2000, True)
        same(m.rd("readl", data + 0x2000), 0x12345678, "what went through")
        same(m.rd("readl", SMMU + 0x100A8), seen, "without an event")
        move(0x201000, False)
        event([0x10, 16, 0, 2 << 8 | 1 << 3, 0x201000, 0, 0, 0], "an address that is not in the tables, read")
        move(0x401000, True)
        event([0x13, 16, 0, 2 << 8, 0x401000, 0, 0, 0], "a write where it is only read")
        move(0x601000, False)
        event([0x12, 16, 0, 2 << 8 | 1 << 3, 0x601000, 0, 0, 0], "an entry without its flag of access")
        # Orders: one that ends at once, and one that there is not.
        m.wr("writel", orders, 0x46)
        m.wr("writel", SMMU + 0x98, 1)
        same((m.rd("readl", SMMU + 0x9C), m.rd("readl", SMMU + 0x60)), (1, 0), "CMD_SYNC")
        m.wr("writel", orders + 16, 0xFF)
        m.wr("writel", SMMU + 0x98, 2)
        same((m.rd("readl", SMMU + 0x9C), m.rd("readl", SMMU + 0x60)), (1 << 24 | 1, 1), "an order that there is not")
        # A stream that is to be aborted gives no event.
        m.wr("writeq", ste, 1)
        m.wr("writel", orders + 16, 3)
        m.wr("writeq", orders + 16, 16 << 32 | 3)
        m.wr("writel", SMMU + 0x64, 1)
        same(m.rd("readl", SMMU + 0x9C) & 0xFFFFF, 2, "it goes on when the error is seen")
        move(0x1000, False)
        same(m.rd("readl", SMMU + 0x100A8), seen, "aborted, without an event")


@says("e1000", "who it is, its regions, its registers after a reset, the PHY and the EEPROM")
def _():
    with Machine(*Q35, "-nodefaults", "-device", "e1000,addr=5") as m:
        same([hex(x) for x in (m.pci(5, 0, 0), m.pci(5, 0, 8), m.pci(5, 0, 0x3D, 1), m.pci(5, 0, 0xC, 1), m.pci(5, 0, 6, 2) & 0x10)], ["0x100e8086", "0x2000003", "0x1", "0x0", "0x0"])
        same((bar(m, 5, 0, 0xE0000000), bar(m, 5, 1, 0xC001, True)), (0x20000, 64))
        at = 0xE0000000
        same([hex(m.rd("readl", at + r)) for r in (0x1000, 0xE00, 0x5400, 0x5404, 0x7FFC)], ["0x100030", "0x602", "0x12005452", "0x80005634", "0x0"], "PBA, LEDCTL, address, none")
        same(m.rd("readl", at + 8) & 0x80080082, 0x80080082, "STATUS")
        same(m.rd("inl", 0xC000), 0, "the ports")

        def word(n):
            m.wr("writel", at + 0x14, n << 8 | 1)
            got = m.rd("readl", at + 0x14)
            same(got & 0x10, 0x10, "the EEPROM ended")
            return got >> 16
        words = [word(n) for n in range(64)]
        same(words[:3], [0x5452, 0x1200, 0x5634], "the address")
        same((words[12], words[14], sum(words) & 0xFFFF), (0x8086, 0x8086, 0xBABA), "vendor and sum")
        m.wr("writel", at + 0x20, 2 << 26 | 1 << 21 | 2 << 16)
        same(m.rd("readl", at + 0x20) & 0xFFFF, 0x141, "the PHY")


def tree(*options, machine=""):
    """The device tree of `virt`: {path: {property: bytes}}."""
    program = PROGRAM.replace("qemu-system-x86_64", "qemu-system-aarch64")
    if not os.path.exists(program) or program == PROGRAM:
        raise Absent("there is no qemu-system-aarch64 beside it")
    with tempfile.TemporaryDirectory() as at:
        r = subprocess.run([program, "-display", "none", "-machine", f"virt,dtb-randomness=off,dumpdtb={at}/f{machine}", *options], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=LIMIT)
        if not os.path.exists(f"{at}/f"):
            raise Ended(r.stderr)
        data = open(f"{at}/f", "rb").read()
    _, _, struct_at, names_at = struct.unpack_from(">4I", data)
    out, path, p = {}, [], struct_at
    text = lambda a: data[a:data.index(b"\0", a)].decode()
    while True:
        what, p = struct.unpack_from(">I", data, p)[0], p + 4
        if what == 1:
            path.append(text(p))
            p = p + len(path[-1]) + 4 & ~3
            out["/".join(path) or "/"] = {}
        elif what == 2:
            path.pop()
        elif what == 3:
            size, name = struct.unpack_from(">2I", data, p)
            out["/".join(path) or "/"][text(names_at + name)] = data[p + 8:p + 8 + size]
            p = p + 8 + size + 3 & ~3
        elif what == 9:
            return out


def cells(b):
    return [hex(x) for x in struct.unpack(f">{len(b) // 4}I", b)]


@says("arm-virt", "the device tree of the machine by itself: its nodes, where they are, and their interrupts")
def _():
    t = tree()
    same((t["/"]["compatible"], t["/"]["model"], cells(t["/"]["#address-cells"]), cells(t["/"]["#size-cells"]), "dma-coherent" in t["/"]), (b"linux,dummy-virt\0", b"linux,dummy-virt\0", ["0x2"], ["0x2"], True), "the root")
    for name, size, compatible, line in (("/pl011@9000000", 0x1000, b"arm,pl011\0arm,primecell\0", 1), ("/pl031@9010000", 0x1000, b"arm,pl031\0arm,primecell\0", 2), ("/pl061@9030000", 0x1000, b"arm,pl061\0arm,primecell\0", 7),
                                         ("/fw-cfg@9020000", 0x18, b"qemu,fw-cfg-mmio\0", None), ("/intc@8000000", 0x10000, b"arm,cortex-a15-gic\0", None), ("/intc@8000000/v2m@8020000", 0x1000, b"arm,gic-v2m-frame\0", None)):
        n = t[name]
        same((n["compatible"], cells(n["reg"])[:4]), (compatible, ["0x0", hex(int(name.split("@")[-1], 16)), "0x0", hex(size)]), name)
        if line is not None:
            same(cells(n["interrupts"]), ["0x0", hex(line), "0x4"], name)
    same(cells(t["/intc@8000000"]["reg"])[4:], ["0x0", "0x8010000", "0x0", "0x10000"], "GICv2, processor")
    same(cells(t["/flash@0"]["reg"]), ["0x0", "0x0", "0x0", "0x4000000", "0x0", "0x4000000", "0x0", "0x4000000"], "flash")
    places = sorted(n for n in t if n.startswith("/virtio_mmio@"))
    same((len(places), places[0], places[-1]), (32, "/virtio_mmio@a000000", "/virtio_mmio@a003e00"))
    same([cells(t[n]["interrupts"]) for n in (places[0], places[-1])], [["0x0", "0x10", "0x1"], ["0x0", "0x2f", "0x1"]], "of edge")
    same(cells(t["/memory@40000000"]["reg"]), ["0x0", "0x40000000", "0x0", "0x8000000"])
    same(cells(t["/gpio-keys/poweroff"]["linux,code"]), ["0x74"], "the key that turns it off")
    same([x in t["/chosen"] for x in ("kaslr-seed", "rng-seed", "stdout-path")], [False, False, True], "dtb-randomness=off")
    same(t["/psci"]["compatible"], b"arm,psci-1.0\0arm,psci-0.2\0arm,psci\0")


@says("arm-virt", "PCI in the device tree: configuration, windows, messages, and the turn of its four lines")
def _():
    t = tree("-cpu", "cortex-a57")
    n = t["/pcie@10000000"]
    same(n["compatible"], b"pci-host-ecam-generic\0")
    same(cells(n["reg"]), ["0x40", "0x10000000", "0x0", "0x10000000"], "configuration")
    same(cells(n["bus-range"]), ["0x0", "0xff"])
    same(cells(n["ranges"]), ["0x1000000", "0x0", "0x0", "0x0", "0x3eff0000", "0x0", "0x10000", "0x2000000", "0x0", "0x10000000", "0x0", "0x10000000", "0x0", "0x2eff0000", "0x3000000", "0x80", "0x0", "0x80", "0x0", "0x80", "0x0"])
    same(cells(n["interrupt-map-mask"]), ["0x1800", "0x0", "0x0", "0x7"])
    rows = struct.unpack(f">{len(n['interrupt-map']) // 4}I", n["interrupt-map"])
    same(len(rows), 160, "16 rows of 10")
    same([rows[i + 8] for i in range(0, 160, 10)], [3 + (pin + slot) % 4 for slot in range(4) for pin in range(4)], "lines")
    low = tree("-cpu", "cortex-a57", machine=",highmem=off")["/pcie@10000000"]
    same((cells(low["reg"]), cells(low["bus-range"])), (["0x0", "0x3f000000", "0x0", "0x1000000"], ["0x0", "0xf"]), "highmem=off")


@says("arm-virt", "what options change of the tree: GICv3 with its ITS, 9 processors, SMMU, and the secure world")
def _():
    t = tree("-cpu", "cortex-a57", machine=",gic-version=3,iommu=smmuv3")
    same((t["/intc@8000000"]["compatible"], cells(t["/intc@8000000"]["reg"])), (b"arm,gic-v3\0", ["0x0", "0x8000000", "0x0", "0x10000", "0x0", "0x80a0000", "0x0", "0xf60000"]))
    same(cells(t["/intc@8000000/its@8080000"]["reg"]), ["0x0", "0x8080000", "0x0", "0x20000"])
    same(cells(t["/smmuv3@9050000"]["interrupts"]), [x for n in (74, 75, 76, 77) for x in ("0x0", hex(n), "0x1")])
    same(t["/smmuv3@9050000"]["interrupt-names"], b"eventq\0priq\0cmdq-sync\0gerror\0")
    same([cells(t["/pcie@10000000"]["iommu-map"])[i] for i in (0, 2, 3)], ["0x0", "0x0", "0x10000"])
    many = tree("-cpu", "cortex-a57", "-smp", "9")
    same(many["/intc@8000000"]["compatible"], b"arm,gic-v3\0", "more than 8 processors")
    same(sum("/cpu@" in n for n in many), 9)
    secure = tree(machine=",secure=on")
    same((secure["/pl011@9040000"]["status"], secure["/pl011@9040000"]["secure-status"]), (b"disabled\0", b"okay\0"), "the second serial")
    same(("/secflash@0" in secure, "/flash@4000000" in secure, "/secram@e000000" in secure), (True, True, True))


@says("arm-virt", "faults of the options")
def _():
    program = PROGRAM.replace("qemu-system-x86_64", "qemu-system-aarch64")
    if not os.path.exists(program):
        raise Absent("there is no qemu-system-aarch64 beside it")
    for machine, more, text in (("gic-version=9", (), "Invalid gic-version value"), ("gic-version=host", (), "gic-version=host requires KVM"), ("gic-version=4", (), "TCG does not support GICv4 emulation, is virtualization=on?"),
                                ("gic-version=2", ("-smp", "9"), "TCG only supports GICv2 emulation but more than 8 vcpus are requested"), ("highmem-mmio-size=700G", (), "highmem-mmio-size is not a power of 2"),
                                ("highmem-mmio-size=1G", (), "highmem-mmio-size cannot be set to a lower value than the default (512 GiB)"), ("x-oem-id=1234567", (), "User specified oem-id value is bigger than 6 bytes in size"),
                                ("mte=on", ("-cpu", "cortex-a57"), "MTE requested, but not supported by the guest CPU"), ("secure=on", ("-m", "1G,slots=300,maxmem=2G"), "unsupported number of memory slots: 300")):
        r = subprocess.run([program, "-display", "none", "-S", "-machine", "virt," + machine, *more], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=LIMIT)
        has(r.stderr, text)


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
    "virtio-common": "the queues at work, what a guest that breaks them sees, the interface over plain memory (MMIO), and what travels.",
    "virtio-blk": "the requests, how they are joined, the cache, the errors, the zones, and what travels.",
    "virtio-net": "sending and receiving, the control orders, RSS, the joining of segments, the kernel or another process behind, and what travels.",
    "ahci": "the orders and their messages, NCQ, the errors, and what travels. `ahci-test` of QEMU goes over most of it.",
    "e1000": "sending, receiving, the filters, the moderation, and what travels.",
    "arm-virt": "the tables of ACPI (`bios-tables-test` compares them byte by byte), the processors, the devices that are plugged, what each old version changes, and what travels.",
    "e1000e": "sending, receiving, the interrupts and their delays, the clock, and what travels.",
    "usb-xhci": "the commands, the transfers, the events, the streams, and what travels.",
    "smmuv3": "the second translation and both together, the tables of streams of two levels, the orders by ranges, the interrupts, what the firmware is told, and what travels.",
    "iommus": "the walk of the tables, the faults, the interrupts that are remapped, what is kept of the answers, and what travels. `virtio-iommu` is compared by its own test of QEMU.",
    "vfio-pci": "all of it: it needs a card of the node, and the page says how to have one.",
    "ahci": "errors of the disk that stop the machine, several orders of the queue at once, the change of a disc, and the state that travels.",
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
        if not os.path.exists(path):
            continue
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
    global PROGRAM, OURS
    args = sys.argv[1:]
    if "--ours" in args:
        args.remove("--ours")
        OURS = True
    if args[0] == "--write":
        return write(*args[1:])
    where = args.pop(args.index("--json") + 1) if "--json" in args else None
    PROGRAM, *pages = [a for a in args if a != "--json"]
    out = []
    for page, what, f in CLAIMS:
        if pages and page not in pages:
            continue
        APART.clear()
        try:
            f()
            got = None
        except Absent as e:
            print(f"     NOT ASKED  {page}: {what}: {e}", flush=True)
            continue
        except (AssertionError, Ended, subprocess.TimeoutExpired, KeyError, IndexError, TypeError, ValueError, OSError, struct.error) as e:
            got = f"{type(e).__name__}: {e}"
        out.append({"page": page, "what": what, "wrong": got})
        print(f"{'NOT AS IT SAYS' if got else ' apart, as said' if APART else '  as it says'}  {page}: {what}{'' if got is None else chr(10) + '        ' + got}", flush=True)
    wrong = sum(o["wrong"] is not None for o in out)
    print(f"{len(out) - wrong} of {len(out)} as the pages say")
    if where:
        json.dump(out, open(where, "w"), indent=1)
    sys.exit(wrong != 0)


if __name__ == "__main__":
    main()
