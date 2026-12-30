#!/usr/bin/env python3
"""The firmware of Debian 13 in two flashes, its program and its variables, in our engine and in Debian's QEMU: what it leaves written, also when the engine is killed at any moment, and Secure Boot with the signed system of Debian and with one that is not.

    packaging/engine/flash.py PROGRAM

It runs as root in a container that is thrown away (WHAT=flash firmware.sh), with KVM. It goes on after something that does not do what it should, and ends badly."""
import os, shutil, struct, subprocess, sys, tempfile, time
import firmware
from firmware import ok, plain, run
from small import LINE, system

QEMU = "qemu-system-x86_64"
CODE, VARS = "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
SECURE, KEYS = "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd", "/usr/share/OVMF/OVMF_VARS_4M.ms.fd"
SHIM, GRUB = "/usr/lib/shim/shimx64.efi.signed", "/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed"
SMM = ["-global", "driver=cfi.pflash01,property=secure,value=on"]
AT_REST = [b"UEFI Interactive Shell", b"Shell>", b"No bootable option", b"BdsDxe: No"]
KVM = ["-accel", "kvm", "-cpu", "host", "-m", "1024", "-smp", "1"]


def flashes(code, variables):
    return ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}", "-drive", f"if=pflash,unit=1,format=raw,file={variables}"]


def variables(path):
    """What the store of variables has, or why it is no good. The form is that of the public specification of the platform and of the firmware's store."""
    data = open(path, "rb").read()
    at = struct.unpack_from("<H", data, 48)[0]
    size = struct.unpack_from("<I", data, at + 16)[0]
    end, at, out = at + size, at + 28, {}
    while at + 60 <= end and data[at:at + 2] == b"\xaa\x55":
        state, attributes = data[at + 2], struct.unpack_from("<I", data, at + 4)[0]
        name, long = struct.unpack_from("<II", data, at + 36)
        body = at + 60
        if state == 0xff:
            # Its head was not finished: the firmware goes over it.
            return out, None
        if name == 0xffffffff or body + name + long > end:
            return out, f"a variable at {at:#x} goes out of the store"
        if state in (0x3f, 0x3e):
            out[data[at + 44:at + 60].hex()[:8] + " " + data[body:body + name].decode("utf-16-le").rstrip("\0")] = (attributes, data[body + name:body + name + long])
        at = (body + name + long + 3) & ~3
    return out, None if set(data[at:end]) <= {0xff} else f"there is something after the last variable, at {at:#x}"


def kept(program, at, machine):
    left = {}
    for who, bin in (("ours", program), ("qemu", QEMU)):
        mine = f"{at}/{who}-{machine}.vars"
        shutil.copy(VARS, mine)
        for turn in ("first", "second"):
            took, text, more = run(bin, at, ["-machine", machine, *KVM, *flashes(CODE, mine)], AT_REST, 90, f"flash-{who}")
            ok(took is not None, f"{machine}, two flashes, {who}, {turn} start: {took or 0:.0f} ms{more}")
            if took is None:
                print(*plain(text["said"] + text["serial"])[-30:], sep="\n      ")
        left[who], why = variables(mine)
        ok(why is None and len(left[who]) > len(variables(VARS)[0]), f"{machine}: {who} left {len(left[who])} variables; {why}")
    ours, its = left["ours"], left["qemu"]
    ok(ours.keys() == its.keys(), f"{machine}: the same variables: only ours {sorted(ours.keys() - its.keys())}, only its {sorted(its.keys() - ours.keys())}")
    print("   with another value:", sorted(k for k in ours.keys() & its.keys() if ours[k] != its[k]))
    # Each one goes on with what the other one left.
    for who, bin, of in (("ours", program, "qemu"), ("qemu", QEMU, "ours")):
        took, _, _ = run(bin, at, ["-machine", machine, *KVM, *flashes(CODE, f"{at}/{of}-{machine}.vars")], AT_REST, 90, "flash-other")
        ok(took is not None, f"{machine}: {who} goes on with the variables of {of}")


def killed(program, at):
    """Killed at any moment of its first start, which is when most is written. It proves less than a power cut: the node goes on, so nothing of what it had not yet given to the drive is lost. That the variables stand a cut is proved by a_variable_is_old_or_new_after_a_power_cut, in crates/oxhive-engine/src/flash.rs, with a drive that loses what it was not asked to keep."""
    mine, seen = f"{at}/killed.vars", set()
    for turn in range(40):
        shutil.copy(VARS, mine)
        p = subprocess.Popen([program, "-machine", "q35", *KVM, *flashes(CODE, mine), "-nodefaults", "-display", "none", "-serial", "null"], stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.1 + turn * 0.04)
        p.kill()
        p.wait()
        has, why = variables(mine)
        if why:
            ok(False, f"killed after {100 + turn * 40} ms: {why}")
        if len(has) not in seen:
            seen.add(len(has))
            took, _, _ = run(program, at, ["-machine", "q35", *KVM, *flashes(CODE, mine)], AT_REST, 90, "flash-again")
            ok(took is not None and variables(mine)[1] is None, f"killed after {100 + turn * 40} ms, with {len(has)} variables written, it starts again")
    ok(len(seen) > 2, f"it was killed with {sorted(seen)} variables written")


