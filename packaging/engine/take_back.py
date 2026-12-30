#!/usr/bin/env python3
"""Whether the memory of a guest can be taken back from a drive that does not answer: a read without cache is under way, its pages are changed for others with the same contents in the same place, and when
the drive answers at last nothing of it may be seen there. With pages of hugetlb only the whole page can be changed: less than that takes nothing back.

    sudo packaging/engine/take_back.py

It makes a drive that answers late (dm-delay over a file) and takes it away at the end. Each kind of memory is tried first without taking anything back: there the read has to be seen, or the trial would show nothing."""
import ctypes, mmap, os, subprocess, tempfile, threading, time

LATE, MIB, HUGE = 1500, 1 << 20, 2 << 20
PUNCH = 1 | 2  # FALLOC_FL_KEEP_SIZE | FALLOC_FL_PUNCH_HOLE
MFD_HUGETLB = 4
MADV_HUGEPAGE, MADV_COLLAPSE = 14, 25
libc = ctypes.CDLL(None, use_errno=True)
libc.fallocate.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_long, ctypes.c_long]
libc.madvise.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int]


def sh(*a, **k):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **k).stdout.strip()


class Room:
    """4 MiB, with 2 MiB inside that begin where a large page does."""
    def __init__(self, kind):
        self.kind, self.fd, size = kind, None, 2 * HUGE
        flags = mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS
        if "memfd" in kind:
            self.fd, flags = os.memfd_create("guest", MFD_HUGETLB if "hugetlb" in kind else 0), mmap.MAP_SHARED
            os.ftruncate(self.fd, size)
        self.m = mmap.mmap(self.fd if self.fd is not None else -1, size, flags=flags)
        at = ctypes.addressof(ctypes.c_char.from_buffer(self.m))
        self.base, self.at = at, -at % HUGE
        if "large" in kind:
            libc.madvise(at + self.at, HUGE, MADV_HUGEPAGE)
        self.m[self.at:self.at + HUGE] = b"B" * HUGE
        if "large" in kind and self.large() == 0:
            libc.madvise(at + self.at, HUGE, MADV_COLLAPSE)

    def large(self):
        """KiB of it in large pages."""
        inside, total = False, 0
        with open("/proc/self/smaps") as f:
            for l in f:
                first = l.split()[0]
                if not first.endswith(":"):
                    a, b = (int(x, 16) for x in first.split("-"))
                    inside = a <= self.base + self.at < b
                elif inside and first[:-1] in ("AnonHugePages", "ShmemPmdMapped", "Shared_Hugetlb", "Private_Hugetlb"):
                    total += int(l.split()[1])
        return total

    def take_back(self, at, length):
        """Whoever wrote there meanwhile would be lost: nobody does."""
        kept = self.m[at:at + length]
        if self.fd is None:
            self.m.madvise(mmap.MADV_DONTNEED, at, length)
        elif libc.fallocate(self.fd, PUNCH, at, length):
            raise OSError(ctypes.get_errno(), "a hole")
        self.m[at:at + length] = kept


def one(drive, kind, length, taken):
    """`taken` bytes, around the `length` that are read, are taken back; 0 for none. Whether what the drive gave is seen."""
    r = Room(kind)
    large = r.large()
    # In the middle of the large page, unless it is all of it.
    at = r.at + (0 if length == HUGE else MIB // 2)
    ended = []
    t = threading.Thread(target=lambda: ended.append(os.preadv(drive, [memoryview(r.m)[at:at + length]], 0)))
    t.start()
    time.sleep(LATE / 3000)
    if ended or r.m[at:at + 1] != b"B":
        return "the drive was not late: nothing is shown", large
    began = time.monotonic()
    if taken:
        r.take_back(r.at if taken == HUGE else at, taken)
    took = time.monotonic() - began
    if ended:
        return "it had ended before taking it back", large
    t.join()
    if ended != [length]:
        return f"the read did not go well: {ended}", large
    seen = r.m[r.at:r.at + HUGE].count(b"A")
    return ("nothing of it is seen" if seen == 0 else f"{seen} bytes are seen") + (f", {took * 1000:.2f} ms" if taken else ""), large


def main():
    print(os.uname().release)
    subprocess.run(["modprobe", "dm-delay"])
    subprocess.run(["sysctl", "-q", "vm.nr_hugepages=16"])
    for name in ("enabled", "shmem_enabled"):
        with open(f"/sys/kernel/mm/transparent_hugepage/{name}") as f:
            print("large pages,", name + ":", f.read().strip())
    with tempfile.NamedTemporaryFile(dir="/var/tmp") as f:
        f.write(b"A" * 4 * HUGE)
        f.flush()
        loop = sh("losetup", "-f", "--show", f.name)
        try:
            sh("dmsetup", "create", "late", "--table", f"0 {4 * HUGE // 512} delay {loop} 0 {LATE}")
            try:
                run()
            finally:
                sh("dmsetup", "remove", "--retry", "late")
        finally:
            sh("losetup", "-d", loop)


def run():
    drive = os.open("/dev/mapper/late", os.O_RDONLY | os.O_DIRECT)
    good = True
    try:
        for kind in ("memory", "memfd", "memory in large pages", "memfd in large pages", "memfd of hugetlb"):
            for length, taken, what in [(4096, 0, "4 KiB, not taken back"), (4096, 4096, "4 KiB, that page"), (4096, HUGE, "4 KiB, the 2 MiB around"), (MIB, MIB, "1 MiB, those pages"), (HUGE, HUGE, "2 MiB, all")]:
                try:
                    how, large = one(drive, kind, length, taken)
                except (OSError, ValueError) as e:
                    how, large = f"not tried: {e}", 0
                print(f"{kind} | {what} | {large} KiB large | {how}", flush=True)
                # Without taking it back it has to be seen; and also if less than one of its pages is, where no page can be in parts.
                parts = "hugetlb" in kind and taken < HUGE
                good &= how.startswith(f"{length} bytes are seen") if parts else how.startswith("nothing")
    finally:
        os.close(drive)
    print("AS EXPECTED" if good else "NOT ALL: see above")


main()
