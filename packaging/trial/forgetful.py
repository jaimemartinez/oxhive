#!/usr/bin/env python3
"""A drive that loses, when its power goes, what it was never told to keep. It is served by NBD on a socket, for a machine of QEMU.

    packaging/trial/forgetful.py --file drive.raw --socket drive.sock [--keeps 0.5] [--seed N] [--lies]
    packaging/trial/forgetful.py --check [ROUNDS]

    qemu-system-x86_64 ... -drive if=virtio,format=raw,file=nbd:unix:/path/drive.sock

Killing a QEMU does not prove a power cut: what its system wrote and never flushed is in the memory of this computer, and
arrives. Here each write stays apart until a flush, or a write that asks to be kept (FUA). If whoever uses it goes away
without saying goodbye, as a QEMU that is killed, each block that was apart is lost or not, one by one and in any order: that is
what finds faults, because a real drive writes in its own order. `--keeps` is the part that is kept: with 0 all is lost.
What is discarded reads as zeros and is pending in the same way, if QEMU passes it on (`discard=unmap`).
With `--lies` it says that it kept what it was asked to, and it did not. Each time it says how much was lost.
A computer that is switched off in order says goodbye: then all is kept, also with `--lies`. With `--lies --keeps 0` and enough
`--room`, a power cut leaves the drive exactly as it was when it was switched on: old, and whole.
With `--witness`, something apart from the rest writes down the sum of all that is written, and when each flush is answered. After a
cut it looks at the drive: each block has to be the last one that was flushed, or a later one.
With `--hold FILE`, while that file exists, a flush that arrives with as many blocks apart as the file says is never answered, nor
anything after it: it says "held", and whoever is trying the cut kills QEMU then, in the middle of it. Most moments have nothing apart."""
import argparse, ctypes, os, random, socket, struct, sys, tempfile, threading, time, zlib

BLOCK = 4096
# What a real drive could have in its memory. From there on it writes the oldest.
ROOM = (256 << 20) // BLOCK
# The same object always, to know it: the block of what was discarded.
NOTHING = bytes(BLOCK)
# A larger discard is kept at once: block by block it would hold up the machine.
LONG = 16 << 20
LIBC = ctypes.CDLL(None, use_errno=True)
HAS, FLUSH, FUA, TRIM, ZEROES = 1, 4, 8, 32, 64


class Drive:
    def __init__(self, file, keeps=0.5, seed=1, lies=False, room=ROOM):
        self.fd, self.size = os.open(file, os.O_RDWR), os.path.getsize(file)
        self.apart, self.keeps, self.random, self.lies, self.room = {}, keeps, random.Random(seed), lies, room

    def read(self, at, n):
        if not self.apart:
            return os.pread(self.fd, n, at)
        out = bytearray(os.pread(self.fd, n, at))
        for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1):
            d = self.apart.get(b)
            if d is not None:
                start = b * BLOCK
                a, z = max(at, start), min(at + n, start + BLOCK)
                out[a - at:z - at] = d[a - start:z - start]
        return bytes(out)

    def write(self, at, data):
        n, view = len(data), memoryview(data)
        for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1):
            start = b * BLOCK
            a, z = max(at, start), min(at + n, start + BLOCK)
            if z - a == BLOCK:
                new = bytes(view[a - at:z - at])
            else:
                block = bytearray(self.read(start, BLOCK))
                block[a - start:z - start] = view[a - at:z - at]
                new = bytes(block)
            self.apart.pop(b, None)
            self.apart[b] = new
        while len(self.apart) > self.room:
            self.keep(next(iter(self.apart)))

    def discard(self, at, n):
        first, last = -(-at // BLOCK), (at + n) // BLOCK
        if n > LONG:
            for b in [b for b in self.apart if first <= b < last]:
                del self.apart[b]
            return self.punch(first * BLOCK, (last - first) * BLOCK)
        for b in range(first, last):
            self.apart.pop(b, None)
            self.apart[b] = NOTHING
        while len(self.apart) > self.room:
            self.keep(next(iter(self.apart)))

    def punch(self, at, n):
        """The file does not take up that space any more, and reads as zeros."""
        if LIBC.fallocate(self.fd, 3, ctypes.c_long(at), ctypes.c_long(n)):
            raise SystemExit(f"cannot discard: {os.strerror(ctypes.get_errno())}")

    def keep(self, b):
        d = self.apart.pop(b)
        if d is NOTHING:
            self.punch(b * BLOCK, BLOCK)
        else:
            os.pwrite(self.fd, d, b * BLOCK)

    def flush(self, at=0, n=None):
        if self.lies:
            return
        for b in list(self.apart) if n is None else [b for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1) if b in self.apart]:
            self.keep(b)

    def power_cut(self):
        had = len(self.apart)
        for b in list(self.apart):
            if self.random.random() < self.keeps:
                self.keep(b)
        print(f"power cut: {len(self.apart)} blocks lost of {had} that were not kept", flush=True)
        self.apart.clear()


