#!/usr/bin/env python3
"""Starts a machine without disks by the network, with the program that its card has in its ROM: the firmware finds it, it asks for an address and for a file, and a Linux of Debian comes and gets to its shell.

    packaging/engine/pxe.py PROGRAM [--cards e1000,virtio-net-pci] [--machines q35,pc] [--firmwares seabios,ovmf] [--beside QEMU]

The other end is a tap of this computer with dnsmasq. A card without ROM (`romfile=`) is tried too: SeaBIOS has no other way to the network, so nothing may be asked for. It runs as root in a container of Debian 13 that is thrown away, with KVM, the packages `ipxe`, `ipxe-qemu`, `seabios`, `ovmf`, `dnsmasq-base`, `iproute2`, `busybox-static` and
`cpio`, and that of a kernel in /kernels."""
import argparse, os, shutil, subprocess, sys, tempfile, time
from small import LINE, sh, system

TAP, NET = "oxpxe0", "198.18.9"
FIRMWARES = {"seabios": "/usr/share/seabios/bios-256k.bin", "ovmf": "/usr/share/ovmf/OVMF.fd"}
ROMS = {"e1000": "efi-e1000.rom", "e1000e": "efi-e1000e.rom", "virtio-net-pci": "efi-virtio.rom", "rtl8139": "efi-rtl8139.rom", "pcnet": "efi-pcnet.rom", "vmxnet3": "efi-vmxnet3.rom", "ne2k_pci": "efi-ne2k_pci.rom"}


def serve(at):
    """Whoever is not iPXE yet is a firmware of UEFI, and takes one first."""
    sh("ip", "tuntap", "add", TAP, "mode", "tap")
    sh("ip", "addr", "add", f"{NET}.1/24", "dev", TAP)
    sh("ip", "link", "set", TAP, "up")
    return subprocess.Popen(["dnsmasq", "--no-daemon", "--conf-file=/dev/null", "--port=0", f"--interface={TAP}", "--bind-interfaces", f"--dhcp-range={NET}.50,{NET}.99,1h", "--log-dhcp", "--enable-tftp", f"--tftp-root={at}/files", "--user=root",
                             "--dhcp-match=set:ipxe,175", "--dhcp-boot=tag:ipxe,boot.ipxe", "--dhcp-boot=tag:!ipxe,snponly.efi", f"--dhcp-leasefile={at}/leases"], stdin=subprocess.DEVNULL, stdout=open(f"{at}/served", "wb"), stderr=subprocess.STDOUT)


def read(path):
    try:
        with open(path, "rb") as f:
            return f.read()
    except FileNotFoundError:
        return b""


def one(program, at, machine, firmware, card, rom, limit):
    """Whether it got to the shell, how long it took, and what was asked of the server meanwhile."""
    serial, before = f"{at}/serial", len(read(f"{at}/served"))
    if os.path.exists(serial):
        os.remove(serial)
    # Where Debian has it, its package says.
    romfile = next(l for l in sh("dpkg", "-L", "ipxe-qemu").splitlines() if l.endswith("/" + rom)) if rom else ""
    order = [program, "-machine", machine, "-accel", "kvm", "-cpu", "host", "-m", "1024", "-nodefaults", "-display", "none", "-no-reboot", "-bios", FIRMWARES[firmware],
             "-netdev", f"tap,id=n,ifname={TAP},script=no,downscript=no", "-device", f"{card},netdev=n,mac=52:54:00:77:00:01,romfile={romfile}", "-serial", f"file:{serial}", "-debugcon", f"file:{at}/debug", "-global", "isa-debugcon.iobase=0x402"]
    began = time.monotonic()
    p = subprocess.Popen(order, stdin=subprocess.DEVNULL, stdout=open(f"{at}/said", "wb"), stderr=subprocess.STDOUT)
    up = False
    while not up and time.monotonic() - began < limit and p.poll() is None:
        up = b"= up" in read(serial)
        time.sleep(0.02)
    took = time.monotonic() - began
    p.kill()
    p.wait()
    return up, took, read(f"{at}/served")[before:].decode(errors="replace")


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--cards", default="e1000,virtio-net-pci")
    a.add_argument("--machines", default="q35,pc")
    a.add_argument("--firmwares", default="seabios,ovmf")
    a.add_argument("--beside")
    a = a.parse_args()
    at = tempfile.mkdtemp(dir="/var/tmp")
    kernel, disk = system(at)
    os.makedirs(f"{at}/files")
    for source, name in ((kernel, "linux"), (disk, "disk"), ("/usr/lib/ipxe/snponly.efi", "snponly.efi")):
        shutil.copy(source, f"{at}/files/{name}")
    with open(f"{at}/files/boot.ipxe", "w") as f:
        f.write(f"#!ipxe\nkernel linux initrd=disk {LINE}\ninitrd disk\nboot\n")
    server, bad = serve(at), 0
    time.sleep(1)
    who = [("ours", a.program)] + ([("qemu", a.beside)] if a.beside else [])
    for machine in a.machines.split(","):
        for firmware in a.firmwares.split(","):
            for card in a.cards.split(","):
                for name, program in who:
                    up, took, asked = one(program, at, machine, firmware, card, ROMS[card], 120)
                    files = [l.split(f"{at}/files/")[1].split()[0] for l in asked.splitlines() if " sent " in l and "/files/" in l]
                    print("ok" if up else "FAIL", f"{machine}, {firmware}, {card}, {name}: {took:.1f} s; it took {files}", flush=True)
                    if not up:
                        bad += name == "ours"
                        for what in ("said", "debug", "serial"):
                            print(f"  {what}:", *read(f"{at}/{what}").decode(errors="replace").splitlines()[-30:], sep="\n    ")
                        print("  served:", *asked.splitlines()[-25:], sep="\n    ", flush=True)
    if "seabios" in a.firmwares:
        up, _, asked = one(a.program, at, "q35", "seabios", "e1000", "", 15)
        # The firmware has to have got to its end, or it says nothing of the ROM.
        ended = b"No bootable device" in read(f"{at}/debug")
        quiet = ended and not up and "DHCPDISCOVER" not in asked
        bad += not quiet
        print("ok" if quiet else "FAIL", "without a ROM nothing is asked for" + ("" if ended else ": the firmware did not get to its end"), flush=True)
    server.kill()
    sys.exit(bad and f"{bad} did not do what they should")


if __name__ == "__main__":
    main()
