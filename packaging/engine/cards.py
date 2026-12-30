#!/usr/bin/env python3
"""Whether each network card of ours answers as that of a QEMU: the same questions to both, and what is not the same.

    packaging/engine/cards.py THEIRS OURS OUT [--cards e1000,...] [--rounds 200] [--seed 1]

THEIRS is a qemu-system-x86_64 that is run, never read. Of each card it compares its configuration, how big its areas are, every register after a reset, its EEPROM and its PHY, what is left of ones that are written in every
register, the registers after a reset by the card itself, and then ROUNDS times a hundred reads and writes by chance. OUT/cards.md has the figures, and OUT/NAME.txt each difference, of which the first of each register is said.
A person says of each difference which one is right, in cards-known.tsv: the card, what was asked, the places, theirs, ours, and why ours stays. The rows of "bits" say which bits of a register are not compared in the rounds
by chance. What is not in that file is a fault, and is written in OUT/new.tsv in the same form."""
import argparse, collections, os, random, re, sys, traceback
import pages

# The name, its areas as (BAR, whether of ports, how much of it is asked, size of each), and the driver of its own parts.
INTEL = [(0, False, 0x20000, 4)]
E100 = [(0, False, 0x40, 1)]
ALL = {
    "e1000": (INTEL, "e1000"), "e1000-82544gc": (INTEL, "e1000"), "e1000-82545em": (INTEL, "e1000"), "e1000e": (INTEL + [(3, False, 0x4000, 4)], "e1000e"), "igb": (INTEL + [(3, False, 0x4000, 4)], "igb"),
    "rtl8139": ([(1, False, 0x100, 1)], "rtl8139"), "ne2k_pci": ([(0, True, 0x20, 1)], "ne2k"), "pcnet": ([(1, False, 0x20, 2)], "pcnet"), "tulip": ([(1, False, 0x80, 4)], "tulip"),
    "vmxnet3": ([(0, False, 0x1000, 4), (1, False, 0x200, 4), (2, False, 0x1000, 4)], None),
    **{m: (E100, "e100") for m in "i82550 i82551 i82557a i82557b i82557c i82558a i82558b i82559a i82559b i82559c i82559er i82562 i82801".split()},
}
# The program that starts from the network is not of the card, and may not be in this computer.
NO_ROM = ",romfile="
DEVICE, MEMORY, PORTS = 4, 0xE0000000, 0xC000


# What a program is started with: that of Debian has no `qtest`, and then its processors do not run because it is held. Then no clock goes forward, in either of the two.
HOW = {}


def ways(program):
    for way in (("qtest", ()), ("tcg", ("-S",))):
        try:
            with pages.Machine("-machine", "q35", "-nodefaults", *way[1], accel=way[0], program=program) as m:
                m.rd("readl", 0)
            return way
        except Exception as e:
            print(f"{program} with {way[0]}: {e!r}"[:300], flush=True)
    sys.exit(f"{program} cannot be asked")


