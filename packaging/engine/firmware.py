#!/usr/bin/env python3
"""The firmwares of Debian 13, as they come, in our engine and in Debian's QEMU: what each one says of itself, whether it gets to its end, and how long it takes.

    packaging/engine/firmware.py PROGRAM

It runs as root in a container that is thrown away (firmware.sh), with KVM. It goes on after something that does not do what it should, and ends badly."""
import argparse, difflib, os, re, struct, subprocess, sys, tempfile, time
from small import LINE, system

SEABIOS, OVMF = "/usr/share/seabios/bios-256k.bin", "/usr/share/ovmf/OVMF.fd"
bad = 0


def ok(good, what):
    global bad
    print("ok" if good else "FAIL", what, flush=True)
    bad += not good
    return good


def run(program, at, args, ends, limit, name):
    """Until one of `ends` is in what the serial port or the debug port say. Gives both, and the ms that it took."""
    serial, debug = f"{at}/{name}.serial", f"{at}/{name}.debug"
    for f in (serial, debug):
        if os.path.exists(f):
            os.unlink(f)
    began = time.monotonic()
    with open(f"{at}/{name}.said", "wb") as said:
        p = subprocess.Popen([program, *args, "-nodefaults", "-display", "none", "-no-reboot", "-serial", f"file:{serial}", "-debugcon", f"file:{debug}", "-global", "isa-debugcon.iobase=0x402"], stdin=subprocess.DEVNULL, stdout=said, stderr=said)
    read = lambda f: open(f, "rb").read() if os.path.exists(f) else b""
    took = None
    while time.monotonic() - began < limit and p.poll() is None:
        if any(e in read(serial) or e in read(debug) for e in ends):
            took = (time.monotonic() - began) * 1000
            break
        time.sleep(0.005)
    memory = ""
    if p.poll() is None:
        # What it has of its own at rest, without the memory of the guest nor its firmware.
        time.sleep(0.5)
        with open(f"/proc/{p.pid}/smaps") as f:
            piece, own = 0, 0
            for l in f:
                if m := re.match(r"([0-9a-f]+)-([0-9a-f]+) ", l):
                    piece = int(m[2], 16) - int(m[1], 16)
                elif l.startswith("Pss:") and piece < 100 << 20:
                    own += int(l.split()[1])
        memory = f", {own} KiB of its own"
    p.kill()
    code = p.wait()
    text = {k: read(f"{at}/{name}.{k}").decode(errors="replace") for k in ("serial", "debug", "said")}
    return took, text, f"{memory}" if took else f" (it ended with {code}){memory}"


def plain(text):
    """Without what changes from one time to another."""
    return [l.rstrip() for l in re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text).replace("\r", "\n").split("\n") if l.strip()]


def both(program, at, args, ends, limit, name, show):
    say = []
    for who, bin in (("ours", program), ("qemu", "qemu-system-x86_64")):
        took, text, more = run(bin, at, args, ends, limit, f"{name}-{who}")
        good = took is not None
        (ok if who == "ours" else lambda g, w: print("  ", w, "" if g else ": NOT REACHED"))(good, f"{name}, {who}: {took or 0:.0f} ms{more}")
        say.append(plain(text[show]))
        if not good or text["said"].strip():
            for k in ("said", "debug", "serial"):
                print(f"   {who} {k}:", *plain(text[k])[-40:], sep="\n      ")
    lines = list(difflib.unified_diff(say[1], say[0], "qemu", "ours", lineterm="", n=0))
    print(f"   what they say in {show}: {len(say[0])} lines ours, {len(say[1])} its; the difference:", *lines[:150], sep="\n      ", flush=True)


