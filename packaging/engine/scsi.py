#!/usr/bin/env python3
"""What a program answers to SCSI commands, through its virtio-scsi: scsi.py PROGRAM > qemu.txt

It is what `crates/oxhive-engine-drives/src/scsi/tests.rs` compares ours with. A line with `=` begins a machine: the place of each unit, what it is, and the bytes of its drive (none if there is no disc, with an `r` if it is only to be read).
Each of the others is a command: its place, its bytes, the room that it has (`<`) or what it is given (`>`), and what came: 1 if the room was not enough, the status, the key, code and qualifier of the sense, and the first 300 bytes, or a `?` if it does not say how many there are.
In all of them `(00*12)` is a byte so many times."""
import os, re, struct, sys, tempfile, time
import pages
from pages import Machine, STILL
BASE, RING, HEAD, DATA, ANS = 0xC000, 0x100000, 0x110000, 0x200000, 0x111000


class Scsi(Machine):
    def __init__(self, *more):
        words = []
        for k, v in zip(more, more[1:]):
            if k == "-drive":
                path = re.search("file=([^,]*)", v).group(1)
                drive = f"{os.path.getsize(path)}{'r' if 'readonly' in v else ''}"
            elif k == "-device":
                kind, *of = v.split(",")
                of = dict(o.split("=") for o in of)
                # Without another name, that of its drive.
                if "drive" in of and "serial" not in of and "device_id" not in of:
                    of["device_id"] = of["drive"]
                words.append(":".join([f"0.{of.get('lun', 0)}", kind[5:], *(f"{n}={w}" for n, w in of.items() if n not in ("drive", "id", "lun", "scsi-id"))]) + "," + (drive if "drive" in of else ""))
        print("=", *words)
        super().__init__("-M", "pc", "-m", "64", "-nodefaults", "-device", "virtio-scsi-pci,id=s,addr=5,num_queues=1", *more, *STILL["args"], accel=STILL["accel"])
        self.pci(5, 0, 0x10, 4, BASE | 1)
        self.pci(5, 0, 4, 2, 7)
        for v in (0, 1, 3):
            self.wr("outb", BASE + 0x12, v)
        self.wr("outl", BASE + 4, 0)
        self.wr("outw", BASE + 0xE, 2)
        self.size = self.rd("inw", BASE + 0xC)
        self.wr("outl", BASE + 8, RING >> 12)
        self.wr("outb", BASE + 0x12, 7)
        self.n = 0

    def put(self, at, d):
        self.ask(f"write {at:#x} {len(d):#x} 0x{bytes(d).hex()}")

    def take(self, at, n):
        return bytes.fromhex(self.ask(f"read {at:#x} {n:#x}").split()[1][2:])

    def cmd(self, cdb, take=0, give=b"", lun=0, target=0):
        h = bytes([1, target, 0x40 | lun >> 8, lun & 255, 0, 0, 0, 0]) + struct.pack("<QBBB", self.n, 0, 0, 0) + bytes(cdb).ljust(32, b"\0")
        self.put(HEAD, h)
        self.put(ANS, bytes(108))
        if take:
            self.put(DATA, b"\xcc" * take)
        if give:
            self.put(DATA, give)
        d = [(HEAD, 51, 0)] + ([(DATA, len(give), 0)] if give else []) + [(ANS, 108, 2)] + ([(DATA, take, 2)] if take else [])
        self.put(RING, b"".join(struct.pack("<QIHH", a, l, f | (1 if i + 1 < len(d) else 0), i + 1) for i, (a, l, f) in enumerate(d)))
        q = self.size
        av = RING + 16 * q
        used = (av + 6 + 2 * q + 4095) & ~4095
        self.put(av + 4 + 2 * (self.n % q), bytes(2))
        self.n += 1
        self.put(av + 2, struct.pack("<H", self.n & 0xFFFF))
        self.wr("outw", BASE + 0x10, 2)
        for _ in range(200):
            if struct.unpack("<H", self.take(used + 2, 2))[0] == self.n & 0xFFFF:
                break
            time.sleep(0.01)
        else:
            raise SystemExit("it does not answer")
        s = self.take(ANS, 108)
        sl, res, _, st, rs = struct.unpack("<IIHBB", s[:12])
        sense = s[12:12 + sl]
        n = take - res if take and not rs and not st else 0
        # With more room than what is read it says that a negative number is left.
        return rs, st, bytes((sense[2], sense[12], sense[13])) if sl else b"", self.take(DATA, take)[:min(n, 300)] if n >= 0 else None