class Card:
    def __init__(self, program, name, more=""):
        self.areas, self.how = ALL[name]
        self.m = pages.Machine("-machine", "q35", "-nodefaults", "-m", "64", "-netdev", "hubport,id=n0,hubid=0", "-device", f"{name},netdev=n0,mac=52:54:00:12:34:56,addr=4{more}", *HOW[program][1], accel=HOW[program][0], program=program)
        self.at = {}

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.m.__exit__()

    def config(self, reg, size=4, value=None):
        return self.m.pci(DEVICE, 0, reg, size, value)

    def place(self):
        """Its BARs where nobody else is, and how big each one is."""
        sizes = []
        for n in range(6):
            self.config(0x10 + 4 * n, 4, 0xFFFFFFFF)
            got = self.config(0x10 + 4 * n)
            sizes.append(got)
            at = PORTS + 0x400 * n if got & 1 else MEMORY + 0x100000 * n
            # The upper half of one of 64 bits.
            if n and sizes[n - 1] & 7 == 4 and self.at.get(n - 1):
                at = 0
            self.config(0x10 + 4 * n, 4, at if got else 0)
            self.at[n] = at if got else 0
        self.config(4, 2, 7)
        return sizes

    def read(self, area, at):
        bar, ports, _, size = area
        letter = {1: "b", 2: "w", 4: "l"}[size]
        return self.m.rd(("in" if ports else "read") + letter, self.at[bar] + at)

    def write(self, area, at, value):
        bar, ports, _, size = area
        letter = {1: "b", 2: "w", 4: "l"}[size]
        self.m.wr(("out" if ports else "write") + letter, self.at[bar] + at, value)

    def every(self):
        for area in self.areas:
            for at in range(0, area[2], area[3]):
                yield area, at, f"{'port' if area[1] else 'register'} {area[0]}:{at:05x}"

    # ------------------------------------------------ what each one has of its own

    def l(self, at, value=None):
        if value is None:
            return self.m.rd("readl", self.at[0] + at)
        self.m.wr("writel", self.at[0] + at, value)

    def own(self):
        return getattr(self, "own_" + self.how)() if self.how else {}

    def own_e1000(self, shift=8, done=1 << 4):
        out = {}
        for n in range(64):
            self.l(0x14, n << shift | 1)
            got = self.l(0x14)
            out[f"EEPROM {n:02x}"] = (got >> 16, bool(got & done))
        for n in range(32):
            self.l(0x20, 1 << 21 | n << 16 | 2 << 26)
            out[f"PHY {n:02x}"] = self.l(0x20)
        self.l(0x20, 2 << 21 | 2 << 16 | 2 << 26)
        out["another PHY"] = self.l(0x20)
        return out

    def own_igb(self):
        return self.own_e1000(2, 2)

    def own_e1000e(self):
        out = self.own_e1000(2, 2)
        for page in (0, 2, 3, 5, 6, 193, 769, 776, 778):
            self.l(0x20, 1 << 21 | 31 << 16 | 1 << 26 | page)
            for n in range(32):
                self.l(0x20, 1 << 21 | n << 16 | 2 << 26)
                out[f"PHY page {page}, {n:02x}"] = self.l(0x20)
        return out

    def serial(self, put, get, orders, words):
        """Reads an EEPROM of Microwire. `put(select, clock, data)`."""
        out = {}
        bits = words.bit_length() - 1
        for n in range(words):
            put(0, 0, 0)
            put(1, 0, 0)
            for i in reversed(range(3 + bits)):
                d = (orders << bits | n) >> i & 1
                put(1, 0, d)
                put(1, 1, d)
            value = 0
            for _ in range(16):
                put(1, 0, 0)
                put(1, 1, 0)
                value = value << 1 | get()
            put(0, 0, 0)
            out[f"EEPROM {n:02x}"] = value
        return out

    def own_e100(self):
        b = self.at[0]
        put = lambda s, c, d: self.m.wr("writew", b + 0xE, s << 1 | c | d << 2)
        out = self.serial(put, lambda: self.m.rd("readw", b + 0xE) >> 3 & 1, 6, 64)
        for n in range(32):
            self.l(0x10, 2 << 26 | 1 << 21 | n << 16)
            out[f"PHY {n:02x}"] = self.l(0x10)
        return out

    def own_rtl8139(self):
        b = self.at[1]
        put = lambda s, c, d: self.m.wr("writeb", b + 0x50, 0x80 | s << 3 | c << 2 | d << 1)
        out = self.serial(put, lambda: self.m.rd("readb", b + 0x50) & 1, 6, 64)
        self.m.wr("writeb", b + 0x50, 0)
        return out

    def own_tulip(self):
        b = self.at[1] + 0x48
        put = lambda s, c, d: self.m.wr("writel", b, 0x4800 | s | c << 1 | d << 2)
        out = self.serial(put, lambda: self.m.rd("readl", b) >> 3 & 1, 6, 64)
        self.m.wr("writel", b, 0)
        for n in range(32):
            def bit(d):
                self.m.wr("writel", b, d << 17)
                self.m.wr("writel", b, d << 17 | 1 << 16)
            for _ in range(32):
                bit(1)
            for i in reversed(range(14)):
                bit((0b0110 << 10 | 1 << 5 | n) >> i & 1)
            value = 0
            for _ in range(18):
                self.m.wr("writel", b, 1 << 18)
                value = value << 1 | self.m.rd("readl", b) >> 19 & 1
                self.m.wr("writel", b, 1 << 18 | 1 << 16)
            out[f"PHY {n:02x}"] = value & 0xFFFF
        return out

    def own_ne2k(self):
        b, out = self.at[0], {}
        w = lambda at, v: self.m.wr("outb", b + at, v)
        w(0, 0x21)
        w(0xE, 0x49)
        for at, v in ((8, 0), (9, 0), (0xA, 0x40), (0xB, 0), (0, 0x0A)):
            w(at, v)
        for n in range(0x20):
            out[f"PROM {n:02x}"] = self.m.rd("inw", b + 0x10)
        for page in range(4):
            w(0, 0x21 | page << 6)
            for n in range(16):
                out[f"page {page}, {n:02x}"] = self.m.rd("inb", b + n)
        w(0, 0x21)
        return out

    def own_pcnet(self):
        b, out = self.at[1], {}
        self.m.rd("readw", b + 0x14)
        for n in range(128):
            self.m.wr("writew", b + 0x12, n)
            out[f"CSR {n}"] = self.m.rd("readw", b + 0x10)
        for n in range(64):
            self.m.wr("writew", b + 0x12, n)
            out[f"BCR {n}"] = self.m.rd("readw", b + 0x16)
        for n in range(32):
            self.m.wr("writew", b + 0x12, 33)
            self.m.wr("writew", b + 0x16, 0x20 | n)
            self.m.wr("writew", b + 0x12, 34)
            out[f"PHY {n:02x}"] = self.m.rd("readw", b + 0x16)
        return out

    def reset(self):
        """As its driver would do it."""
        if self.how in ("e1000", "e1000e", "igb"):
            self.l(0, self.l(0) | 1 << 26)
        elif self.how == "e100":
            self.l(8, 0)
        elif self.how == "rtl8139":
            self.m.wr("writeb", self.at[1] + 0x37, 0x10)
        elif self.how == "tulip":
            self.m.wr("writel", self.at[1], 1)
        elif self.how == "pcnet":
            self.m.rd("readw", self.at[1] + 0x14)
        elif self.how == "ne2k":
            self.m.wr("outb", self.at[0] + 0x1F, 0)
            self.m.rd("inb", self.at[0] + 0x1F)
        else:
            self.m.wr("writel", self.at[1] + 0x20, 0xCAFE0002)


