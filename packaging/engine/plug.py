#!/usr/bin/env python3
"""Puts a disk in a whole Debian 13 while it runs, and takes it out: the guest finds it by itself, writes in it, lets it go, and it can be put again, also after a restart.

    packaging/engine/plug.py PROGRAM IMG IMAGE OUT [--machine q35|pc|...] [--port-tells] [--firmware seabios|ovmf]      PROGRAM is our engine or a QEMU; the rest, as in debian.py

In `pc` it goes in the first bus, and in `q35` behind a port. The guest is told by ACPI; with `--port-tells`, in q35, by the port itself. It runs as root in a Debian 13 with KVM. In OUT it leaves `serial.txt` and `events.txt`."""
import argparse, os, re, subprocess, sys, time

import debian
from watchdog import Events

TURNS, SIZE = 3, 64 << 20


class Orders(Events):
    """The same, and the answer of each order."""

    def answer(self, name, **arguments):
        self.order(name, arguments)
        end = time.monotonic() + 20
        while not self.answers:
            assert time.monotonic() < end, f"{name} has no answer"
            time.sleep(0.01)
        got = self.answers.pop(0)
        assert "return" in got, f"{name} {arguments}: {got}"
        return got["return"]


def main():
    a = argparse.ArgumentParser()
    for n in ("program", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--machine", default="q35")
    a.add_argument("--port-tells", action="store_true")
    a.add_argument("--firmware", choices=["seabios", "ovmf"])
    a = a.parse_args()
    at = "/var/tmp/plug"
    os.makedirs(at, exist_ok=True)
    os.makedirs(a.out, exist_ok=True)
    start = debian.firmware(a.firmware, at) if a.firmware else debian.direct(a.img, a.image, at)[0]
    for n in ("disk.qcow2", "serial", "qmp"):
        if os.path.exists(f"{at}/{n}"):
            os.remove(f"{at}/{n}")
    debian.sh(a.img, "create", "-f", "qcow2", "-b", a.image, "-F", "qcow2", f"{at}/disk.qcow2")
    with open(f"{at}/more", "wb") as f:
        f.truncate(SIZE)
    args = [a.program, "-machine", a.machine, "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-nodefaults", "-display", "none", *start()]
    if a.port_tells:
        args += ["-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off"]
    bus = "pci.0"
    if "q35" in a.machine:
        args += ["-device", "pcie-root-port,id=port,chassis=1,slot=1"]
        bus = "port"
    args += ["-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0"]
    args += ["-serial", f"unix:{at}/serial,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off", "-S"]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        run(p, at, a.out, began, bus)
    finally:
        p.kill()


def run(p, at, out, began, bus):
    serial = debian.Serial(f"{at}/serial", began, f"{out}/serial.txt")
    qmp = Orders(f"{at}/qmp", began, f"{out}/events.txt")
    qmp.start()
    qmp.answer("qmp_capabilities")
    qmp.answer("cont")

    # Without the words of the kernel, that would come in the middle of an answer.
    def enter():
        serial.until(debian.LOGIN, 300)
        serial.s.sendall(b"root\n")
        serial.until(debian.PROMPT, 60)
        serial.ask("dmesg -n 1; stty -echo cols 200; bind 'set enable-bracketed-paste off'")

    def disks():
        return int(re.search(r"disks=(\d+)", serial.ask("echo disks=$(ls -d /sys/block/vd* | wc -l)"))[1])

    def until(what, limit=20):
        end = time.monotonic() + limit
        while not what():
            assert time.monotonic() < end, "it did not come"
            time.sleep(0.05)

    def turn(n):
        # Each with its own block node, that goes with it.
        qmp.answer("blockdev-add", **{"driver": "raw", "node-name": "more", "file": {"driver": "file", "filename": f"{at}/more"}})
        was = time.monotonic()
        qmp.answer("device_add", driver="virtio-blk-pci", id="hot", drive="more", bus=bus)
        until(lambda: disks() == 2)
        came = time.monotonic() - was
        said = serial.ask(f"b=$(ls -d /sys/block/vd* | tail -1); d=/dev/${{b##*/}}; head -c 20000000 /dev/urandom >/run/a && dd if=/run/a of=$d bs=1M conv=notrunc,fsync status=none; "
                          "echo 3 >/proc/sys/vm/drop_caches; head -c 20000000 $d | cmp - /run/a && echo the-same-$?; cat $b/size", 60)
        assert "the-same-0" in said and str(SIZE // 512) in said, said
        was, before = time.monotonic(), len(qmp.of("DEVICE_DELETED"))
        qmp.answer("device_del", id="hot")
        until(lambda: any(e[2].get("device") == "hot" for e in qmp.of("DEVICE_DELETED")[before:]), 30)
        gone = time.monotonic() - was
        until(lambda: disks() == 1)
        qmp.answer("blockdev-del", **{"node-name": "more"})
        print(f"turn {n}: it was seen after {came:.2f} s, and gone after {gone:.2f} s", flush=True)

    enter()
    print(serial.ask("journalctl -b -k --no-pager | grep -iE 'acpiphp|pciehp|hotplug|_OSC' | tail -n 20"), flush=True)
    assert disks() == 1
    for n in range(TURNS):
        turn(n + 1)
    serial.s.sendall(b"reboot\n")
    enter()
    turn("after the restart")
    print(serial.ask("journalctl -b -k -p warning --no-pager | tail -n 20"), flush=True)
    serial.s.sendall(b"poweroff\n")
    code = p.wait(120)
    assert code == 0, code
    print("ok: a disk was put and taken out with the machine running")


if __name__ == "__main__":
    sys.exit(main())
