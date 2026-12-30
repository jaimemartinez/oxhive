#!/usr/bin/env python3
"""What is left of a disk after a power cut, tried with a program: cut.py PROGRAM [WRITES]

To end the program is not a power cut: what it wrote and never flushed is in the memory of this computer, and arrives. Here the disk is a drive of this computer (/dev/nbd0) served by this same file, that keeps in its
memory what it is given until it is told to flush it, or to keep one write (FUA), and loses the rest when the power goes. So whoever uses it has to pass on what the guest asked for.

A guest writes with each of the ways that there are for asking that a write is safe, one after another, and the power goes when it was told that the last one ended. It says how many are there.
It needs root and the module nbd. It ends with 1 if one is lost that was to be safe."""
import fcntl, os, socket, stat, struct, subprocess, sys, threading, time
import pages
from pages import Ahci, queued, wide

DEVICE, SIZE = "/dev/nbd0", 4 << 20
SET_SOCK, SET_BLKSIZE, DO_IT, CLEAR_SOCK, CLEAR_QUE, SET_BLOCKS, DISCONNECT, SET_FLAGS = (0xAB00 + n for n in (0, 1, 3, 4, 5, 7, 8, 10))


class Forgets:
    """The drive. `safe` is what there is after a power cut."""

    def __init__(self):
        self.now, self.safe, self.on, self.flushes = bytearray(SIZE), bytearray(SIZE), True, 0
        self.ours, theirs = socket.socketpair()
        self.device = os.open(DEVICE, os.O_RDWR)
        for what, value in ((CLEAR_SOCK, 0), (SET_BLKSIZE, 512), (SET_BLOCKS, SIZE // 512), (SET_SOCK, theirs.fileno()), (SET_FLAGS, 1 | 4 | 8)):
            fcntl.ioctl(self.device, what, value)
        self.theirs = theirs
        self.threads = [threading.Thread(target=f, daemon=True) for f in (self.serve, self.kernel)]
        for t in self.threads:
            t.start()
        # Until it can be read.
        for _ in range(100):
            with open(DEVICE, "rb") as f:
                if f.seek(0, 2) == SIZE:
                    return
            time.sleep(0.05)
        raise RuntimeError("the drive does not come")

    def kernel(self):
        try:
            fcntl.ioctl(self.device, DO_IT)
        except OSError:
            pass

    def whole(self, n):
        got = b""
        while len(got) < n:
            more = self.ours.recv(n - len(got))
            if not more:
                raise EOFError
            got += more
        return got

    def serve(self):
        try:
            while True:
                _, flags, what, handle, at, size = struct.unpack(">IHHQQI", self.whole(28))
                data = b""
                if what == 1:
                    given = self.whole(size)
                    if self.on:
                        self.now[at:at + size] = given
                        if flags & 1:
                            self.safe[at:at + size] = given
                elif what == 0:
                    data = bytes(self.now[at:at + size])
                elif what == 3 and self.on:
                    self.safe[:] = self.now
                    self.flushes += 1
                elif what == 2:
                    return
                self.ours.sendall(struct.pack(">IIQ", 0x67446698, 0, handle) + data)
        except (EOFError, OSError):
            pass

    def power_cut(self):
        """From here on nothing that comes is kept."""
        self.on = False
        return bytes(self.safe)

    def end(self):
        for what in (DISCONNECT, CLEAR_QUE, CLEAR_SOCK):
            try:
                fcntl.ioctl(self.device, what)
            except OSError:
                pass
        self.ours.close()
        self.threads[1].join(5)
        os.close(self.device)


CACHE_OFF = 0x82
# What it is, whether the cache is off, how each write is given, whether something is asked after it, and whether it has to be there.
WAYS = [
    ("in the queue, and forced (FUA)", False, lambda n: (queued(True, 0, n * 8, 1, 0xC0), True), False, True),
    ("out of the queue, and forced", False, lambda n: (wide(0x3D, n * 8, 1), False), False, True),
    ("and then a flush", False, lambda n: (wide(0x35, n * 8, 1), False), True, True),
    ("with the cache off, in the queue", True, lambda n: (queued(True, 0, n * 8, 1), True), False, True),
    ("with the cache off, out of it", True, lambda n: (wide(0x35, n * 8, 1), False), False, True),
    ("with nothing asked", False, lambda n: (queued(True, 0, n * 8, 1), True), False, False),
]


def there(disk, writes):
    return sum(disk[n * 4096:n * 4096 + 512] == bytes([n % 255 + 1]) * 512 for n in range(writes))


def tried(off, how, flush, writes):
    drive = Forgets()
    try:
        with Ahci(hd=DEVICE) as m:
            m.clean(0)
            if off:
                m.give(0, [0x27, 0x80, 0xEF, CACHE_OFF])
                m.clean(0)
            began = time.monotonic()
            for n in range(writes):
                m.put(m.DATA, bytes([n % 255 + 1]) * 512)
                fis, active = how(n)
                m.give(0, fis, [(m.DATA, 512)], active=active)
                if flush:
                    m.clean(0)
                    m.give(0, wide(0xEA, 0, 0))
                assert not m.port(0, 0x20) & 1, "a write failed"
                m.clean(0)
            took = time.monotonic() - began
            left, flushes = there(drive.power_cut(), writes), drive.flushes
            return left, flushes, took
    finally:
        drive.end()


def main():
    pages.PROGRAM = sys.argv[1]
    writes = int(sys.argv[2]) if len(sys.argv) > 2 else 100
    # The module is of the computer, also if this runs in a container.
    if not os.path.exists(DEVICE):
        subprocess.run(["nsenter", "-t", "1", "-m", "modprobe", "nbd"], check=False)
        time.sleep(1)
        if not os.path.exists(DEVICE):
            os.mknod(DEVICE, 0o600 | stat.S_IFBLK, os.makedev(43, 0))
    bad = 0
    for what, off, how, flush, safe in WAYS:
        left, flushes, took = tried(off, how, flush, writes)
        bad += safe and left != writes
        print(f"{'LOST' if safe and left != writes else 'well'}: {what}: {left} of {writes} are there, with {flushes} flushes, {1000 * took / writes:.1f} ms each", flush=True)
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
