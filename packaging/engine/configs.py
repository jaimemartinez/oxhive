#!/usr/bin/env python3
"""Asks QEMU how the configuration of its bridges, ports and chips is, to compare ours with it.

    configs.py PROGRAM > crates/oxhive-engine-boards/tests/configs.tsv

Each case begins with `=`, the board, where its function is (bus and devfn, in hexadecimal) and the devices that are added, one after another, each behind the one before.
Then comes a line for each word of 4 bytes that is not 0 all three times, but for those past 0x100 that are of nobody, where QEMU keeps whatever is written: where it is, how it comes, how it is after writing ones there, and after writing zeros."""
import socket, subprocess, sys, tempfile, os

Q35, PC = "q35", "pc"
PORT = "pcie-root-port,chassis=9,slot=1"
CASES = [
    (Q35, 0, 0x00, []),
    (Q35, 0, 0xF8, []),
    (Q35, 0, 0xFA, []),
    (Q35, 0, 0xFB, []),
    (PC, 0, 0x00, []),
    (PC, 0, 0x08, []),
    (PC, 0, 0x09, []),
    (PC, 0, 0x0B, []),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,port=7"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,hotplug=off"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,power_controller_present=off"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,x-speed=2_5,x-width=1,disable-acs=on"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,x-speed=8,x-width=4,aer_log_max=0"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,x-speed=2_5,x-width=4"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,x-speed=5,x-width=1"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,bus-reserve=2,io-reserve=4K,mem-reserve=2M,pref64-reserve=64M"]),
    (Q35, 0, 0x20, ["pcie-root-port,chassis=3,slot=5,io-reserve=0,pref32-reserve=1M"]),
    (Q35, 0, 0x20, ["ioh3420,chassis=3,slot=5,port=7"]),
    (Q35, 1, 0x00, [PORT, "x3130-upstream"]),
    (Q35, 2, 0x18, [PORT, "x3130-upstream", "xio3130-downstream,chassis=8,slot=2,port=3,addr=3"]),
    (Q35, 0, 0x20, ["pci-bridge,chassis_nr=7"]),
    (Q35, 0, 0x20, ["pci-bridge,chassis_nr=7,shpc=off"]),
    (Q35, 0, 0x20, ["pci-bridge,chassis_nr=7,msi=off,mem-reserve=1M"]),
    (PC, 0, 0x20, ["pci-bridge,chassis_nr=7"]),
    (Q35, 0, 0x20, ["pcie-pci-bridge"]),
    (Q35, 0, 0x20, ["pcie-pci-bridge,msi=off"]),
    (Q35, 1, 0x00, [PORT, "pcie-pci-bridge"]),
    (Q35, 0, 0x20, ["i82801b11-bridge"]),
]
EXPRESS = 0xB0000000


def ask(program, board, bus, devfn, devices):
    folder = tempfile.mkdtemp()
    server = socket.socket(socket.AF_UNIX)
    server.bind(folder + "/q")
    server.listen()
    words = [program, "-machine", board, "-accel", "tcg", "-qtest", "unix:" + folder + "/q", "-qtest-log", "none", "-nodefaults", "-display", "none", "-S"]
    for n, d in enumerate(devices):
        where = "" if "addr=" in d else ",addr=4" if n == 0 else ",addr=0"
        words += ["-device", f"{d},id=d{n}{where}" + (f",bus=d{n - 1}" if n else "")]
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

    def place(b, d, at):
        if at < 256:
            say(f"outl 0xcf8 {1 << 31 | b << 16 | d << 8 | at:#x}")
        return EXPRESS + (b << 20 | d << 12 | at)

    def get(b, d, at):
        there = place(b, d, at)
        return say("inl 0xcfc") if at < 256 else say(f"readl {there:#x}")

    def put(b, d, at, value):
        there = place(b, d, at)
        say(f"outl 0xcfc {value:#x}" if at < 256 else f"writel {there:#x} {value:#x}")

    if board == Q35:
        put(0, 0, 0x60, EXPRESS | 1)
    # The numbers of the buses on the way.
    for n in range(bus):
        put(n, 0x20 if n == 0 else 0, 0x18, 0xFF << 16 | n + 1 << 8 | n)
    print("=", board, f"{bus:x}", f"{devfn:x}", *devices, sep="\t")
    for at in range(0, 4096 if board == Q35 else 256, 4):
        # That word of the host bridge is what this comes by.
        if at >= 256 and (board, bus, devfn) == (Q35, 0, 0):
            break
        first = get(bus, devfn, at)
        put(bus, devfn, at, 0xFFFFFFFF)
        ones = get(bus, devfn, at)
        put(bus, devfn, at, 0)
        zeros = get(bus, devfn, at)
        put(bus, devfn, at, first)
        if at >= 256 and first == ones == 0xFFFFFFFF:
            break
        if (first or ones or zeros) and not (at >= 256 and (first, ones, zeros) == (0, 0xFFFFFFFF, 0)):
            print(f"{at:x}", f"{first:x}", f"{ones:x}", f"{zeros:x}", sep="\t")
    child.kill()
    child.wait()
    os.unlink(folder + "/q")


for case in CASES:
    ask(sys.argv[1], *case)