def places(text):
    """'10 20-2c' with a step of 4, or of what is after a slash."""
    text, _, step = text.partition("/")
    step = int(step or 4)
    for part in text.split():
        a, _, b = part.partition("-")
        yield from range(int(a, 16), int(b or a, 16) + 1, step)


def parts(key):
    """What was asked, and where: 'after ones, register 0:00010' is ('after ones, register 0', 16)."""
    m = re.fullmatch(r"(.*?)(?::| )([0-9a-f]{2,5})", key)
    return (m[1], int(m[2], 16)) if m else (key, 0)


def show(v):
    return f"{v:x}" if type(v) is int else str(v)


def known_ones():
    """What a person has said, and the bits that are not compared."""
    known, bits = {}, {}
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "cards-known.tsv"), encoding="utf-8") as f:
        for line in f.read().splitlines()[1:]:
            cards, what, where, theirs, ours, _ = line.split("\t")
            for card in cards.split(","):
                for at in places(where):
                    if what.startswith("bits of "):
                        bits[card, what[8:], at] = int(theirs, 16)
                    else:
                        known.setdefault((card, what, at), set()).add((theirs, ours))
    return known, bits


def grouped(rows):
    """Those with the same answer in one line."""
    out = collections.OrderedDict()
    for card, what, at, t, o in rows:
        out.setdefault((card, what, t, o), []).append(at)
    for (card, what, t, o), v in out.items():
        step = min((b - a for a, b in zip(v, v[1:]) if b > a), default=4)
        step = step if step in (1, 2, 4) else 4
        runs = []
        for at in v:
            if runs and at == runs[-1][1] + step:
                runs[-1][1] = at
            else:
                runs.append([at, at])
        yield "\t".join((card, what, " ".join(f"{a:x}" if a == b else f"{a:x}-{b:x}" for a, b in runs) + ("" if step == 4 else f"/{step}"), t, o, "?"))


