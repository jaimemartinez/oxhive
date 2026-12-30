#!/usr/bin/env python3
"""Where the time goes when a guest reads its disk: the same Debian 13 in several programs, by turns, in one computer.

    packaging/engine/reads.py IMG IMAGE OUT TURNS NAME=PROGRAM[,WORD=WORD...]...      IMG is our `oxhive-img`; IMAGE, debian-13-nocloud-amd64.qcow2

The words after a program are options that only it has: `board=q35,sata=off` goes as ';' in place of ',' inside of a value.
With `cache=writeback` the file is in the memory of the node, so that what is measured is the program and not the drive.
Each start has a new qcow2 over the same image. The guest writes 200 MB, and reads them several times from the drive. `reads.txt` has, for each program, the median of each figure and all of them: how long it takes with the
sum of SHA-256 and without it, one reading at a time and 8 at once; how many requests the guest makes and of what size; and in the node, for each MB, the exits of the processors, how many times a thread of the program goes to sleep and is
woken, its calls to read, and its processor. Before that, the most memory it took. As root, with KVM and debugfs."""
import collections, glob, os, re, statistics, subprocess, sys, time
import debian

SIZE = 200_000_000
WAYS = {
    "sum of the file": "sha256sum /root/kept >/dev/null",
    "file, nothing done with it": "cat /root/kept >/dev/null",
    "file, 1 MiB each, without the memory of the guest": "dd if=/root/kept of=/dev/null bs=1M iflag=direct status=none",
    "file, 4 KiB each, without the memory of the guest, 20 MB": "dd if=/root/kept of=/dev/null bs=4k count=5000 iflag=direct status=none",
    "file, 8 at once": "for n in 0 1 2 3 4 5 6 7; do dd if=/root/kept of=/dev/null bs=1M skip=$((n*23)) count=23 iflag=direct status=none & done; wait",
}


def threads(pid):
    out = {}
    for t in glob.glob(f"/proc/{pid}/task/*/status"):
        try:
            with open(t) as f:
                out[t] = int(re.search(r"^voluntary_ctxt_switches:\s*(\d+)", f.read(), re.M)[1])
        except OSError:
            pass
    return out


def node(pid):
    """What the kernel of this computer counts of a program."""
    got = {}
    for n in ("exits", "io_exits", "mmio_exits", "halt_exits", "irq_injections"):
        try:
            with open(f"/sys/kernel/debug/kvm/{n}") as f:
                got[n] = int(f.read())
        except OSError:
            pass
    with open(f"/proc/{pid}/io") as f:
        got["calls to read"] = int(re.search(r"syscr: (\d+)", f.read())[1])
    got["ms of processor"] = debian.spent(pid) * 1000
    return got


def start(program, more, img, image, at, options, out):
    for n in ("disk.qcow2", "serial"):
        if os.path.exists(f"{at}/{n}"):
            os.remove(f"{at}/{n}")
    debian.sh(img, "create", "-f", "qcow2", "-b", image, "-F", "qcow2", f"{at}/disk.qcow2")
    board = more.get("board", "q35")
    args = [program, "-machine", board, "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", str(debian.MEMORY), "-nodefaults", "-display", "none", *options]
    if "bios" in more:
        args += ["-bios", more["bios"]]
    args += ["-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache={more.get('cache', 'none')}" + (f",aio={more['aio']}" if "aio" in more else ""), "-device", "virtio-blk-pci,drive=disk0", "-serial", f"unix:{at}/serial,server=on,wait=off"]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        serial = debian.Serial(f"{at}/serial", began, out)
        serial.until(debian.LOGIN, 120)
        serial.s.sendall(b"root\n")
        serial.until(debian.PROMPT, 60)
        serial.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'")
        got = {"login, s": time.monotonic() - began}
        most = debian.Most(p.pid)
        most.start()
        serial.ask(f"head -c {SIZE} /dev/urandom >/root/kept && sync", 300)
        for name, order in WAYS.items():
            for _ in range(3):
                before, slept, n = serial.ask("echo 3 >/proc/sys/vm/drop_caches; sleep 0.3; cat /sys/block/vda/stat"), threads(p.pid), node(p.pid)
                said = serial.ask(f"s=$(date +%s%N); {order}; e=$(date +%s%N); echo took $(((e-s)/1000)); cat /sys/block/vda/stat", 300)
                n = {k: v - n[k] for k, v in node(p.pid).items()}
                slept = sum(v - slept.get(t, 0) for t, v in threads(p.pid).items())
                was, now = (list(map(int, re.findall(r"^\s*(\d+(?:\s+\d+){10,})\s*$", t, re.M)[-1].split())) for t in (before, said))
                requests, mb = now[0] - was[0], (now[2] - was[2]) * 512 / 1e6
                figures = {"ms": int(re.search(r"took (\d+)", said)[1]) / 1000, "requests": requests, "KiB each": mb * 1e6 / 1024 / max(requests, 1), "times that a thread slept, for each MB": slept / mb}
                for k, v in (figures | {f"{k}, for each MB": v / mb for k, v in n.items()}).items():
                    got.setdefault((name, k), []).append(v)
        got["most memory, KiB"] = most.end()
        return got
    finally:
        p.kill()
        p.wait()


def main():
    img, image, out, turns, *programs = sys.argv[1:]
    img, image, out = map(os.path.abspath, (img, image, out))
    at = "/var/tmp/reads"
    os.makedirs(at, exist_ok=True)
    os.makedirs(out, exist_ok=True)
    options = debian.direct(img, image, at)[0]()
    all_of = {}
    for p in programs:
        name, rest = p.split("=", 1)
        program, *words = rest.split(",")
        all_of[name] = (os.path.abspath(program), {k: v.replace(";", ",") for k, v in (w.split("=", 1) for w in words)})
    got = {n: collections.defaultdict(list) for n in all_of}
    names = list(all_of)
    for turn in range(int(turns)):
        # Each turn another one goes first.
        for name in names[turn % len(names):] + names[: turn % len(names)]:
            for k, v in start(*all_of[name], img, image, at, options, f"{out}/{name}-{turn + 1}.txt").items():
                got[name][k] += v if isinstance(v, list) else [v]
            print(f"turn {turn + 1}, {name}: done", flush=True)
    with open(f"{out}/reads.txt", "w") as f:
        for what in got[names[0]]:
            f.write(f"{what if isinstance(what, str) else ': '.join(what)}\n")
            for name in names:
                v = sorted(got[name][what])
                f.write(f"    {name:22}{statistics.median(v):12.2f}   from {v[0]:.2f} to {v[-1]:.2f}\n")
    with open(f"{out}/reads.txt") as f:
        print(f.read())


if __name__ == "__main__":
    main()
