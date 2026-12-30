#!/usr/bin/env python3
"""A Linux of Debian 13 with a disk of our engine by VirtIO: it is mounted, written and read, also while the machine is stopped and taken to other processes, and with a drive that answers late, badly or never. Then it is
measured beside QEMU, by turns, with the same kernel and the same image.

    packaging/engine/disk.py PROGRAM [--turns N]      PROGRAM is `cargo build --release -p oxhive-engine-kvm --example start`

It runs as root in a container of Debian 13 that is thrown away (disk.sh), with KVM."""
import argparse, glob, json, os, re, socket, statistics, subprocess, sys, tempfile, threading, time
import small
from small import LINE, MEMORY, QUIET, Machine, check, sh

CORES = 2


def modules(at, root, wanted):
    """The modules of the kernel that those need, in their order."""
    version = os.path.basename(glob.glob(f"{at}/k/lib/modules/*")[0]) if glob.glob(f"{at}/k/lib/modules/*") else os.path.basename(glob.glob(f"{at}/k/usr/lib/modules/*")[0])
    base = next(b for b in (f"{at}/k", f"{at}/k/usr") if os.path.isdir(f"{b}/lib/modules/{version}"))
    sh("depmod", "-b", base, version)
    needs = {}
    with open(f"{base}/lib/modules/{version}/modules.dep") as f:
        for l in f:
            one, rest = l.split(":")
            needs[one] = rest.split()
    order = []
    def add(one):
        for n in needs[one]:
            add(n)
        if one not in order:
            order.append(one)
    for w in wanted:
        found = [n for n in needs if re.match(rf"{w}\.ko", os.path.basename(n).replace("-", "_"))]
        if found:
            add(found[0])
        else:
            print(f"{w} is not a module of this kernel")
    os.makedirs(f"{root}/m")
    names = []
    for one in order:
        name = os.path.basename(one).split(".ko")[0]
        to = f"{root}/m/{name}.ko"
        sh("cp", f"{base}/lib/modules/{version}/{one}", to + (".xz" if one.endswith(".xz") else ""))
        if one.endswith(".xz"):
            sh("xz", "-d", to + ".xz")
        names.append(name)
    return names


def system(at):
    kernel, _ = small.system(at)
    root = f"{at}/r"
    names = modules(at, root, ["virtio_mmio", "virtio_pci", "virtio_blk", "ext4"])
    print("modules:", *names)
    # fio with what it needs.
    for f in ["/usr/bin/fio"] + re.findall(r"(/\S+)", sh("ldd", "/usr/bin/fio")):
        os.makedirs(root + os.path.dirname(f), exist_ok=True)
        sh("cp", "-L", f, root + f)
    with open(f"{root}/init") as f:
        init = f.read()
    with open(f"{root}/init", "w") as f:
        f.write(init.replace('echo "= up"', "mkdir -p /tmp /d\nfor m in " + " ".join(names) + '; do insmod /m/$m.ko; done\necho "= up"'))
    subprocess.run(f"find . | cpio -o -H newc --quiet >{at}/disk", shell=True, cwd=root, check=True)
    return kernel, f"{at}/disk"


def image(at, format, size="1G"):
    raw = f"{at}/image.raw"
    if os.path.exists(raw):
        os.remove(raw)
    sh("truncate", "-s", size, raw)
    sh("mkfs.ext4", "-q", "-F", raw)
    if format == "raw":
        return raw
    sh("qemu-img", "convert", "-O", format, raw, f"{at}/image.{format}")
    return f"{at}/image.{format}"


