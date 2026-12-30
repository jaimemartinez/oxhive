#!/usr/bin/env python3
"""Asks QEMU what is seen from 0xC0000 to 1 MiB in each of the four ways of its registers, to compare ours with it.

    pams.py PROGRAM > crates/oxhive-engine-boards/tests/pams.tsv

The firmware has 128 KiB, and each word of it is its own place. A line for each piece and each way (reads by bit 0, writes by bit 1): the board, where the piece begins, the way, a word of it as it comes, the same
after writing there 0xA5A5A5A5, and what the memory has then."""
import os, socket, struct, subprocess, sys, tempfile


def ask(program, board, first):
    folder = tempfile.mkdtemp()
    with open(folder + "/bios", "wb") as f:
        f.write(b"".join(struct.pack("<I", n) for n in range(0, 0x20000, 4)))
    server = socket.socket(socket.AF_UNIX)
    server.bind(folder + "/q")
    server.listen()
    words = [program, "-machine", board, "-accel", "tcg", "-qtest", "unix:" + folder + "/q", "-qtest-log", "none", "-nodefaults", "-display", "none", "-S", "-m", "16", "-bios", folder + "/bios"]
    child = subprocess.Popen(words, stdin=subprocess.DEVNULL)
    server.settimeout(20)
    line = server.accept()[0].makefile("rw")

    def say(text):
        line.write(text + "\n")
        line.flush()
        while not (answer := line.readline()).startswith("OK"):
            if not answer or answer.startswith("FAIL"):
                sys.exit(f"{text}: {answer}")
        return int((answer.split() + ["0", "0"])[1], 0)

    for n in range(13):
        start = 0xF0000 if n == 0 else 0xBC000 + n * 0x4000
        register = first + (n + 1) // 2
        shift = 4 if n % 2 == 0 else 0

        def way(how):
            say(f"outl 0xcf8 {1 << 31 | register & ~3:#x}")
            say(f"outb {0xCFC + register % 4:#x} {how << shift:#x}")

        for how in range(4):
            way(3)
            say(f"writel {start + 0x100:#x} 0x11111111")
            way(how)
            before = say(f"readl {start + 0x100:#x}")
            say(f"writel {start + 0x100:#x} 0xa5a5a5a5")
            after = say(f"readl {start + 0x100:#x}")
            way(3)
            memory = say(f"readl {start + 0x100:#x}")
            print(board, f"{start:x}", how, f"{before:x}", f"{after:x}", f"{memory:x}", sep="\t")
    child.kill()
    child.wait()


ask(sys.argv[1], "pc", 0x59)
ask(sys.argv[1], "q35", 0x90)