def quiet(c):
    """All that can be asked without writing by chance, by its name."""
    out = {f"configuration {n:02x}": c.config(n) for n in range(0, 256, 4)}
    for n, got in enumerate(c.place()):
        out[f"size of BAR {n}"] = got
    for area, at, name in c.every():
        out[f"after a reset, {name}"] = c.read(area, at)
    for what, got in c.own().items():
        out[what] = got
    return out


# What a write of ones begins, and is not of a register: whole resets, and work with memory.
NOT_ONES = {"e1000": [0, 4], "e1000e": [0, 4], "igb": [0, 4], "e100": [2, 3, 8, 9, 10, 11], "rtl8139": [0x37], "tulip": [0], "pcnet": [], "ne2k": [0x1F]}


def ones(c):
    c.place()
    out = {}
    c.config(4, 2, 3)
    for area, at, name in c.every():
        if at in NOT_ONES.get(c.how, []):
            continue
        c.write(area, at, (1 << 8 * area[3]) - 1)
        out[f"after ones, {name}"] = c.read(area, at)
    out["configuration, command and state after ones"] = c.config(4)
    c.reset()
    for area, at, name in c.every():
        out[f"after its own reset, {name}"] = c.read(area, at)
    return out


def chance(c, seed, live, hidden):
    """A hundred writes and reads. `live`: the places where there is something."""
    r = random.Random(seed)
    c.place()
    if r.random() < 0.7:
        # Its own work with the memory is there too, over one with things by chance.
        c.m.ask(f"write 0x100000 4096 0x{r.randbytes(4096).hex()}")
    else:
        c.config(4, 2, 3)
    out = {}
    for n in range(100):
        area, at, name = r.choice(live)
        if r.random() < 0.6:
            bits = 8 * area[3]
            value = r.choice([r.getrandbits(bits), 1 << r.randrange(bits), (1 << bits) - 1, 0, 0x100000 + 16 * r.randrange(64), r.randrange(64)]) & (1 << bits) - 1
            c.write(area, at, value)
            out[f"{n}: {name} := {value:x}"] = None
        else:
            out[f"{n}: {name}"] = c.read(area, at) & ~hidden.get(name, 0)
        if r.random() < 0.1 and all(way == "qtest" for way, _ in HOW.values()):
            c.m.ask(f"clock_step {r.randrange(1, 3_000_000)}")
    # Each letter and number of the memory that it could have written.
    out["memory"] = c.m.ask("read 0x100000 4096")
    return out