def sound(at, name, format):
    """What another program finds in the image."""
    raw = name
    if format != "raw":
        raw = f"{at}/seen.raw"
        print(sh("qemu-img", "check", "-f", format, name).strip())
        sh("qemu-img", "convert", "-f", format, "-O", "raw", name, raw)
    p = subprocess.run(["e2fsck", "-fn", raw], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check("e2fsck finds it sound", p.returncode == 0, p.stdout)
    return raw


def ours(program, given, name, format, options="", line=LINE, orders=None, cores=CORES):
    a = [program, given[0], "--disk", given[1], "--line", line, "--memory", str(MEMORY), "--cpus", str(cores), "--drive", name, "--format", format]
    return Machine(a + (["--with", options] if options else []) + (["--orders", orders] if orders else []), orders)


def moved(program, m, at, name, format, options):
    m.order("stop")
    m.order(f"save {at}/kept")
    m.p.kill()
    m.p.wait()
    for r in m.readers:
        r.join()
    a = [program, "--from", f"{at}/kept", "--orders", f"{at}/o", "--drive", name, "--format", format] + (["--with", options] if options else [])
    new = Machine(a, f"{at}/o")
    new.heard = m.heard + new.heard
    return new


def calm(m):
    # From when it saw the disk on: what it says before is of its processor and its board.
    got = m.inside("dmesg | sed '1,/\\[vda\\]/d' | grep -iE 'error|virtio|hung|stall|lockup|BUG|WARNING|corrupt|abort' | tail -20")
    check("the kernel complains of nothing", not re.search(r"I/O error|hung|stall|lockup|BUG|WARNING|corrupt|abort", got), got)


def try_disk(program, given, at, format, options):
    print(f"== {format} {options or 'as it comes'}", flush=True)
    name = image(at, format)
    m = ours(program, given, name, format, options, orders=f"{at}/o")
    _, log = m.until(b"= up\n")
    got = m.inside("cat /sys/block/vda/size /sys/block/vda/device/features /sys/block/vda/queue/write_cache; grep virtio /proc/interrupts; dmesg | grep -i 'virtio\\|vda'")
    print(got)
    check("Linux sees the disk", got.split()[0] == str((1 << 30) // 512), log.decode(errors="replace")[-3000:] + got + m.said)
    got = m.inside("mount /dev/vda /d && dd if=/dev/urandom of=/tmp/a bs=1M count=64 2>/dev/null; cp /tmp/a /d/a; sync; umount /d; echo 3 >/proc/sys/vm/drop_caches; mount /dev/vda /d; md5sum </tmp/a; md5sum </d/a", 120)
    sums = re.findall(r"\b[0-9a-f]{32}\b", got)
    check("64 MiB written, and read back after mounting it again", len(sums) == 2 and sums[0] == sums[1], got + m.said)
    # Written and read without end, while the machine is stopped and goes from one process to another.
    m.type("(n=0; while [ ! -e /stop ]; do n=$((n+1)); dd if=/dev/urandom of=/tmp/b bs=64k count=$((n%40+1)) 2>/dev/null; dd if=/tmp/b of=/d/f$((n%50)) bs=64k conv=fsync 2>/dev/null || echo =bad write $n=; echo 1 >/proc/sys/vm/drop_caches; "
           "cmp /tmp/b /d/f$((n%50)) || echo =bad read $n=; echo $n >/count; done; echo =over=) &")
    for _ in range(100):
        time.sleep(0.05)
        m.order("stop")
        m.order("go")
    # The kernel may write between.
    count = lambda text: int((re.findall(r"^(\d+)\r?$", text, re.M) or ["0"])[-1])
    before = count(m.inside("cat /count"))
    for _ in range(10):
        time.sleep(0.3)
        m = moved(program, m, at, name, format, options)
    time.sleep(1)
    got = m.inside("cat /count")
    after = count(got)
    check(f"it went on in 10 processes: {before} files before and {after} after", after > before, got)
    m.type("touch /stop")
    bad = m.until(b"=over=\n")[1].decode(errors="replace")
    check("every one was read as it was written", "=bad" not in bad and "=bad" not in got and "differ" not in bad + got, got + bad)
    # Late: the processors go on meanwhile.
    m.order("late 3000")
    m.type("(dd if=/dev/vda of=/dev/null bs=4k count=1 skip=100000 iflag=direct 2>/dev/null; echo =late $?=) &")
    t = time.monotonic()
    for _ in range(20):
        m.inside("echo; cat /proc/interrupts >/dev/null")
    quick = time.monotonic() - t
    m.until(b"=late 0=\n")
    took = time.monotonic() - t
    check(f"with a drive 3 s late the shell answered 20 times in {quick * 1000:.0f} ms, and the read ended well after {took:.1f} s", quick < 2 and took > 2.5)
    # Never: it is stopped and goes on in another process, where the drive works, and the read ends.
    m.order("never")
    m.type("(dd if=/dev/vda of=/dev/null bs=4k count=1 skip=100008 iflag=direct 2>/dev/null; echo =never $?=) &")
    t = time.monotonic()
    for _ in range(20):
        m.inside("echo; cat /proc/interrupts >/dev/null")
    check("with a drive that never answers the shell does", time.monotonic() - t < 2)
    said = m.order("stop")
    check("and it is said as it stops", "1 under way" in said, said)
    m.order("go")
    m = moved(program, m, at, name, format, options)
    m.until(b"=never 0=\n")
    check("in another process with a drive that answers, the read ends", True)
    calm(m)
    m.order("bad")
    got = m.inside("dd if=/dev/vda of=/dev/null bs=4k count=1 skip=100016 iflag=direct 2>&1")
    check("a bad drive is an error of input and output in the guest", "Input/output error" in got or "I/O error" in got, got)
    m.order("well")
    got = m.inside("dd if=/dev/vda of=/dev/null bs=4k count=1 skip=100016 iflag=direct 2>&1 && echo fine; fstrim -v /d; md5sum </d/a; umount /d && echo out", 120)
    check("and after it the disk goes on, and gives room back", "fine" in got and "out" in got and sums[0] in got, got + m.said)
    print(got, m.order("spent"), m.said)
    m.type("reboot -f")
    m.p.wait(30)
    raw = sound(at, name, format)
    sh("debugfs", "-R", f"dump /a {at}/a", raw, stderr=subprocess.DEVNULL)
    check("the file is in the image for others too", sh("md5sum", f"{at}/a").split()[0] == sums[0])


def try_out(program, given, at, late):
    """The disk is taken out while the guest reads and writes in it: nobody else notices."""
    name = image(at, "raw")
    m = ours(program, given, name, "raw", "force-legacy=off", orders=f"{at}/o")
    m.until(b"= up\n")
    m.inside("true")
    if late:
        m.order(f"late {late}")
    for skip in range(4):
        m.type(f"dd if=/dev/zero of=/dev/vda bs=64k seek={skip * 1000} oflag=direct 2>/dev/null &")
        m.type(f"dd if=/dev/vda of=/dev/null bs=4k skip={skip * 9000} iflag=direct 2>/dev/null &")
    m.inside("sleep 1")
    said = m.order("out")
    t = time.monotonic()
    for _ in range(20):
        m.inside("echo; cat /proc/interrupts >/dev/null")
    quick = time.monotonic() - t
    time.sleep(1)
    m.inside("echo")
    m.order("stop")
    m.order("go")
    m.inside("echo")
    check(f"taken out with {said}, drive {late} ms late: the shell answered 20 times in {quick * 1000:.0f} ms, and after it", quick < 2 and m.p.poll() is None, m.said)
    m.end()


def try_whole(program, given, at):
    """The whole program: it stops and goes on, and begins again, while its guest writes."""
    name, door = image(at, "raw"), f"{at}/qmp"
    if os.path.exists(door):
        os.remove(door)
    m = Machine([program, "-nodefaults", "-no-user-config", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(CORES), "-m", f"{MEMORY}M", "-display", "none", "-serial", "stdio", "-kernel", given[0], "-initrd", given[1],
                 "-append", QUIET, "-drive", f"file={name},format=raw,if=none,id=d,cache=none,aio=native", "-device", "virtio-blk-pci,drive=d", "-qmp", f"unix:{door},server=on,wait=off"])
    m.until(b"= up\n")
    s = socket.socket(socket.AF_UNIX)
    s.connect(door)
    s = s.makefile("rw")
    def order(what):
        s.write(json.dumps({"execute": what}) + "\n")
        s.flush()
        while "return" not in (got := json.loads(s.readline())):
            check(f"{what} is taken", "error" not in got, str(got))
    s.readline()
    order("qmp_capabilities")
    m.inside("mount /dev/vda /d")
    writes = ("(n=0; while [ ! -e /stop ]; do n=$((n+1)); dd if=/dev/urandom of=/tmp/b bs=64k count=$((n%40+1)) 2>/dev/null; dd if=/tmp/b of=/d/f$((n%50)) bs=64k conv=fsync 2>/dev/null || echo =bad write $n=; md5sum </tmp/b >/d/s$((n%50)); sync; "
              "echo 1 >/proc/sys/vm/drop_caches; cmp /tmp/b /d/f$((n%50)) || echo =bad read $n=; done; echo =over=) &")
    m.type(writes)
    for _ in range(200):
        time.sleep(0.02)
        order("stop")
        order("cont")
    m.type("touch /stop")
    bad = m.until(b"=over=\n")[1].decode(errors="replace")
    check("stopped 200 times, every file was read as it was written", "=bad" not in bad and "differ" not in bad, bad)
    calm(m)
    for turn in range(10):
        m.inside(f"dd if=/dev/urandom of=/d/kept bs=64k count=20 2>/dev/null; md5sum </d/kept >/d/sum; sync; rm -f /stop")
        m.type(writes)
        time.sleep(0.3 + turn / 20)
        order("system_reset")
        m.until(b"= up\n")
        got = m.inside("mount /dev/vda /d && md5sum </d/kept | cmp - /d/sum && echo =the same=")
        check(f"begun again {turn + 1} times while it wrote: it is mounted, and what was safe is there", re.search(r"^=the same=$", got, re.M), got)
    m.inside("umount /d")
    m.end()
    sound(at, name, "raw")


FIO = "fio --name=x --filename=/dev/vda --direct=1 --ioengine=io_uring --bs={bs} --rw={rw} --iodepth={depth} --numjobs=1 --runtime={seconds} --time_based --ramp_time=1 --output-format=json --norandommap --randrepeat=0 2>/dev/null"


def drives(program, engine, given, name, format, orders):
    file = f"file={name},format={format},if=none,id=d,cache=none,aio=native"
    def qemu(machine, device, more=(), what="qemu-system-x86_64"):
        def start():
            return Machine([what, "-nodefaults", "-no-user-config", "-machine", machine, "-accel", "kvm", "-cpu", "host" if what != "qemu-system-x86_64" else "max,vmx=off,svm=off", "-smp", str(CORES), "-m", f"{MEMORY}M", "-display", "none", "-serial", "stdio",
                            "-kernel", given[0], "-initrd", given[1], "-append", QUIET, *more, "-drive", file if what == "qemu-system-x86_64" else file.removesuffix(",aio=native"), "-device", device])
        return start
    thread = ("-object", "iothread,id=t")
    whole = {}
    for one in engine:
        called, _, path = one.rpartition("=")
        whole[f"{called or 'ours'}, q35"] = qemu("q35", "virtio-blk-pci,drive=d", what=path)
    return whole | {
        "ours": lambda: ours(program, given, name, format, line=QUIET, orders=orders),
        "ours, 2 queues": lambda: ours(program, given, name, format, "num-queues=2", line=QUIET, orders=orders),
        # Without a thread of its own: with it, 32 at once did not end in any of three turns.
        "QEMU microvm": qemu("microvm", "virtio-blk-device,drive=d"),
        "QEMU q35": qemu("q35,vmport=off", "virtio-blk-pci,drive=d,iothread=t", thread),
    }


def used(m):
    """Processor of all of it in ms, also of the threads that have ended, that `Machine.used` does not know."""
    with open(f"/proc/{m.p.pid}/stat") as f:
        have = f.read().rsplit(")", 1)[1].split()
    return (int(have[11]) + int(have[12])) * 1000 / os.sysconf("SC_CLK_TCK")


def fio(m, name, rw, bs, depth, seconds):
    """What fio says, or None if it did not end: then it is said where it is, by a shell that goes on."""
    m.type(f"({FIO.format(rw=rw, bs=bs, depth=depth, seconds=seconds)} >/tmp/fio; echo =fio=) &")
    try:
        m.until(b"=fio=\n", 60)
        got = m.inside("cat /tmp/fio")
        return json.loads(got[got.index("{"):got.rindex("}") + 1])["jobs"][0]["read" if rw.endswith("read") else "write"]
    except (SystemExit, ValueError) as e:
        print(f"FAIL in {name}, {rw} of {bs}, {depth} at once: {e}", flush=True)
    try:
        print(m.inside("cat /tmp/fio; ls -l /dev/vda; cat /proc/interrupts; for p in $(pidof fio); do cat /proc/$p/stack; done; dmesg | tail -30", 20), flush=True)
    except SystemExit as e:
        print("its shell does not answer either", e, flush=True)
    return None


class Peak:
    """The most memory that a machine has without that of its guest, looked at twice each second."""
    def __init__(self, m):
        self.m, self.most, self.end = m, 0, threading.Event()
        self.thread = threading.Thread(target=self.look, daemon=True)
        self.thread.start()

    def look(self):
        while not self.end.wait(0.5):
            self.most = max(self.most, self.m.spends()["the same, private, KiB"])

    def stop(self):
        self.end.set()
        self.thread.join()
        return self.most / 1024


RUNS = [(rw, "4k", depth) for depth in (1, 32) for rw in ("randread", "randwrite")] + [(rw, "1m", depth) for depth in (1, 8) for rw in ("read", "write")]


def measure(kinds, turns, seconds):
    failed = False
    all = {k: {} for k in kinds}
    for turn in range(turns):
        for name in list(kinds) if turn % 2 == 0 else reversed(list(kinds)):
            m = kinds[name]()
            m.until(b"= up\n")
            for rw, bs, depth in RUNS:
                peak, a, t = Peak(m), used(m), time.monotonic()
                x = fio(m, name, rw, bs, depth, seconds)
                spent, t = used(m) - a, time.monotonic() - t
                most = peak.stop()
                if not x:
                    failed = True
                    break
                # The first second is not counted by fio, and is of the same kind.
                got = {"us of delay": x["clat_ns"]["mean"] / 1000, "per second": x["iops"], "us of processor of the whole machine for each": spent * 1000 / (x["iops"] * t), "MiB of memory at the most": most}
                print(f"turn {turn}, {name}, {rw} of {bs}, {depth} at once:", ", ".join(f"{v:.5g} {k}" for k, v in got.items()), flush=True)
                for k, v in got.items():
                    all[name].setdefault(f"{rw} of {bs}, {depth} at once: {k}", []).append(v)
            if m.orders:
                print(m.order("spent"), flush=True)
            time.sleep(3)
            all[name].setdefault("MiB of memory 3 s after", []).append(m.spends()["the same, private, KiB"] / 1024)
            m.end()
    print("|", "", "|", " | ".join(kinds), "|")
    for f in max(all.values(), key=len):
        cell = lambda v: f"{statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g}, {len(v)} times)" if v else "none"
        print("|", f, "|", " | ".join(cell(all[k].get(f)) for k in kinds), "|")
    check("every measure ended", not failed)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--engine", action="append", default=[], help="the whole program, to measure its q35 too; or several, as NAME=PROGRAM")
    a.add_argument("--whole", help="the whole program: only that is tried, stopped and begun again while its guest writes")
    a.add_argument("--turns", type=int, default=5)
    a.add_argument("--seconds", type=int, default=5)
    a.add_argument("--format", default="raw", help="of the image that is measured")
    a.add_argument("--kinds", help="only these machines, with ; between them")
    a.add_argument("--measure", action="store_true", help="only that")
    a = a.parse_args()
    with tempfile.TemporaryDirectory(dir="/var/tmp") as at:
        given = system(at)
        with open("/proc/cpuinfo") as f:
            print(re.search(r"model name\s*: (.*)", f.read())[1], "|", sh("qemu-system-x86_64", "--version").splitlines()[0])
        if a.whole:
            return try_whole(a.whole, given, at)
        if not a.measure:
            for late in (0, 500):
                try_out(a.program, given, at, late)
        for format, options in [("raw", ""), ("raw", "force-legacy=off"), ("raw", "force-legacy=off,packed=on,num-queues=2"), ("qcow2", "force-legacy=off")] * (not a.measure):
            try_disk(a.program, given, at, format, options)
        name = image(at, "raw")
        # All of it written, so that no file system has holes to think of.
        sh("dd", "if=/dev/urandom", f"of={name}", "bs=1M", "count=1024", "oflag=direct", stderr=subprocess.DEVNULL)
        if a.format != "raw":
            sh("qemu-img", "convert", "-O", a.format, name, f"{at}/full.{a.format}")
            os.remove(name)
            name = f"{at}/full.{a.format}"
        kinds = drives(a.program, a.engine, given, name, a.format, f"{at}/o")
        measure({k: v for k, v in kinds.items() if not a.kinds or k in a.kinds.split(";")}, a.turns, a.seconds)


main()