def short(b):
    out = []
    for n in b:
        if out and out[-1][0] == n:
            out[-1][1] += 1
        else:
            out.append([n, 1])
    return "".join(f"{n:02x}" * c if c < 6 else f"({n:02x}*{c})" for n, c in out) or "-"


def show(name, m, cdb, take=0, give=b"", lun=0, target=0):
    if target:
        return
    rs, st, sense, data = m.cmd(cdb, take, give, lun)
    # Nothing was written there.
    if data and set(data) == {0xCC}:
        data = b""
    print(f"0.{lun}", bytes(cdb).hex(), f"<{take}" if take else f">{short(give)}" if give else "-", rs, st, sense.hex() or "-", "?" if data is None else short(data))


def cdb(op, *b):
    size = 6 if op < 0x20 else 10 if op < 0x60 else 12 if 0xA0 <= op < 0xC0 else 16
    return bytes([op, *b]).ljust(size, b"\0")


def run(name, m, take, *all, **k):
    for a in all:
        show(name, m, cdb(*a), **({"take": take} if take else {}), **k)


def inq(n, m):
    for size in (0, 4, 5, 35, 36, 37, 96, 255):
        show(n, m, cdb(0x12, 0, 0, 0, size), take=max(size, 1))
    run(n, m, 255, *[(0x12, 1, pg, 0, 255) for pg in (0, 0x80, 0x83, 0xB0, 0xB1, 0xB2, 0x86, 0x89, 1)])
    run(n, m, 96, (0x12, 1, 0x83, 0, 10), (0x12, 0, 1, 0, 96), (0x12, 2, 0, 0, 96))


def modes(n, m):
    for pg in (1, 2, 3, 4, 5, 8, 0x0A, 0x0D, 0x0E, 0x1A, 0x1C, 0x2A, 0x30, 0x3F, 0):
        run(n, m, 256, *[(0x5A, 0, pc << 6 | pg, 0, 0, 0, 0, 1, 0) for pc in range(4)])
        run(n, m, 255, (0x1A, 0, pg, 0, 255), (0x1A, 8, pg, 0, 255))
    run(n, m, 256, (0x5A, 0x10, 8, 0, 0, 0, 0, 1, 0), (0x1A, 0, 8, 0xFF, 255), (0x1A, 0, 8, 0, 6))


tmp = tempfile.mkdtemp()