def main():
    a = argparse.ArgumentParser()
    for n in ("theirs", "ours", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--cards", default=",".join(ALL))
    a.add_argument("--rounds", type=int, default=200)
    a.add_argument("--seed", type=int, default=1)
    a = a.parse_args()
    os.makedirs(a.out, exist_ok=True)
    HOW.update((p, ways(p)) for p in (a.theirs, a.ours))
    known, bits = known_ones()
    news = []
    lines = ["| Card | Asked of both | The same | Ours is right | After ones and a reset | The same | Ours is right | Rounds by chance | The same |", "|---|---|---|---|---|---|---|---|---|"]
    for name in a.cards.split(","):
        found, row = [], [name]

        def both(what, *more):
            got = []
            for program in (a.theirs, a.ours):
                try:
                    with Card(program, name, NO_ROM if program == a.theirs else "") as c:
                        got.append(what(c, *more))
                except Exception as e:
                    got.append({"it broke": f"{'theirs' if program == a.theirs else 'ours'}: {e!r}"[:300]})
            keys = list(dict.fromkeys([*got[0], *got[1]]))
            bad = [(k, got[0].get(k), got[1].get(k)) for k in keys if got[0].get(k) != got[1].get(k)]
            return got, len(keys), bad

        try:
            for what in (quiet, ones):
                _, n, bad = both(what)
                more = [(name, *parts(k), show(t), show(o)) for k, t, o in bad]
                more = [x for x in more if (x[3], x[4]) not in known.get(x[:3], ())]
                news += more
                row += [n, n - len(bad), len(bad) - len(more)]
                found += [f"{k}: theirs {show(t)}, ours {show(o)}" for k, t, o in bad]
            with Card(a.theirs, name, NO_ROM) as c:
                c.place()
                live = []
                c.config(4, 2, 3)
                for area, at, what in c.every():
                    was = c.read(area, at)
                    c.write(area, at, 0x5A5A5A5A & (1 << 8 * area[3]) - 1)
                    if was or c.read(area, at):
                        live.append((area, at, what))
            hidden = {k: bits.get((name, *parts(k)), 0) for _, _, k in live}
            good, first = 0, collections.Counter()
            for n in range(a.rounds):
                (theirs, ours), _, bad = both(chance, f"{a.seed}-{name}-{n}", live, hidden)
                if not bad:
                    good += 1
                    continue
                k, t, o = bad[0]
                where = k.split(": ", 1)[-1]
                first[where] += 1
                if first[where] <= 3:
                    before = [f"{q} {'' if v is None else show(v)}".rstrip() for q, v in theirs.items() if q != "memory"]
                    cut = next((i for i, q in enumerate(before) if q.startswith(k)), len(before))
                    if k == "memory" and t and o:
                        at = next((i for i, (x, y) in enumerate(zip(t, o)) if x != y), 0)
                        t, o = f"at {(at - 5) // 2:x}: {t[at:at+32]}", f"{o[at:at+32]}"
                    found.append(f"by chance {n}, {k}: theirs {show(t)}, ours {show(o)}\n    " + "\n    ".join(before[:cut + 1]))
            row += [a.rounds, good]
            news += [(name, f"by chance, {parts(k)[0]}", parts(k)[1], "", "") for k in first]
            found.append("the first difference of each round, by its place: " + ", ".join(f"{k} {v}" for k, v in first.most_common()))
        except Exception:
            traceback.print_exc(file=sys.stdout)
            row.append("it broke")
            news.append((name, "it broke", 0, "", ""))
        lines.append("| " + " | ".join(map(str, row)) + " |")
        print(lines[-1], flush=True)
        with open(f"{a.out}/{name}.txt", "w") as f:
            f.write("\n".join(found) + "\n")
        short = [x for x in found if not x.startswith("by chance")]
        print("\n".join(short[:60]) + (f"\n... and {len(short) - 60} more" if len(short) > 60 else ""), flush=True)
        for x in [x for x in found if x.startswith("by chance")][:4]:
            print("\n".join(x.splitlines()[:1] + x.splitlines()[-8:]))
        with open(f"{a.out}/cards.md", "w") as f:
            f.write("\n".join(lines) + "\n")
    print("\n".join(lines))
    with open(f"{a.out}/new.tsv", "w") as f:
        f.writelines(x + "\n" for x in grouped(news))
    sys.exit(f"{len(news)} answers that are not those of theirs, of which nobody has said why: see new.tsv" if news else 0)


if __name__ == "__main__":
    main()
