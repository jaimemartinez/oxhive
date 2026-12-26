#!/usr/bin/env python3
"""How long a system takes to start in a machine inside a virtual server, again and again. Oxhive is not installed. Which processor the computer
has is said first.

    sudo packaging/trial/quick.py --image DEBIAN [--what parts|grows] [--turn N]

- parts: with what Oxhive gives to its machines, with QEMU alone, without one thing each time, and with shared memory. The order is another one with
  each --turn, and QEMU alone is measured at the beginning, in the middle and at the end: only if the three are alike can the others be compared.
- grows: in some computers each start takes longer than the one before. It is started with QEMU alone until it takes 1.4 times what it did, and
  then one thing that may put it right is done, and it is measured again. The first of those things is another one with each --turn.

With each figure, how KVM keeps the memory of the machines, in the computer and in the server. It ends with 2 if QEMU does not run."""
import argparse, sys

sys.dont_write_bytecode = True
from servers import Servers, host, say

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument("--image", required=True)
p.add_argument("--work", default="/var/tmp/oxhive-servers")
p.add_argument("--what", choices=("parts", "grows"), default="parts")
p.add_argument("--turn", type=int, default=0)
p.add_argument("--memory", type=int, default=4096)
p.add_argument("--limit", type=int, default=300)
p.add_argument("--inside", action="store_true", help="touch nothing of the computer: for one that others use")
A = p.parse_args()

# What Oxhive gives to a machine besides its processor, its memory and its disk (qemu.rs). The last one, only the later versions.
GIVES = {
    "the 16 places for devices": [x for n in range(16) for x in ("-device", f"pcie-root-port,id=port{n},chassis={n + 1},slot={n + 1},addr={9 + n // 8:#x}.{n % 8},io-reserve=0" + (",multifunction=on" if n % 8 == 0 else ""))],
    "the screen and the USB": ["-vga", "std", "-device", "qemu-xhci", "-device", "usb-tablet"],
    "room to grow": ["-smp", "1,maxcpus=4", "-m", "768M,maxmem=1536M", "-object", "memory-backend-ram,id=more,size=768M", "-device", "virtio-mem-pci,id=memory,memdev=more,block-size=2M,requested-size=0,addr=0xb"],
    "the processor `max`": ["-cpu", "max"],
    "the memory that goes back by itself": ["-device", "virtio-balloon-pci,free-page-reporting=on,deflate-on-oom=on,addr=0xc"]}
SHARED = ["-object", "memory-backend-memfd,id=ram,size=768M,share=on", "-machine", "memory-backend=ram"]
# Of all the machines that run there: pages of 4 KiB and of 2 MiB, tables thrown away for lack of room, and in how many pieces the free memory is.
KEPT = """mountpoint -q /sys/kernel/debug || mount -t debugfs debugfs /sys/kernel/debug; cd /sys/kernel/debug/kvm && for f in pages_4k pages_2m mmu_shadow_zapped mmu_recycled mmu_unsync nested_run; do [ -e $f ] && echo $f=$(cat $f); done
awk '/AnonHugePages|MemFree/ { print $1 $2 }' /proc/meminfo; awk '$4 == "Normal" { print "free_2m_or_more=" $14 + $15 }' /proc/buddyinfo"""
MEMORY = "sync; echo 3 >/proc/sys/vm/drop_caches; echo 1 >/proc/sys/vm/compact_memory"
MODULE = "m=$(ls -d /sys/module/kvm_amd /sys/module/kvm_intel 2>/dev/null | head -1 | xargs -r basename); test -n \"$m\"; modprobe -r $m; modprobe $m; test -e /dev/kvm"


def turned(those):
    n = A.turn % len(those)
    return those[n:] + those[:n]


def kept(s):
    say("   the computer:", host("sh", "-c", KEPT, ok=False).replace("\n", " "))
    say("   the server:", s.run(KEPT)[1].strip().replace("\n", " "))


def start(s, what, options=()):
    took = s.all.system(s, what, A.limit, options)
    kept(s)
    return took or A.limit


def parts(s):
    every = [x for k in GIVES for x in GIVES[k]]
    those = turned([("with what Oxhive gives", every), *((f"without {k}", [x for o in GIVES if o != k for x in GIVES[o]]) for k in GIVES), ("with QEMU alone and shared memory", SHARED)])
    alone = [start(s, "with QEMU alone")]
    for half in (those[:4], those[4:]):
        for what, options in half:
            start(s, what, options)
        alone.append(start(s, "with QEMU alone"))
    say("MEASURE QEMU alone, at the beginning, in the middle and at the end:", *(f"{t:.0f}" for t in alone), "" if max(alone) < 1.15 * min(alone) else "so these figures CANNOT be compared")


def again(s):
    s.shut_down()
    s.start()


def module(s):
    s.shut_down()
    host("bash", "-ec", MODULE)
    s.start()


def grows(s):
    first = last = start(s, "with QEMU alone, the first time")
    table = []
    those = [("the memory of the server is put in order", lambda s: s.sh(MEMORY, 120)), ("the memory of the computer is put in order", lambda s: host("sh", "-c", MEMORY)),
             ("the module of KVM is put again in the server", lambda s: s.sh("systemctl stop of-trial-quick 2>/dev/null; " + MODULE)), ("the server is switched off and on", again),
             ("the module of KVM is put again in the computer", module)]
    for what, f in turned([x for x in those if not (A.inside and "computer" in x[0])]):
        for _ in range(5):
            if last >= 1.4 * first:
                break
            last = start(s, "with QEMU alone")
        else:
            say(f"MEASURE it does not grow here: {first:.0f} s the first time, {last:.0f} s now")
            if not table:
                return
        try:
            f(s)
        except Exception as e:
            say(f"MEASURE it could not be tried: {what}: {e}")
            continue
        before, last = last, start(s, f"with QEMU alone after {what}")
        table.append(f"{what}: {before:.0f} -> {last:.0f}")
    say(f"MEASURE the first time {first:.0f} s |", " | ".join(table))


try:
    with Servers(["one"], image=A.image, memory=A.memory, cpus=4, work=A.work) as S:
        s = S["one"]
        s.packages("qemu-system-x86")
        say(s.sh("""grep -m1 '^model name' /proc/cpuinfo; uname -r; qemu-system-x86_64 --version | head -1
            cd /sys; grep -s . kernel/mm/transparent_hugepage/enabled kernel/mm/transparent_hugepage/shmem_enabled module/kvm_*/parameters/ept module/kvm_*/parameters/npt || true""").replace("\n", " | "))
        s.put(A.image, "/root/quick.img")
        {"parts": parts, "grows": grows}[A.what](s)
except SystemExit as e:
    say("BROKE", e)
    sys.exit(2)
