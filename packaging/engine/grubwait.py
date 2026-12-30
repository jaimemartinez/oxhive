#!/usr/bin/env python3
"""What the boot loader waits for before its menu: starts a Debian by the firmware of UEFI only until the menu, by turns, with several disks and in both programs.

    packaging/engine/grubwait.py ENGINE IMG IMAGE QEMU TURNS"""
import collections, os, re, shutil, statistics, subprocess, sys, time
import debian

engine, img, image, qemu, turns = *map(os.path.abspath, sys.argv[1:5]), int(sys.argv[5])
AT = "/var/tmp/grubwait"
os.makedirs(AT, exist_ok=True)
start = debian.firmware("ovmf", AT)
os.makedirs("/mnt/g", exist_ok=True)
subprocess.run(["mount", "-t", "tmpfs", "none", "/mnt/g"], check=True)
shutil.copyfile(image, "/mnt/g/image")


def turn(program, base, cache, more=()):
    disk = os.path.dirname(base) + "/turn.qcow2"
    for f in (disk, f"{AT}/serial"):
        if os.path.exists(f):
            os.remove(f)
    debian.sh(img, "create", "-f", "qcow2", "-b", base, "-F", "qcow2", disk)
    args = [program, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-nodefaults", "-display", "none", "-uuid", debian.UUID, *start(), "-drive", f"file={disk},format=qcow2,if=none,id=disk0,cache={cache}", "-device", "virtio-blk-pci,drive=disk0"]
    args += ["-serial", f"unix:{AT}/serial,server=on,wait=off", *more]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        s = debian.Serial(f"{AT}/serial", began, f"{AT}/serial.txt")
        s.until("GNU GRUB", 60)
        time.sleep(0.05)
        find = lambda mark: next(t for t, l in s.lines if mark in l)
        return find("GNU GRUB") - find("BdsDxe: starting")
    finally:
        p.kill()
        p.wait()


ways = {
    "a disk of the node, without cache": (image, "none", ()),
    "a disk of the node, with cache": (image, "writeback", ()),
    "a disk in memory": ("/mnt/g/image", "writeback", ()),
}
got = collections.defaultdict(list)
for n in range(turns):
    for way, (base, cache, more) in ways.items():
        for who, program in (("ours", engine), ("theirs", qemu))[:: 1 if n % 2 == 0 else -1]:
            got[way, who].append(turn(program, base, cache, more))
    got["split controllers, a disk of the node, without cache", "theirs"].append(turn(qemu, image, "none", ("-machine", "kernel-irqchip=split")))
for (way, who), all in got.items():
    print(f"{who:7} {way}: median {statistics.median(all):.3f} of", " ".join(f"{t:.3f}" for t in sorted(all)), flush=True)

# What that one of theirs does meanwhile: its requests, and how long the firmware waited for each.
for way, (base, cache, more) in ways.items():
    log = f"{AT}/trace"
    if os.path.exists(log):
        os.remove(log)
    took = turn(qemu, base, cache, ("-trace", "enable=virtio_blk_handle_read", "-trace", "enable=virtio_blk_req_complete", "-msg", "timestamp=on", "-D", log))
    begins, ends = [], []
    with open(log) as f:
        for l in f:
            m = re.search(r"(\d+)[@:](\d+)\.(\d+)[: ]\s*(virtio_blk_\w+)", l) or re.search(r"()(\d+)\.(\d+)\D.*?(virtio_blk_\w+)", l)
            if not m:
                continue
            at = int(m[2]) + int(m[3].ljust(9, "0")[:9]) / 1e9
            (begins if "read" in m[4] else ends).append(at)
    n = min(len(begins), len(ends))
    if not n:
        with open(log) as f:
            print(way, "nothing was understood:", f.read(600))
        continue
    last = begins[-1]
    pairs = [(b, e) for b, e in zip(begins, ends) if b > last - took]
    each = [e - b for b, e in pairs]
    between = [pairs[i + 1][0] - pairs[i][1] for i in range(len(pairs) - 1)]
    print(f"{way}: {took:.3f} s; {len(pairs)} requests in the {took:.3f} s before the last; the disk took {sum(each):.3f} s, each {statistics.median(each) * 1e6:.0f} us; from the end of one to the next {sum(between):.3f} s, each {statistics.median(between) * 1e6:.0f} us")
    for name, of in (("the disk", each), ("until the next", between)):
        print("   ", name, "by powers of 2, us:", dict(sorted(collections.Counter(max(1, int(x * 1e6)).bit_length() for x in of).items())))
    print("    the longest until the next, ms, and at which moment:", [(round(x * 1e3, 1), round(pairs[i][1] - pairs[0][0], 3)) for x, i in sorted(((x, i) for i, x in enumerate(between)), reverse=True)[:8]], flush=True)
