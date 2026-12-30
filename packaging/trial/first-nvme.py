#!/usr/bin/env python3
"""That a machine with legacy BIOS starts from an NVMe drive whatever its memory, as Oxhive gives it: behind a port.
SeaBIOS gives a drive without a port an address above 4 GiB when the machine has memory there, and then cannot read it.
It needs only QEMU with KVM, and leaves nothing: python3 first-nvme.py [ROUNDS]. The drive is an imitation of QEMU, not a real one."""
import os, subprocess, sys, tempfile, time

SAID = b"IT-STARTED"
# Says it by port 0xe9 and stops: mov si,text; lodsb; test al,al; jz end; out 0xe9,al; jmp; end: cli; hlt.
CODE = b"\xfa\x31\xc0\x8e\xd8\xfc\xbe\x14\x7c\xac\x84\xc0\x74\x04\xe6\xe9\xeb\xf7\xf4\x90" + SAID + b"\0"
SECTOR = CODE.ljust(510, b"\0") + b"\x55\xaa"


def starts(folder, port, memory, more, seconds=15):
    disk, said = os.path.join(folder, "disk"), os.path.join(folder, "said")
    with open(disk, "wb") as f:
        f.write(SECTOR)
        f.truncate(64 << 20)
    open(said, "wb").close()
    args = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "max", "-smp", "2", "-display", "none", "-serial", "none", "-monitor", "none",
            "-debugcon", f"file:{said}", "-drive", f"file={disk},format=raw,if=none,id=d", "-device", "pcie-root-port,id=cards11,chassis=11,slot=11",
            "-device", "nvme,serial=ONE,drive=d,bootindex=1" + (",bus=cards11" if port else "")]
    args += ["-m", f"{memory}M,maxmem={memory + more}M", "-object", f"memory-backend-ram,id=more,size={more}M", "-device", "virtio-mem-pci,memdev=more"] if more else ["-m", f"{memory}M"]
    q = subprocess.Popen(args)
    try:
        end = time.monotonic() + seconds
        while time.monotonic() < end and q.poll() is None:
            if open(said, "rb").read() == SAID:
                return True
            time.sleep(0.1)
        if q.poll() is not None:
            sys.exit(f"QEMU ended by itself: {q.returncode}")
        return False
    finally:
        q.kill()
        q.wait()


bad = 0
with tempfile.TemporaryDirectory() as folder:
    for _ in range(int(sys.argv[1]) if len(sys.argv) > 1 else 3):
        for memory, more in ((1024, 0), (2815, 0), (2816, 0), (3072, 0), (6144, 0), (1024, 4096), (3072, 8192)):
            ok = starts(folder, True, memory, more)
            bad += not ok
            print("ok  " if ok else "BAD ", f"behind its port, {memory} MiB and room for {more} more", flush=True)
    # Not a fault of Oxhive: it tells whether this SeaBIOS still has the limit.
    print("note", "without a port, 3072 MiB:", "it starts" if starts(folder, False, 3072, 0) else "it does not start")
sys.exit(f"{bad} did not start" if bad else 0)