# With all the memory in reach it says the state of the second flash, the same once it is cleared, the same after writing one byte, and that byte. Its table is in the first flash, so its segment is already marked as used: if not, the processor would write there.
PROBE = """
    .code16
    .globl _start
_start:
    cli
    lgdtl %cs:table
    movl %cr0, %eax
    orb $1, %al
    movl %eax, %cr0
    movw $8, %bx
    movw %bx, %ds
    andb $0xfe, %al
    movl %eax, %cr0
    movw $0x402, %dx
    movl $0xfffd0000, %edi
    movb $0x70, (%edi)
    movb (%edi), %al
    outb %al, %dx
    movb $0x50, (%edi)
    movb $0x70, (%edi)
    movb (%edi), %al
    outb %al, %dx
    movb $0x10, (%edi)
    movb $0x5a, (%edi)
    movb $0x70, (%edi)
    movb (%edi), %al
    outb %al, %dx
    movb $0xff, (%edi)
    movb (%edi), %al
    outb %al, %dx
    movb $0x2e, %al
    outb %al, %dx
1:  hlt
    jmp 1b
    .balign 8
rows:
    .quad 0, 0x00cf93000000ffff
table:
    .word 15
    .long 0xf0000 + rows
    .org 0xfff0
    ljmp $0xf000, $0
    .org 0x10000
"""


def closed(program, at):
    """Out of the mode of the firmware nobody writes in a flash that is only for it."""
    with open(f"{at}/probe.s", "w") as f:
        f.write(PROBE)
    subprocess.run(["gcc", "-m32", "-c", f"{at}/probe.s", "-o", f"{at}/probe.o"], check=True)
    subprocess.run(["objcopy", "-O", "binary", "-j", ".text", f"{at}/probe.o", f"{at}/probe"], check=True)
    for more in [], SMM:
        its = None
        # QEMU says what is right.
        for who, bin in (("qemu", QEMU), ("ours", program)):
            with open(f"{at}/probe.vars", "wb") as f:
                f.write(b"\xff" * 0x20000)
            _, text, more_said = run(bin, at, ["-machine", "q35,smm=on", *KVM, *flashes(f"{at}/probe", f"{at}/probe.vars"), *more], [b"."], 10, "probe")
            said, left = open(f"{at}/probe.debug", "rb").read(), open(f"{at}/probe.vars", "rb").read(1)[0]
            its = its or (said, left)
            good = said == b"\xff" * 4 + b"." and left == 0xff if more else said[3:] == b"\x5a." and left == 0x5a
            ok(good and (said, left) == its, f"a write from outside of SMM, {'closed' if more else 'open'}, {who}: it reads {said.hex()}, and {left:02x} is in the file {text['said'].strip()}")


def disk(at, name, kernel, initrd):
    """A disk that starts as that of an installed Debian: shim, GRUB and the kernel, each one signed."""
    out = f"{at}/{name}.img"
    with open(out, "wb") as f:
        f.truncate(200 << 20)
    subprocess.run(["mformat", "-i", out, "-F", "::"], check=True)
    with open(f"{at}/grub.cfg", "w") as f:
        f.write(f"set timeout=0\nserial --unit=0 --speed=115200\nterminal_output serial\nlinux /vmlinuz {LINE}\ninitrd /initrd\nboot\n")
    subprocess.run(["mmd", "-i", out, "::/EFI", "::/EFI/BOOT", "::/EFI/debian"], check=True)
    for a, b in ((SHIM, "EFI/BOOT/BOOTX64.EFI"), (GRUB, "EFI/BOOT/grubx64.efi"), (f"{at}/grub.cfg", "EFI/debian/grub.cfg"), (kernel, "vmlinuz"), (initrd, "initrd")):
        subprocess.run(["mcopy", "-i", out, a, f"::/{b}"], check=True)
    return out


def signed(program, at):
    kernel, initrd = system(at)
    bare, touched = f"{at}/bare", f"{at}/touched"
    shutil.copy(kernel, bare)
    subprocess.run(["sbattach", "--remove", bare], check=True)
    data = bytearray(open(kernel, "rb").read())
    data[len(data) // 2] ^= 1
    with open(touched, "wb") as f:
        f.write(data)
    refused = [b"bad shim signature", b"Security Violation", b"Access Denied", b"prohibited by secure boot", b"you need to load the kernel first"]
    for name, which, good in (("signed", kernel, True), ("without a signature", bare, False), ("signed, with one bit changed", touched, False)):
        image = disk(at, "system", which, initrd)
        for who, bin in (("ours", program), ("qemu", QEMU)):
            mine = f"{at}/secure.vars"
            shutil.copy(KEYS, mine)
            args = ["-machine", "q35,smm=on", *KVM, *SMM, *flashes(SECURE, mine), "-drive", f"if=virtio,format=raw,file={image}"]
            took, text, more = run(bin, at, args, [b"= up", *refused], 90, f"secure-{who}")
            up = "= up" in text["serial"]
            ok(took is not None and up == good, f"Secure Boot, a kernel {name}, {who}: {'it starts' if up else 'refused' if took else 'nothing'}, {took or 0:.0f} ms{more}")
            for l in plain(text["serial"]):
                if "ecure" in l or "signature" in l:
                    print("     ", l)
            if took is None or up != good:
                print(*plain(text["said"] + text["serial"])[-40:], sep="\n      ")


def main():
    program = sys.argv[1]
    at = tempfile.mkdtemp(dir="/dev/shm")
    closed(program, at)
    for machine in ("q35", "pc"):
        kept(program, at, machine)
    killed(program, at)
    signed(program, at)
    sys.exit(firmware.bad and f"{firmware.bad} did not do what they should")


if __name__ == "__main__":
    main()
