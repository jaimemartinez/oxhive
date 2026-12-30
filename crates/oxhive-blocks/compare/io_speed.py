#!/usr/bin/env python3
"""Measures the qemu-io of the system and ours doing the same, by turns: time, time of processor and the most memory.

    io_speed.py ORIGINAL OURS [--rounds N]

Of each one the median is said, and the lowest and the highest between parentheses. Needs qemu-img of the system.
"""

import argparse
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

M = 2**20
WORKS = {
    "start and end": ["length"],
    "1 write of 4 KiB": ["write 0 4k"],
    "2000 reads of 4 KiB": [f"read -q {n * 4096} 4k" for n in range(2000)],
    "500 writes of 4 KiB, each one kept": [f"write -q {n * 65536} 4k" for n in range(500)],
    "write and read 512 MiB by 64 MiB": [f"{what} {n * 64 * M} 64m" for what in ("write -qP 5", "read -qP 5") for n in range(8)],
    "2000 aio_write of 64 KiB": [f"aio_write -q {n * 65536} 64k" for n in range(2000)] + ["aio_flush"],
}


def one(program, image, form, commands):
    args = ["qemu-io", "-f", form]
    typed = len(commands) > 20
    if not typed:
        args += [word for command in commands for word in ("-c", command)]
    source = tempfile.TemporaryFile()
    if typed:
        source.write("\n".join(commands).encode())
        source.seek(0)
    start = time.monotonic()
    child = subprocess.Popen([*args, str(image)], executable=program, stdin=source, stdout=subprocess.DEVNULL)
    _, status, used = os.wait4(child.pid, 0)
    child.returncode = os.waitstatus_to_exitcode(status)
    if child.returncode:
        sys.exit(f"{program} ended with {child.returncode}")
    return (time.monotonic() - start) * 1000, (used.ru_utime + used.ru_stime) * 1000, used.ru_maxrss / 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("original", type=Path)
    parser.add_argument("ours", type=Path)
    parser.add_argument("--rounds", type=int, default=9)
    options = parser.parse_args()
    programs = {"original": options.original.resolve(), "ours": options.ours.resolve()}
    with tempfile.TemporaryDirectory(prefix="io.", dir=".") as folder:
        image = Path(folder) / "disk"
        for form in ("raw", "qcow2"):
            for name, commands in WORKS.items():
                seen = {who: [] for who in programs}
                for n in range(options.rounds):
                    for who in list(programs)[:: 1 if n % 2 else -1]:
                        image.unlink(missing_ok=True)
                        subprocess.run(["qemu-img", "create", "-q", "-f", form, image, "1G"], check=True)
                        seen[who].append(one(programs[who], image, form, commands))
                print(f"{form}, {name}")
                for who, all_of in seen.items():
                    cells = [f"{statistics.median(v):9.1f} ({min(v):.1f}-{max(v):.1f}) {unit}" for v, unit in zip(zip(*all_of), ("ms", "ms of processor", "MiB"))]
                    print(f"  {who:8} " + "  ".join(cells), flush=True)


if __name__ == "__main__":
    main()
