#!/usr/bin/env python3
"""A drive that loses, when its power goes, what it was never told to keep. It is served by NBD on a socket, for a machine of QEMU.

    packaging/trial/forgetful.py --file drive.raw --socket drive.sock [--keeps 0.5] [--seed N] [--lies]
    packaging/trial/forgetful.py --check

    qemu-system-x86_64 ... -drive if=virtio,format=raw,file=nbd:unix:/path/drive.sock

Killing a QEMU does not prove a power cut: what its system wrote and never flushed is in the memory of this computer, and
arrives. Here each write stays apart until a flush, or a write that asks to be kept (FUA). If whoever uses it goes away
without saying goodbye, as a QEMU that is killed, each block that was apart is lost or not, one by one and in any order: that is
what finds faults, because a real drive writes in its own order. `--keeps` is the part that is kept: with 0 all is lost.
What is discarded reads as zeros and is pending in the same way, if QEMU passes it on (`discard=unmap`).
With `--lies` it says that it kept what it was asked to, and it did not. Each time it says how much was lost.
A computer that is switched off in order says goodbye: then all is kept, also with `--lies`. With `--lies --keeps 0` and enough
`--room`, a power cut leaves the drive exactly as it was when it was switched on: old, and whole."""
import argparse, ctypes, os, random, socket, struct, sys, tempfile, threading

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


def serve(s, drive):
    """Until it says goodbye. If it does not, this ends with an error."""
    if not greet(s, drive):
        return
    while True:
        _, flags, kind, handle, at, n = struct.unpack(">IHHQQI", exactly(s, 28))
        data, error, out = exactly(s, n) if kind == 1 else b"", 0, b""
        if kind == 2:
            return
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
        s.sendall(struct.pack(">IIQ", 0x67446698, error, handle) + out)


def attend(door, drive):
    """One at a time, as a drive."""
    while True:
        s, _ = door.accept()
        try:
            serve(s, drive)
            print(f"closed with {len(drive.apart)} blocks still apart, which are kept", flush=True)
            for b in list(drive.apart):
                drive.keep(b)
        except OSError:
            drive.power_cut()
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


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--file")
    a.add_argument("--socket")
    a.add_argument("--keeps", type=float, default=0.5)
    a.add_argument("--seed", type=int, default=1)
    a.add_argument("--lies", action="store_true")
    a.add_argument("--room", type=int, default=256, help="how many MiB can be apart. From there on the oldest are kept")
    a.add_argument("--check", action="store_true")
    a = a.parse_args()
    if a.check:
        return check()
    if not a.file or not a.socket:
        sys.exit("it needs --file and --socket, or --check")
    drive, door = Drive(a.file, a.keeps, a.seed, a.lies, (a.room << 20) // BLOCK), open_door(a.socket)
    print("ready", flush=True)
    attend(door, drive)


if __name__ == "__main__":
    main()
