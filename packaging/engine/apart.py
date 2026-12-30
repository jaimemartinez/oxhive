#!/usr/bin/env python3
"""What our drives do in another way on purpose, tried with both programs: apart.py PROGRAM theirs|ours

Each one is done to the program, and what is seen has to be what is written here for it: for the original too, so that a difference that is not there any more is noticed.
It needs strace, and for the sector that cannot be read, a node that lets it make one (dmsetup). It ends with 1 if anything is not as it is written here."""
import os, re, subprocess, sys, tempfile, time
import pages
from pages import Ahci, packet, queued, wide

ONES = []



def apart(what, why, theirs, ours):
    def keep(f):
        ONES.append((what, why, {"theirs": theirs, "ours": ours}, f))
        return f
    return keep


def sector(path, n):
    with open(path, "rb") as f:
        f.seek(512 * n)
        return f.read(512)


@apart("a write of two sectors, of which the guest gives only one",
       "the guest is told that both are written, and none is",
       {"error": False, "first": "old", "second": "old"}, {"error": True, "first": "old", "second": "old"})
def _():
    with Ahci() as m:
        m.clean(0)
        m.put(m.DATA, b"\x5a" * 1024)
        m.give(0, wide(0x35, 8, 2), [(m.DATA, 512)])
        time.sleep(0.2)
        failed = m.port(0, 0x20) & 1 == 1
        return {"error": failed, "first": "new" if any(sector(m.hd, 8)) else "old", "second": "new" if any(sector(m.hd, 9)) else "old"}


@apart("a read of two sectors, with room for one",
       "the guest is told that both are read, and its memory is as it was",
       {"error": False, "memory": "as it was", "moved": 0}, {"error": True, "memory": "as it was", "moved": 0})
def _():
    with Ahci() as m:
        m.clean(0)
        m.put(m.DATA, b"\x5a" * 1024)
        moved = m.give(0, wide(0x25, 8, 2), [(m.DATA, 512)])
        return {"error": m.port(0, 0x20) & 1 == 1, "memory": "as it was" if m.take(m.DATA, 1024) == b"\x5a" * 1024 else "changed", "moved": moved}


@apart("a write that is given after one that failed, before the guest looks at the error",
       "it goes before the one that failed and that the guest does again: what was to be written after is written over",
       {"on the disk": True, "still given": False}, {"on the disk": False, "still given": True})
def _():
    with Ahci() as m:
        m.clean(0)
        m.put(m.DATA, b"\x5a" * 1024)
        m.give(0, wide(0x35, 2047, 2), [(m.DATA, 1024)])
        m.give(0, wide(0x35, 8, 1), [(m.DATA, 512)], slot=1)
        time.sleep(0.2)
        return {"on the disk": any(sector(m.hd, 8)), "still given": m.port(0, 0x38) >> 1 & 1 == 1}


@apart("which one of the queue failed",
       "a guest that does not know it has to do all of them again, or gives up the queue",
       {"error": True, "says": None}, {"error": False, "says": (3, 1 << 30)})
def _():
    with Ahci() as m:
        m.clean(0)
        m.give(0, queued(False, 3, 1 << 30, 8), [(m.DATA, 4096)], slot=3, active=True)
        m.port(0, 0x18, 0x10)
        m.port(0, 0x18, 0x11)
        m.clean(0)
        m.give(0, wide(0x2F, 0x10, 1), [(m.DATA, 512)])
        log = m.take(m.DATA, 512)
        there = any(log) and sum(log) % 256 == 0
        at = int.from_bytes(log[4:7] + log[8:11], "little")
        return {"error": m.port(0, 0x20) & 1 == 1, "says": (log[0], at) if there else None}


def syncs(give):
    """How many times the program made its files safe, for one write that the guest wants safe."""
    with tempfile.TemporaryDirectory() as at:
        run = f"{at}/run"
        with open(run, "w") as f:
            f.write(f'#!/bin/sh\nexec strace -f -qq -o {at}/calls -e trace=fdatasync,fsync,pwritev2 "{pages.PROGRAM}" "$@"\n')
        os.chmod(run, 0o755)
        count = lambda: len(re.findall(r"(?:fdatasync|fsync)\(|RWF_DSYNC", open(f"{at}/calls").read()))
        with Ahci(program=run) as m:
            m.clean(0)
            m.put(m.DATA, b"\x5a" * 512)
            before = count()
            give(m)
            time.sleep(0.5)
            return {"written": any(sector(m.hd, 8)), "safe": count() > before, "error": m.port(0, 0x20) & 1 == 1}


@apart("a write of the queue that has to be safe when it ends (FUA)",
       "it is lost in a power cut, and the guest was told that it was not",
       {"written": True, "safe": False, "error": False}, {"written": True, "safe": True, "error": False})
def _():
    return syncs(lambda m: m.give(0, queued(True, 0, 8, 1, 0xC0), [(m.DATA, 512)], active=True))


@apart("the same, out of the queue",
       "it is refused as a command that there is not",
       {"written": False, "safe": False, "error": True}, {"written": True, "safe": True, "error": False})
def _():
    return syncs(lambda m: m.give(0, wide(0x3D, 8, 1), [(m.DATA, 512)]))


@apart("a sector of a CD that cannot be read",
       "it is told as a command that does not exist: the guest does not know that the disc is bad",
       {"error": True, "key": 5, "code": 0x21}, {"error": True, "key": 3, "code": 0x11})
def _():
    name = f"apart{os.getpid()}"
    do = lambda *a, **k: subprocess.run(a, check=True, capture_output=True, text=True, **k).stdout.strip()
    with tempfile.TemporaryDirectory() as at:
        with open(f"{at}/disc", "wb") as f:
            f.truncate(1 << 16)
        loop = do("losetup", "-f", "--show", f"{at}/disc")
        try:
            do("dmsetup", "create", name, input=f"0 64 linear {loop} 0\n64 8 error\n72 56 linear {loop} 72\n")
            do("dmsetup", "mknodes", name)
            try:
                with Ahci(cd=f"/dev/mapper/{name}") as m:
                    m.clean(2)
                    m.give(2, packet(1), [(m.DATA, 2048)], [0x28, 0, 0, 0, 0, 16, 0, 0, 1])
                    failed = m.port(2, 0x20) & 1 == 1
                    m.port(2, 0x18, 0x10)
                    m.port(2, 0x18, 0x11)
                    m.give(2, packet(1), [(m.DATA, 18)], [3, 0, 0, 0, 18])
                    sense = m.take(m.DATA, 18)
                    return {"error": failed, "key": sense[2], "code": sense[12]}
            finally:
                do("dmsetup", "remove", "--retry", name)
        finally:
            do("losetup", "-d", loop)


def main():
    pages.PROGRAM, whose = sys.argv[1:]
    bad = 0
    for what, why, seen, f in ONES:
        try:
            got = f()
        except Exception as e:
            got = f"{type(e).__name__}: {e} {getattr(e, 'stderr', '') or ''}"
        good = got == seen[whose]
        bad += not good
        print(f"{'as written' if good else 'NOT AS WRITTEN'}: {what}\n    {got}" + ("" if good else f"\n    and it says {seen[whose]}"), flush=True)
    print(f"{len(ONES) - bad} of {len(ONES)} as written, {whose}")
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