def f(name, size):
    p = f"{tmp}/{name}"
    with open(p, "wb") as h:
        h.write(bytes(i // 512 & 255 for i in range(65536)))
        h.truncate(size)
    return p


hd, cd, dvd = f("hd", 16 << 20), f("cd", 1 << 20), f("dvd", 1 << 30)


def disk(id, path, kind, more="", drive=""):
    return "-drive", f"if=none,id={id},format=raw,file={path}{drive}", "-device", f"{kind},drive={id}{more}"


def ready(n, m, times=3, **k):
    run(n, m, 0, *[(0,)] * times, **k)


SIZE16 = (0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32)
FULL, ZERO = b"\x5a" * 512, bytes(512)


def a_disk():
    n = "hd"
    with Scsi(*disk("a", hd, "scsi-hd", ",id=dev,serial=S123", ",discard=unmap")) as m:
        run(n, m, 36, (0x12, 0, 0, 0, 36))
        ready(n, m)
        run(n, m, 252, (3, 0, 0, 0, 18), (3, 1, 0, 0, 18), (3, 0, 0, 0, 252))
        inq(n, m)
        modes(n, m)
        run(n, m, 8, (0x25,), (0x25, 0, 0, 0, 0, 1))
        run(n, m, 32, SIZE16, (0x9E, 0x11, *SIZE16[2:]), (0x9E, 0x12, *SIZE16[2:]), (*SIZE16[:13], 12))
        run(n, m, 16, *[(0xA0, 0, k, 0, 0, 0, 0, 0, 0, 16) for k in range(4)], (0xA0, 0, 0, 0, 0, 0, 0, 0, 0, 15))
        # It has 32768 blocks.
        at = lambda hi, lo, count, flag=0, op=0x28: (op, flag, 0, 0, hi, lo, 0, 0, count)
        run(n, m, 512, at(0, 3, 1), at(0x7F, 0xFF, 1), at(0x7F, 0xFF, 2), at(0, 3, 2), *[at(0, 3, 1, flag) for flag in (1, 2, 8, 0x10, 0x20)])
        run(n, m, 1024, at(0x7F, 0xFF, 2), at(0, 3, 1))
        run(n, m, 0, at(0x80, 0, 0), at(0x80, 1, 0))
        run(n, m, 512, (8, 0, 0, 5, 1), (8, 0xE0, 0, 5, 1), (0xA8, 0, 0, 0, 0, 6, 0, 0, 0, 1), (0x88, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 1), (0x88, 0, 1, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 1))
        run(n, m, 131072, (8, 0, 0, 5, 0))
        w = lambda *a, op=0x2A: at(*a, op=op)
        run(n, m, 0, w(1, 0, 1), w(1, 1, 1, 8), w(1, 2, 1, op=0x2E), w(1, 2, 1, 2, op=0x2E), w(0x80, 0, 1), w(1, 0, 2), w(1, 0, 1, 0x20), give=FULL)
        run(n, m, 512, at(1, 1, 1), w(1, 0, 1))
        run(n, m, 0, *[at(0, 0, 1, flag, op=0x2F) for flag in (0, 2, 4, 6, 0x20)], at(0x80, 0, 1, op=0x2F), (0x8F, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1), (0xAF, 0, 0, 0, 0, 0, 0, 0, 0, 1))
        run(n, m, 0, at(0, 0, 1, 2, op=0x2F), give=FULL)
        same = lambda *a: at(*a, op=0x41)
        run(n, m, 0, same(2, 0, 8), same(2, 0, 8, 8), same(2, 0, 0), same(0x7F, 0xFF, 2), *[same(2, 0, 1, flag) for flag in (1, 2, 4, 0x10, 0xE0)], give=ZERO)
        run(n, m, 0, same(2, 0, 8), same(2, 0, 8, 8), (0x93, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 8), give=FULL)
        run(n, m, 0, (0x93, 1, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 8), (0x93, 9, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 8))

        def unmap(*r, a=None, b=None, flag=0):
            x = b"".join(struct.pack(">QII", *q, 0) for q in r)
            g = struct.pack(">HHI", len(x) + 6 if a is None else a, len(x) if b is None else b, 0) + x
            show(n, m, cdb(0x42, flag, 0, 0, 0, 0, 0, len(g) >> 8, len(g) & 255), give=g)
        for args, k in ((((8, 8),), {}), (((8, 8), (32767, 2), (16, 8)), {}), (((8, 8),), {"flag": 1}), ((), {}), (((8, 8),), {"a": 5}), (((8, 8),), {"b": 40}), (((8, 8),), {"b": 15}), (((1 << 62, 8),), {}), (((8, 0),), {})):
            unmap(*args, **k)
        run(n, m, 0, (0x42,))
        run(n, m, 0, (0x42, 0, 0, 0, 0, 0, 0, 0, 4), give=bytes(4))
        run(n, m, 0, (0x35,), (0x35, 2, 0, 0, 0x80, 1, 0, 0, 1), (0x91,), (0x2B, 0, 0, 0, 0, 1), (0x2B, 0, 0, 0, 0x80, 0), (0x2B, 0, 0, 1, 0, 0), *[(0x1B, 0, 0, 0, k) for k in (0, 1, 2, 3, 0x10)], (0x1E, 0, 0, 0, 1), (0x1E,), (0x16,), (0x17,), (0x56,), (0x57,), (4,), (4, 0x10),
            *[(op,) for op in (1, 7, 0xB, 0x1D, 0x34, 0x37, 0x3C, 0x4D, 0x53, 0x5E, 0x5F, 0x89, 0x90, 0xBD, 0xFF)], (0xA3, 0xC), (0xA3, 0xA), (0x46, 0, 0, 0, 0, 0, 0, 0, 32))

        # MODE SELECT.
        def page(wce, size=0x12, head=4):
            return bytes(head) + bytes([8, size, 4 if wce else 0]) + bytes(size - 1)
        for a, g in (((0x15, 0x10, 0, 0, 24), page(0)), ((0x1A, 8, 8, 0, 255), None), ((0x15, 0x10, 0, 0, 24), page(1)), ((0x15, 0, 0, 0, 24), page(1)), ((0x15, 0x11, 0, 0, 24), page(1)), ((0x15, 0x10, 0, 0, 24), page(1, 0x11) + b"\0"),
                     ((0x15, 0x10, 0, 0, 24), bytes(4) + b"\x08\x12\x05" + bytes(17)), ((0x15, 0x10, 0, 0, 10), bytes(10)), ((0x15, 0x10, 0, 0, 4), bytes(4)), ((0x15, 0x10, 0, 0, 3), bytes(3)), ((0x15, 0x10), None), ((0x15, 0x10, 0, 0, 12), bytes(4) + b"\x01\x06" + bytes(6)),
                     ((0x15, 0x10, 0, 0, 12), bytes([0, 0, 0, 8]) + bytes(8)), ((0x15, 0x10, 0, 0, 12), bytes([0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 16, 0])), ((0x55, 0x10, 0, 0, 0, 0, 0, 0, 28), page(0, head=8)), ((0x15, 0x10, 0, 0, 24), page(1))):
            show(n, m, cdb(*a), **({"give": g} if g else {"take": 255} if a[0] == 0x1A else {}))
        # Units and targets that are not there.
        run(n, m, 36, (0x12, 0, 0, 0, 36), (0x12, 1, 0, 0, 36), (0x12, 1, 0x83, 0, 36), (0xA0, 0, 0, 0, 0, 0, 0, 0, 0, 16), (3, 0, 0, 0, 18), lun=3)
        run(n, m, 512, at(0, 0, 1), lun=3)
        run(n, m, 0, (0,), lun=3)
        run(n, m, 0, (0,), target=1)


def another_disk():
    n = "hd4k"
    more = ",removable=on,rotation_rate=1,dpofua=on,wwn=0x5000c50015ea71aa,port_wwn=0x5000c50015ea71ab,port_index=2,logical_block_size=4096,physical_block_size=4096,vendor=ven,product=prod,ver=9.9,device_id=devid,max_io_size=1048576,min_io_size=8192,opt_io_size=65536"
    with Scsi(*disk("a", hd, "scsi-hd", more), *disk("b", cd, "scsi-hd", ",scsi-id=0,lun=2", ",readonly=on")) as m:
        ready(n, m)
        inq(n, m)
        run(n, m, 256, (0x5A, 0, 8, 0, 0, 0, 0, 1, 0), (0x5A, 0, 4, 0, 0, 0, 0, 1, 0), (0xA0, 0, 0, 0, 0, 0, 0, 0, 0, 64))
        run(n, m, 8, (0x25,))
        run(n, m, 32, SIZE16)
        run(n, m, 0, (0x1B, 0, 0, 0, 2), (0,))
        run(n, m, 4096, (0x28, 0, 0, 0, 0, 0, 0, 0, 1))
        run(n, m, 0, (0x1B, 0, 0, 0, 3), (0,), (0,))
        n = "ro"
        ready(n, m, lun=2)
        run(n, m, 256, (0x5A, 0, 8, 0, 0, 0, 0, 1, 0), lun=2)
        run(n, m, 0, (0x2A, 0, 0, 0, 1, 0, 0, 0, 1), (0x41, 0, 0, 0, 2, 0, 0, 0, 1), give=ZERO, lun=2)
        run(n, m, 0, (0x42, 0, 0, 0, 0, 0, 0, 0, 24), give=struct.pack(">HHIQII", 22, 16, 0, 8, 8, 0), lun=2)
        run(n, m, 0, (0x2A, 0, 0, 0, 1), lun=2)
        run(n, m, 512, (0x28, 0, 0, 0xFF, 0, 0, 0, 0, 1), lun=2)


EVENTS = (0x4A, 1, 0, 0, 0x10, 0, 0, 1, 0)


def a_cd(n, path, more):
    with Scsi(*disk("a", path, "scsi-cd", more)) as m:
        run(n, m, 36, (0x12, 0, 0, 0, 36))
        ready(n, m)
        if n == "cd":
            inq(n, m)
            modes(n, m)
        run(n, m, 8, (0x25,))
        run(n, m, 32, SIZE16)
        run(n, m, 256, *[(0x43, t, k, 0, 0, 0, tr, 1, 0) for t, k, tr in ((0, 0, 0), (2, 0, 0), (0, 0, 0xAA), (0, 0, 5), (0, 1, 0), (0, 2, 0), (2, 2, 0), (0, 3, 0))], (0x43, 0, 0, 0, 0, 0, 0, 1, 0, 0x40), (0x43, 0, 0, 0, 0, 0, 0, 1, 0, 0x80),
            *[(0x46, t, 0, k, 0, 0, 0, 1, 0) for t, k in ((0, 0), (1, 0), (2, 1), (0, 3), (3, 0))], EVENTS, EVENTS, (0x4A, 1, 0, 0, 0, 0, 0, 1, 0), (0x4A, 1, 0, 0, 0x40, 0, 0, 1, 0), (0x4A, 0, 0, 0, 0x10, 0, 0, 1, 0),
            *[(0x51, k, 0, 0, 0, 0, 0, 1, 0) for k in (0, 1, 2)], (0x52, 1, 0, 0, 0, 1, 0, 1, 0), *[(0xAD, 0, 0, 0, 0, 0, 0, k, 1, 0) for k in (0, 1, 2, 3, 4, 5, 0xFF)], (0xAD, 0, 0, 0, 0, 0, 1, 0, 1, 0), (0xAD, 1, 0, 0, 0, 0, 0, 0, 1, 0))
        run(n, m, 2052, (0xAD, 0, 0, 0, 0, 0, 0, 0, 8, 4))
        run(n, m, 24, (0xBD, 0, 0, 0, 0, 0, 0, 0, 0, 8), (0x44, 0, 0, 0, 0, 0, 0, 0, 8), (0x42, 2, 0x40, 1, 0, 0, 0, 0, 16), (0xAC, 0, 0, 0, 0, 0, 0, 0, 0, 1))
        run(n, m, 0, (0xBB, 0, 0xFF, 0xFF))
        run(n, m, 2352, (0xBE, 4, 0, 0, 0, 1, 0, 0, 1, 0x10), (0xBE, 0, 0, 0, 0, 1, 0, 0, 1, 0xF8), (0x28, 0, 0, 0, 0, 1, 0, 0, 1), (0xA8, 0, 0, 0, 0, 1, 0, 0, 0, 1), (0x28, 0, 0, 0xFF, 0, 1, 0, 0, 1))
        run(n, m, 0, (0x2A, 0, 0, 0, 0, 1, 0, 0, 1), give=bytes(2048))
        run(n, m, 0, (0x1E, 0, 0, 0, 1), (0x1B, 0, 0, 0, 2))
        run(n, m, 256, (0x5A, 0, 0x2A, 0, 0, 0, 0, 1, 0))
        run(n, m, 0, (0x1E,), (0x1B, 0, 0, 0, 2), (0,))
        run(n, m, 256, EVENTS, (0x25,))
        run(n, m, 0, (0x1B, 0, 0, 0, 3), (0,), (0,))
        run(n, m, 256, EVENTS)


def an_empty_one():
    n = "empty"
    with Scsi("-device", "scsi-cd,id=c") as m:
        ready(n, m)
        run(n, m, 256, (0x12, 0, 0, 0, 36), (0x25,), (0x46, 0, 0, 0, 0, 0, 0, 1, 0), EVENTS, (0x43, 0, 0, 0, 0, 0, 0, 1, 0), (0x51, 0, 0, 0, 0, 0, 0, 1, 0), (0xAD, 0, 0, 0, 0, 0, 0, 0, 1, 0), (0x28, 0, 0, 0, 0, 1, 0, 0, 1), (0x5A, 0, 0x3F, 0, 0, 0, 0, 1, 0))
        run(n, m, 0, (0x1B, 0, 0, 0, 2), (0,), (0x1E, 0, 0, 0, 1), (0x1B, 0, 0, 0, 3), (0x1B, 0, 0, 0, 2))


def small(n, m):
    run(n, m, 256, (3, 0, 0, 0, 252))
    ready(n, m, 2)


def page(head, code, *b, size=None):
    return bytes(head) + bytes([code, len(b) if size is None else size, *b])


def selects(n, m, cd):
    ten = lambda g: (0x55, 0x10, 0, 0, 0, 0, 0, len(g) >> 8, len(g) & 255)
    one = [0x80, 0x20 if cd else 0] + [0] * 8
    wce = [4] + [0] * 17
    two = page(0, 1, *one) + page(0, 8, *([0] * 18))
    for name, g in (("same page 1", page(4, 1, *one)), ("page 1 of 0", page(4, 1, *([0] * 10))), ("page 1 of ff", page(4, 1, *([255] * 10))), ("page 1 with 40", page(4, 1, 0x40, *one[1:])), ("page 1 short", page(4, 1, *one[:9])), ("page 1 long", page(4, 1, *one, 0)),
                    ("page 8 short", page(4, 8, *wce[:17])), ("page 8 short and one more", page(4, 8, *wce[:17]) + b"\0"), ("page 8 cut", page(4, 8, *wce)[:-1]), ("page 8 long", page(4, 8, *wce, 0)), ("page 8 and one more", page(4, 8, *wce) + b"\0"), ("page 8 and two more", page(4, 8, *wce) + b"\0\0"),
                    ("both", bytes(4) + two), ("page 4", page(4, 4, *([0] * 22))), ("page 3f", page(4, 0x3f, 0)), ("page 2a", page(4, 0x2a, *([0] * 20))), ("page 0e", page(4, 0xe, *([0] * 14))), ("page 8 with a subpage", page(4, 0x48, *wce)), ("page 8 with PS", page(4, 0x88, *wce)),
                    ("block of 7", bytes([0, 0, 0, 7]) + bytes(7)), ("block of 8 cut", bytes([0, 0, 0, 8]) + bytes(4)), ("block of 16", bytes([0, 0, 0, 16]) + bytes(16)), ("header", bytes([1, 1, 0x80, 0])), ("wrong and then good", page(4, 4, *([0] * 22)) + page(0, 8, *([0] * 18))),
                    ("good and then wrong", page(4, 8, *([0] * 18)) + page(0, 4, *([0] * 22))), ("on", page(4, 8, *wce))):
        show(n, m, cdb(0x15, 0x10, 0, 0, len(g)), give=g)
        run(n, m, 24, (0x1A, 8, 8, 0, 24))
    g = bytes([0, 0, 0, 0, 0, 0, 0, 8]) + bytes(8) + page(0, 8, *wce)
    show(n, m, cdb(*ten(g)), give=g)
    show(n, m, cdb(*ten(bytes(7))), give=bytes(7))
    show(n, m, cdb(*ten(bytes(8))), give=bytes(8))


def every(n, m):
    """Which way the bytes of each command go, with 4 in the place of its length."""
    for op in range(256):
        if op in (0x1B, 0x1E):
            continue
        size = 6 if op < 0x20 else 10 if op < 0x60 else 16 if 0x80 <= op < 0xA0 else 12
        c = bytearray(size)
        c[0] = op
        c[{6: 4, 10: 8, 12: 9, 16: 13}[size]] = 4
        show(n, m, c)
        show(n, m, c, take=16384)
        show(n, m, c, give=bytes(16384))


def more():
    n = "hd"
    with Scsi(*disk("a", hd, "scsi-hd", ",physical_block_size=4096")) as m:
        small(n, m)
        run(n, m, 255, *[(0x12, 1, pg, 0, 255) for pg in (0, 0x83, 0xB0, 0xB2)])
        run(n, m, 32, SIZE16, (0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 32), (0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 32, 1), (0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 1))
        run(n, m, 8, (0x25, 0, 0, 0, 0, 5), (0x25, 0, 0, 0, 0, 5, 0, 0, 1))
        for a, d in ((100, 1), (22, 255), (22, 256), (0, 1), (24, 1), (23, 1)):
            g = struct.pack(">HHI", a if d == 1 else d * 16 + 6, d * 16, 0) + struct.pack(">QII", 8, 1, 0) * d
            show(n, m, cdb(0x42, 0, 0, 0, 0, 0, 0, len(g) >> 8, len(g) & 255), give=g)
        run(n, m, 0, (4, 0x10), (4, 0x18), give=bytes(4))
        run(n, m, 0, (4, 0x10), (4, 0x18), give=bytes(12))
        run(n, m, 0, (0x2F, 0x22, 0, 0, 0, 0, 0, 0, 1), (0x2F, 0x02, 0, 0, 0x90, 0, 0, 0, 1), (0x2F, 6, 0, 0, 0, 0, 0, 0, 1), (0x8E, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 1), (0x8A, 8, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 1), (0xAA, 8, 0, 0, 0, 9, 0, 0, 0, 1), (0xAE, 0, 0, 0, 0, 9, 0, 0, 0, 1), (10, 0, 0, 9, 1), (10, 0x20, 0, 9, 1), give=FULL)
        run(n, m, 65535, (0x12, 0, 0, 0xFF, 0xFF), (0x12, 1, 0, 0xFF, 0xFF), (0x5A, 0, 8, 0, 0, 0, 0, 0xFF, 0xFF), (0xA0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF), (0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x20, 0))
        run(n, m, 256, (0x5A, 0, 8, 1, 0, 0, 0, 1, 0), (0x5A, 0, 0x3F, 0xFF, 0, 0, 0, 1, 0), (0x1A, 0, 8, 0, 0), (0x5A, 0, 8), (0x12, 1, 0x83, 0, 3), (0x12, 1, 0x83, 0, 0))
        run(n, m, 0, (0,), lun=5)
        run(n, m, 252, (3, 0, 0, 0, 252), lun=5)
        run(n, m, 252, (3, 1, 0, 0, 252), lun=5)
        run(n, m, 252, (3, 0, 0, 0, 252))
        selects(n, m, False)
        every(n, m)
    n = "off"
    with Scsi(*disk("a", hd, "scsi-hd", ",discard_granularity=0,write-cache=off,scsi_version=4,max_io_size=65536,max_unmap_size=4194304,rotation_rate=7200")) as m:
        small(n, m)
        run(n, m, 255, (0x12, 0, 0, 0, 36), *[(0x12, 1, pg, 0, 255) for pg in (0, 0x83, 0xB0, 0xB1, 0xB2)], (0x5A, 0, 8, 0, 0, 0, 0, 0, 255))
        run(n, m, 32, SIZE16)
        show(n, m, cdb(0x42, 0, 0, 0, 0, 0, 0, 0, 24), give=struct.pack(">HHIQII", 22, 16, 0, 8, 1, 0))
        run(n, m, 0, (0x41, 8, 0, 0, 0, 0, 0, 0, 1), give=ZERO)
    n = "shape"
    for size in (20 << 30, 500 << 30, 9000 << 30, 1 << 20):
        p = f("shaped", size)
        with Scsi(*disk("a", p, "scsi-hd")) as m:
            ready(n, m, 1)
            run(n, m, 96, (0x1A, 0, 4, 0, 96), (0x1A, 8, 5, 0, 96))
            run(n, m, 8, (0x25,))
            run(n, m, 32, SIZE16)
        os.unlink(p)
    n = "cd"
    with Scsi(*disk("a", cd, "scsi-cd", ",id=c")) as m:
        small(n, m)
        run(n, m, 65535, (0x12, 0, 0, 0xFF, 0xFF), (0x5A, 0, 0x2A, 0, 0, 0, 0, 0xFF, 0xFF), (0x43, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF), (0x46, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF), (0x4A, 1, 0, 0, 0x10, 0, 0, 0xFF, 0xFF), (0xAD, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF), (0xBD, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF), (0x51, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF))
        run(n, m, 256, (0x46, 0, 0, 0, 0, 0, 0, 0, 6), (0x4A, 1, 0, 0, 0x10, 0, 0, 0, 5), (0x43, 0, 0, 0, 0, 0, 0, 0, 3), (0x42, 0, 0, 0, 0, 0, 0, 0, 24), (0x43, 0, 0, 0, 0, 0, 1, 1, 0), (0x43, 0, 0, 0, 0, 0, 2, 1, 0), (0x28, 0, 0, 0, 0, 0, 0, 0, 0), (0x28, 0, 0, 0, 2, 0, 0, 0, 0), (0x28, 0, 0, 0, 2, 1, 0, 0, 0))
        run(n, m, 2048, (0x28, 0x20, 0, 0, 0, 0, 0, 0, 1), (0x28, 0x08, 0, 0, 0, 0, 0, 0, 1))
        run(n, m, 0, (0x2B, 0, 0, 0, 2, 0), (0x2B, 0, 0, 0, 1, 0), (0x35,), (0x16,), (0x2F, 0, 0, 0, 0, 0, 0, 0, 1), (0x41, 0, 0, 0, 0, 0, 0, 0, 1), (4,), (0x2A, 0, 0, 0, 0, 0), (0x42,), (0x1B, 0, 0, 0, 0), (0,), (0x1B, 0, 0, 0, 1), (0x1B, 0, 0, 0, 0x12), (0,))
        selects(n, m, True)
        every(n, m)


pages.PROGRAM = sys.argv[1]
a_disk()
another_disk()
a_cd("cd", cd, ",serial=CDS")
a_cd("dvd", dvd, "")
an_empty_one()
more()