# A firmware of 64 KiB that puts the sector of cpuid.S where a disk would have, and goes there.
ROM = """
    .code16
    .globl _start
_start:
    .incbin "%s"
    cli
    cld
    movw $0xf000, %%ax
    movw %%ax, %%ds
    xorw %%ax, %%ax
    movw %%ax, %%es
    xorw %%si, %%si
    movw $0x7c00, %%di
    movw $256, %%cx
    rep movsw
    ljmp $0, $0x7c00
    .org 0xfff0
    ljmp $0xf000, $0x200
    .org 0x10000
"""
WINDOWS = "hv-relaxed,hv-vapic,hv-spinlocks=8191,hv-time,hv-vpindex,hv-runtime,hv-synic,hv-stimer,hv-frequencies,hv-reset,hv-tlbflush,hv-ipi"
MORE = ["host", "host," + WINDOWS, "host,hv-crash,hv-reenlightenment,hv-xmm-input,hv-avic,hv-vapic", "host,hv-relaxed,hv-vendor-id=Oxhive", f"host,{WINDOWS},hv-stimer-direct,hv-tlbflush-ext", "host,hv-relaxed,hv-no-nonarch-coresharing=auto", "host,hv-passthrough", "host,hv-stimer", "host,hv-synic"]


def rom(at):
    gcc = ["gcc", "-m32", "-nostdlib", "-static"]
    with open(f"{at}/rom.S", "w") as f:
        f.write(ROM % f"{at}/sector")
    for source, to, base in (("packaging/engine/cpuid.S", "sector", "0x7c00"), (f"{at}/rom.S", "rom", "0")):
        subprocess.run([*gcc, f"-Wl,-Ttext={base},--oformat=binary,--build-id=none", "-o", f"{at}/{to}", source], check=True)
    return f"{at}/rom"


def cpuid(program, at, model, cpus):
    """What the first processor says of itself, leaf by leaf, or what the program says."""
    out = f"{at}/cpuid"
    if os.path.exists(out):
        os.unlink(out)
    with open(f"{at}/cpuid.said", "wb") as said:
        p = subprocess.Popen([program, "-machine", "q35", "-accel", "kvm", "-cpu", model, "-smp", cpus, "-m", "64", "-nodefaults", "-display", "none", "-bios", f"{at}/rom", "-debugcon", f"file:{out}", "-global", "isa-debugcon.iobase=0xe9"], stdin=subprocess.DEVNULL, stdout=said, stderr=said)
    before, same = -1, 0
    for _ in range(400):
        time.sleep(0.05)
        now = os.path.getsize(out) if os.path.exists(out) else 0
        same = same + 1 if now == before and now else 0
        before = now
        if same > 10 or p.poll() is not None:
            break
    p.kill()
    p.wait()
    data = open(out, "rb").read() if os.path.exists(out) else b""
    if not data:
        return ["it says: " + open(f"{at}/cpuid.said").read().strip().split(": ", 1)[-1]]
    return [f"{l:08x}.{s:x} {a:08x} {b:08x} {c:08x} {d:08x}" for l, s, a, b, c, d in struct.iter_unpack("<6I", data[:len(data) // 24 * 24]) if a or b or c or d]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--only")
    a = a.parse_args()
    at = tempfile.mkdtemp(dir="/dev/shm")
    rom(at)
    for cpus in ("1", "4"):
        for model in MORE if cpus == "1" else MORE[:1]:
            ours, its = cpuid(a.program, at, model, cpus), cpuid("qemu-system-x86_64", at, model, cpus)
            print(f"CPUID of {model} with {cpus}: {len(ours)} leaves ours, {len(its)} its; the difference:", *difflib.unified_diff(its, ours, "qemu", "ours", lineterm="", n=0), sep="\n      ", flush=True)
    kernel, disk = system(at)
    kvm = ["-accel", "kvm", "-cpu", "host", "-m", "1024"]
    for machine in ("q35", "pc"):
        for cpus in ("1", "4"):
            args = ["-machine", machine, *kvm, "-smp", cpus]
            name = f"{machine}-{cpus}"
            if a.only and a.only not in name:
                continue
            both(a.program, at, [*args, "-bios", SEABIOS], [b"No bootable device"], 30, f"seabios-{name}", "debug")
            both(a.program, at, [*args, "-bios", OVMF], [b"UEFI Interactive Shell", b"Shell>", b"No bootable option", b"BdsDxe: No"], 90, f"ovmf-{name}", "serial")
            both(a.program, at, [*args, "-bios", OVMF, "-kernel", kernel, "-initrd", disk, "-append", LINE], [b"= up"], 90, f"linux-by-ovmf-{name}", "serial")
    sys.exit(bad and f"{bad} did not do what they should")


if __name__ == "__main__":
    main()
