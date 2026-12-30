#!/usr/bin/env python3
"""Whether the drives that lie do it, and the installer notices, in seconds and without the image. Needs root.

    sudo packaging/iso/test_lies.py"""
import os, shutil, subprocess, sys, tempfile

sys.dont_write_bytecode = True
import install, trial as t
from trial import GIB, check

SIZE = 24 * GIB


def notices(d):
    """What the first look of the installer says of that drive."""
    try:
        install.keeps(d.path, SIZE)
    except install.Stop as e:
        return str(e)


def main():
    t.WORK = tempfile.mkdtemp(prefix="oxhive-lies-", dir="/var/tmp")
    try:
        d = t.Made("good", t.disk("good", SIZE), (SIZE, t.WHOLE))
        check(not d.lies(0) and not d.lies(6 * GIB) and not d.lies(16 * GIB + t.BLOCK, t.BLOCK), "a good drive does not lie")
        check(not notices(d), "and the installer takes it", notices(d))
        d.gone()
        for name, table, at, turns_up in t.FALSE:
            d = t.Made("false", t.disk("false", SIZE), *table)
            check(d.lies(at, turns_up), name, "it lies")
            said = notices(d)
            check(said, name, "and the installer notices:", said)
            if turns_up is None and "errors" not in name:
                # Why the drives of the trial have to be read past the memory.
                check(not d.lies(at, direct=False), name, "through the memory of the computer nobody would see it")
            d.gone()
        if subprocess.run(["modprobe", "dm-flakey"]).returncode:
            print(f"BROKE the kernel {os.uname().release} has no dm-flakey")
            sys.exit(2)
        d = t.Made("stops", t.disk("stops", SIZE), (SIZE, t.WHOLE))
        check(not d.lies(SIZE - t.BLOCK), "one that stops keeping: before, it does not lie")
        d.becomes((SIZE, t.KEEPS_NOTHING))
        given = d.given()
        check(d.lies(SIZE - t.BLOCK), "and afterwards it does")
        check(d.given() - given == t.BLOCK // 512, "what it was given is counted", d.given() - given)
        said = notices(d)
        check(said, "and the installer notices:", said)
        d.gone()
    finally:
        shutil.rmtree(t.WORK, ignore_errors=True)
    print(len(t.failed), "FAIL")
    sys.exit(1 if t.failed else 0)


if __name__ == "__main__":
    main()