class Witness:
    """It believes only what was answered, and what is in the file at the end."""

    def __init__(self, drive):
        # Of each block, the sums that it may have: the last one that was flushed, and all the later ones.
        self.drive, self.may, self.loose, self.flushes, self.kept = drive, {}, set(), 0, 0

    def before(self, at, n):
        for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1):
            if b not in self.may:
                self.may[b] = [zlib.crc32(os.pread(self.drive.fd, BLOCK, b * BLOCK))]

    def written(self, at, n):
        for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1):
            self.may[b].append(zlib.crc32(self.drive.apart.get(b) or self.drive.read(b * BLOCK, BLOCK)))
            self.loose.add(b)

    def flushed(self, at=0, n=None):
        if n is None:
            self.flushes += 1
            some = list(self.loose)
        else:
            self.kept += 1
            some = [b for b in range(at // BLOCK, (at + n - 1) // BLOCK + 1) if b in self.loose]
        for b in some:
            del self.may[b][:-1]
            self.loose.discard(b)

    def look(self):
        bad = [b for b, sums in self.may.items() if zlib.crc32(os.pread(self.drive.fd, BLOCK, b * BLOCK)) not in sums]
        print(f"witness: {len(bad)} blocks lost that had been flushed, of {len(self.may)} written; {self.flushes} flushes and {self.kept} writes to be kept were answered {bad[:9] or ''}", flush=True)
        self.__init__(self.drive)


def exactly(s, n):
    out = bytearray()
    while len(out) < n:
        d = s.recv(min(n - len(out), 1 << 20))
        if not d:
            raise ConnectionError("it went away")
        out += d
    return bytes(out)


def greet(s, drive):
    """The beginning of NBD, without anything that can be left out."""
    s.sendall(b"NBDMAGICIHAVEOPT" + struct.pack(">H", 3))
    exactly(s, 4)
    while True:
        _, option, n = struct.unpack(">8sII", exactly(s, 16))
        exactly(s, n)

        def answer(kind, data=b""):
            s.sendall(struct.pack(">QIII", 0x3E889045565A9, option, kind, len(data)) + data)

        if option in (6, 7):  # to know what it is like, and to begin with it
            answer(3, struct.pack(">HQH", 0, drive.size, HAS | FLUSH | FUA | TRIM | ZEROES))
            answer(1)
            if option == 7:
                return True
        elif option == 2:
            answer(1)
            return False
        else:
            answer(0x80000001)


def held(drive, hold):
    try:
        with open(hold) as f:
            return len(drive.apart) >= int(f.read())
    except (OSError, ValueError):
        return False


def serve(s, drive, witness=None, hold=None):
    """Until it says goodbye. If it does not, this ends with an error."""
    if not greet(s, drive):
        return
    while True:
        _, flags, kind, handle, at, n = struct.unpack(">IHHQQI", exactly(s, 28))
        data, error, out = exactly(s, n) if kind == 1 else b"", 0, b""
        if kind == 2:
            return
        if hold and (kind == 3 or flags & 1) and held(drive, hold):
            print(f"held with {len(drive.apart)} blocks apart", flush=True)
            while s.recv(1 << 20):
                pass
            raise ConnectionError("it went away while it waited")
        if witness and kind in (1, 4, 6) and at + n <= drive.size:
            witness.before(at, n)
        if kind in (0, 1, 4, 6) and at + n > drive.size:
            error = 22
        elif kind == 0:
            out = drive.read(at, n)
        elif kind == 1:
            drive.write(at, data)
        elif kind == 6:
            for i in range(at, at + n, 1 << 20):
                drive.write(i, bytes(min(1 << 20, at + n - i)))
        elif kind == 3:
            drive.flush()
        elif kind == 4:
            drive.discard(at, n)
        else:
            error = 22
        if flags & 1 and kind in (1, 4, 6) and not error:
            drive.flush(at, n)
        if witness and not error:
            if kind in (1, 4, 6):
                witness.written(at, n)
                if flags & 1:
                    witness.flushed(at, n)
            elif kind == 3:
                witness.flushed()
        s.sendall(struct.pack(">IIQ", 0x67446698, error, handle) + out)


def attend(door, drive, witness=None, hold=None):
    """One at a time, as a drive."""
    while True:
        s, _ = door.accept()
        try:
            serve(s, drive, witness, hold)
            print(f"closed with {len(drive.apart)} blocks still apart, which are kept", flush=True)
            for b in list(drive.apart):
                drive.keep(b)
            if witness:
                witness.__init__(drive)
        except OSError:
            drive.power_cut()
            if witness:
                witness.look()
        s.close()


def open_door(path):
    if os.path.exists(path):
        os.remove(path)
    door = socket.socket(socket.AF_UNIX)
    door.bind(path)
    door.listen(1)
    return door


class User:
    """Whoever uses the drive, for the check."""

    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        exactly(self.s, 18)
        self.s.sendall(struct.pack(">I8sIIIH", 3, b"IHAVEOPT", 7, 6, 0, 0))
        while struct.unpack(">QIII", head := exactly(self.s, 20))[2] != 1:
            exactly(self.s, struct.unpack(">QIII", head)[3])

    def ask(self, kind, at=0, n=0, data=b"", flags=0):
        self.s.sendall(struct.pack(">IHHQQI", 0x25609513, flags, kind, 7, at, n or len(data)) + data)
        magic, error, handle = struct.unpack(">IIQ", exactly(self.s, 16))
        assert (magic, error, handle) == (0x67446698, 0, 7), (magic, error, handle)
        return exactly(self.s, n) if kind == 0 else b""


def check():
    """What was flushed is there, what was not is gone, and nothing is half of one and half of another."""
    at = lambda i: i * BLOCK
    block = lambda c: bytes([c]) * BLOCK

    def round(keeps, lies=False, room=ROOM, goodbye=False):
        with tempfile.TemporaryDirectory() as d:
            file = f"{d}/drive.raw"
            with open(file, "wb") as f:
                f.truncate(at(1024))
            drive = Drive(file, keeps, 3, lies, room)
            cut = threading.Event()
            old = drive.power_cut
            drive.power_cut = lambda: (old(), cut.set())
            threading.Thread(target=attend, args=(open_door(f"{d}/s"), drive), daemon=True).start()
            u = User(f"{d}/s")
            for i in range(100):
                u.ask(1, at(i), data=block(1))
            u.ask(3)
            # Over what was kept, and new; one of them, in the middle, asks to be kept.
            for i in range(50, 250):
                u.ask(1, at(i), data=block(2), flags=i == 120)
            u.ask(4, 0, at(20))
            assert u.ask(0, 0, at(21)) == bytes(at(20)) + block(1), "what is discarded reads as zeros"
            u.ask(1, at(300) + 100, data=b"\3" * 5000)
            assert u.ask(0, at(300) + 99, 5002) == b"\0" + b"\3" * 5000 + b"\0", "it is read as it was written"
            assert u.ask(0, at(49), 2 * BLOCK) == block(1) + block(2)
            if goodbye:
                u.s.sendall(struct.pack(">IHHQQI", 0x25609513, 0, 2, 7, 0, 0))
            u.s.close()
            assert goodbye or cut.wait(10), "the cut was not noticed"
            got = User(f"{d}/s").ask(0, 0, at(1024))
            return [got[at(i):at(i + 1)] for i in range(1024)]

    got = round(0)
    assert got[:100] == [block(1)] * 100 and got[120] == block(2), "what was asked to be kept is there"
    assert set(got[100:120] + got[121:]) == {block(0)}, "the rest is gone"
    got = round(0.5)
    assert set(got[20:50]) == {block(1)} and got[120] == block(2)
    assert set(got[:20]) == {block(0), block(1)}, "some of what was discarded comes back"
    new = [i for i in range(50, 250) if got[i] == block(2)]
    assert 60 < len(new) < 140 and new != list(range(new[0], new[0] + len(new))), f"some of them, in any order: {len(new)}"
    assert all(got[i] == block(1 if i < 100 else 0) for i in range(50, 250) if i not in new), "a block is the old one or the new one"
    assert set(round(0, lies=True)) == {block(0)}, "the one that lies kept nothing"
    got = round(0, lies=True, goodbye=True)
    assert got[20:50] == [block(1)] * 30 and got[50:250] == [block(2)] * 200, "switched off in order, all is kept"
    got = round(0, room=20)
    assert got[50:248] == [block(2)] * 198 and got[:20] != [block(0)] * 20, "without more room, the oldest are kept"
    print("All well")


SECTOR = 512


def against_a_model(seed, kind=Drive, witness=False):
    """Many requests at once, of any size and place, cut in any moment, against a model that only knows what was sent and answered:
    of each sector, what is there in the end has to be what the last flush covered, or something later. What is wrong."""
    rnd = random.Random(seed)
    with tempfile.TemporaryDirectory() as d:
        sectors = 4096
        with open(f"{d}/drive.raw", "wb") as f:
            f.truncate(sectors * SECTOR)
        drive = kind(f"{d}/drive.raw", rnd.choice([0, 0.1, 0.5, 0.9]), seed, False, rnd.choice([40, ROOM]))
        cut, old = threading.Event(), drive.power_cut
        drive.power_cut = lambda: (old(), cut.set())
        told = Witness(drive) if witness else None
        said = []
        if told:
            told.look = lambda: said.append(sum(zlib.crc32(os.pread(drive.fd, BLOCK, b * BLOCK)) not in v for b, v in told.may.items()))
        threading.Thread(target=attend, args=(open_door(f"{d}/s"), drive, told), daemon=True).start()
        many = [32, 1, 8, 3][seed % 4]
        u, lock, room = User(f"{d}/s"), threading.Lock(), threading.Semaphore(many)
        # By sector: the number of the last write that was answered, and of the last one that has to be there.
        answered, floor, zeros, waiting, reads = [0] * sectors, [0] * sectors, [{0} for _ in range(sectors)], {}, []

        def listen():
            try:
                while True:
                    _, error, handle = struct.unpack(">IIQ", exactly(u.s, 16))
                    with lock:
                        what, a, z, keep, was = waiting.pop(handle)
                        if error:
                            reads.append(f"error {error}")
                        if what == 0:
                            exactly(u.s, (z - a) * SECTOR)
                        elif what == 3:
                            floor[:] = [max(f, w) for f, w in zip(floor, was)]
                        else:
                            for i in range(a, z):
                                answered[i] = max(answered[i], handle)
                                if keep:
                                    floor[i] = max(floor[i], handle)
                    room.release()
            except OSError:
                pass

        t = threading.Thread(target=listen, daemon=True)
        t.start()
        for number in range(1, rnd.randrange(200, 1500)):
            what = rnd.choices([1, 0, 3, 4, 6], [75, 8, 3, 7, 7])[0]
            n = rnd.choice([1, 1, 3, 8, 8, 8, 16, 64, 300])
            a = rnd.randrange(sectors - n)
            if rnd.random() < 0.7:
                a -= a % 8
            keep = what in (1, 4, 6) and rnd.random() < 0.1
            data = b"".join(struct.pack(">QQ", number, i) * 32 for i in range(a, a + n)) if what == 1 else b""
            first, last = (a, a + n) if what != 4 else (-(-a // 8) * 8, (a + n) // 8 * 8)
            room.acquire()
            with lock:
                waiting[number] = (what, first, max(first, last), keep, list(answered) if what == 3 else None) if what else (0, a, a + n, False, None)
                if what in (4, 6):
                    for i in range(first, last):
                        zeros[i].add(number)
            u.s.sendall(struct.pack(">IHHQQI", 0x25609513, int(keep), what, number, 0 if what == 3 else a * SECTOR, 0 if what == 3 else n * SECTOR) + data)
            if rnd.random() < 0.02:
                time.sleep(0.002)
        # Half of the times all has been answered when it is cut, and the other half much is on its way.
        if rnd.random() < 0.5:
            for _ in range(many):
                room.acquire()
        u.s.shutdown(socket.SHUT_RDWR)
        u.s.close()
        t.join(10)
        assert cut.wait(20), "the cut was not noticed"
        bad = list(reads)
        got = os.pread(drive.fd, sectors * SECTOR, 0)
        for i in range(sectors):
            c = got[i * SECTOR:(i + 1) * SECTOR]
            number, where = struct.unpack(">QQ", c[:16])
            if c == bytes(SECTOR):
                if max(zeros[i]) < floor[i]:
                    bad.append(f"sector {i} is empty, and write {floor[i]} had been flushed")
            elif c != c[:16] * 32 or where != i:
                bad.append(f"sector {i} is not whole")
            elif number < floor[i]:
                bad.append(f"sector {i} has write {number}, and {floor[i]} had been flushed")
        if told:
            for _ in range(200):
                if said:
                    break
                time.sleep(0.01)
            assert said, "the witness said nothing"
            return bad, said[0]
        return bad


class Lazy(Drive):
    """It leaves a tenth of the blocks of each flush."""

    def flush(self, at=0, n=None):
        left = {b: self.apart.pop(b) for b in list(self.apart) if n is None and self.random.random() < 0.1}
        super().flush(at, n)
        self.apart.update(left)


class Deaf(Drive):
    """It does not hear that a write has to be kept."""

    def flush(self, at=0, n=None):
        if n is None:
            super().flush()


class Torn(Drive):
    """It loses half of a block."""

    def keep(self, b):
        d = self.apart.pop(b)
        os.pwrite(self.fd, d[:BLOCK // 2], b * BLOCK)


def check_hold():
    """Held, nothing of what was apart is said to be kept, and the cut takes it. Without the file it answers as always."""
    with tempfile.TemporaryDirectory() as d:
        with open(f"{d}/drive.raw", "wb") as f:
            f.truncate(BLOCK * 64)
        drive, cut = Drive(f"{d}/drive.raw", 0), threading.Event()
        old = drive.power_cut
        drive.power_cut = lambda: (old(), cut.set())
        threading.Thread(target=attend, args=(open_door(f"{d}/s"), drive, None, f"{d}/hold"), daemon=True).start()
        u = User(f"{d}/s")
        u.ask(1, 0, data=b"\1" * BLOCK)
        u.ask(3)
        with open(f"{d}/hold", "w") as f:
            f.write("5")
        u.ask(1, 0, data=b"\2" * BLOCK)
        u.ask(3)
        u.ask(1, 0, data=b"\3" * BLOCK * 5)
        u.s.settimeout(0.5)
        try:
            u.ask(3)
            raise AssertionError("a flush that is held was answered")
        except TimeoutError:
            pass
        assert not cut.is_set()
        u.s.close()
        assert cut.wait(10), "the cut was not noticed"
        assert User(f"{d}/s").ask(0, 0, BLOCK * 5) == b"\2" * BLOCK + bytes(BLOCK * 4)
    print("What is held is cut in the middle")


def check_many(rounds):
    say, sys.stdout = sys.stdout, open(os.devnull, "w")
    try:
        for seed in range(rounds):
            bad, seen = against_a_model(seed, witness=True)
            assert not bad and not seen, (seed, bad[:3], seen)
        for wrong in (Lazy, Deaf, Torn):
            found = sum(bool(against_a_model(seed, wrong)) for seed in range(20))
            told = sum(bool(against_a_model(seed, wrong, True)[1]) for seed in range(20))
            assert found > 2 and told > 2, f"{wrong.__name__} was noticed only {found} and {told} times of 20"
            print(f"      a drive that is wrong ({wrong.__doc__.strip(' .')}): the model notices it {found} times of 20, the witness {told}", file=say)
    finally:
        sys.stdout = say
    print(f"{rounds} rounds with up to 32 requests at once, against a model: all well")


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--file")
    a.add_argument("--socket")
    a.add_argument("--keeps", type=float, default=0.5)
    a.add_argument("--seed", type=int, default=1)
    a.add_argument("--lies", action="store_true")
    a.add_argument("--room", type=int, default=256, help="how many MiB can be apart. From there on the oldest are kept")
    a.add_argument("--witness", action="store_true")
    a.add_argument("--hold")
    a.add_argument("--check", nargs="?", type=int, const=100)
    a = a.parse_args()
    if a.check is not None:
        check()
        check_hold()
        return check_many(a.check)
    if not a.file or not a.socket:
        sys.exit("it needs --file and --socket, or --check")
    drive, door = Drive(a.file, a.keeps, a.seed, a.lies, (a.room << 20) // BLOCK), open_door(a.socket)
    print("ready", flush=True)
    attend(door, drive, Witness(drive) if a.witness else None, a.hold)


if __name__ == "__main__":
    main()
