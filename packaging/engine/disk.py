#!/usr/bin/env python3
"""A Linux of Debian 13 with a disk of our engine by VirtIO: it is mounted, written and read, also while the machine is stopped and taken to other processes, and with a drive that answers late, badly or never. Then it is
measured beside QEMU, by turns, with the same kernel and the same image.

    packaging/engine/disk.py PROGRAM [--turns N]      PROGRAM is `cargo build --release -p oxhive-engine-kvm --example start`

It runs as root in a container of Debian 13 that is thrown away (disk.sh), with KVM."""
import argparse, glob, json, os, re, signal, socket, statistics, subprocess, sys, tempfile, threading, time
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


def system(at, more=()):
    kernel, _ = small.system(at)
    root = f"{at}/r"
    names = modules(at, root, ["virtio_mmio", "virtio_pci", "virtio_blk", "ext4", *more])
    # Only for the ceilings: whoever wants it loads it.
    names = [n for n in names if n != "null_blk"]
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


def try_moves(program, given, at, format, times):
    """Only that: its guest writes and reads all the time, and it goes on in another process again and again."""
    print(f"== {format}, {times} times", flush=True)
    options = "force-legacy=off"
    name = image(at, format)
    m = ours(program, given, name, format, options, orders=f"{at}/o")
    m.until(b"= up\n")
    m.inside("mount /dev/vda /d")
    m.type("(n=0; while [ ! -e /stop ]; do n=$((n+1)); dd if=/dev/urandom of=/tmp/b bs=64k count=$((n%40+1)) 2>/dev/null; dd if=/tmp/b of=/d/f$((n%50)) bs=64k conv=fsync 2>/dev/null || echo =bad write $n=; echo 1 >/proc/sys/vm/drop_caches; "
           "cmp /tmp/b /d/f$((n%50)) || echo =bad read $n=; echo $n >/count; done; echo =over=) &")
    for n in range(times):
        # Each time at another moment of what it does.
        time.sleep(0.1 + n % 17 * 0.02)
        m = moved(program, m, at, name, format, options)
    m.type("touch /stop")
    heard = m.until(b"=over=\n")[1].decode(errors="replace")
    got = m.inside("cat /count; umount /d && echo out", 120)
    bad = re.findall(r"=bad \w+ \d+=", heard)
    check(f"after {times} processes every file was read as it was written", not bad, " ".join(bad))
    check("and it could be let go of", "out" in got, got)
    m.order("stop")
    m.p.kill()
    m.p.wait()
    sound(at, name, format)


def try_moved(program, given, at, times, cache):
    """The whole program goes on in another one again and again, and each one is killed as soon as it says that it was moved. The guest writes the same in a qcow2 and in a raw image, with no
    flush of its own: at the end they are compared, cluster by cluster, by another program."""
    from lent import Orders
    print(f"== the whole program, cache={cache}, {times} times", flush=True)
    size, cluster = 1 << 30, 64 << 10
    names = [(f"{at}/one.qcow2", "qcow2"), (f"{at}/two.raw", "raw")]
    for name, format in names:
        if os.path.exists(name):
            os.remove(name)
        sh("qemu-img", "create", "-q", "-f", format, name, str(size))
    more = ["-qmp", f"unix:{at}/qmp,server=on,wait=off"]
    for n, (name, format) in enumerate(names):
        more += ["-drive", f"file={name},format={format},if=none,id=d{n},cache={cache}", "-device", f"virtio-blk-pci,drive=d{n}"]
    # Only what every version of the program takes.
    machine = [program, "-nodefaults", "-no-user-config", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(CORES), "-m", f"{MEMORY}M", "-display", "none", "-serial", "stdio", "-kernel", given[0], "-initrd", given[1],
               "-append", LINE, *more]
    m = Machine(machine)
    m.until(b"= up\n")
    # Four at once, each in its quarter, that write whole clusters and pieces of them.
    m.type("w() { n=0; while [ ! -e /stop ]; do n=$((n+1)); if [ $((n%2)) = 0 ]; then b=65536 c=$((RANDOM%8+1)) p=$(($1*4096+RANDOM%4088)); else b=4096 c=$((RANDOM%16+1)) p=$(($1*65536+(RANDOM*2+RANDOM%2)%65520)); fi; "
           "dd if=/dev/urandom of=/tmp/w$1 bs=$b count=$c 2>/dev/null; for d in vda vdb; do dd if=/tmp/w$1 of=/dev/$d bs=$b seek=$p oflag=direct conv=notrunc 2>/dev/null || echo =bad write $d $b $p=; "
           "dd if=/dev/$d bs=$b skip=$p count=$c iflag=direct 2>/dev/null | cmp -s - /tmp/w$1 || echo =bad read $d $b $p=; done; done; echo $n >/count$1; }")
    m.type("(w 0 & w 1 & w 2 & w 3 & wait; echo =over=) &")
    for n in range(times):
        time.sleep(0.2 + n % 17 * 0.03)
        o = Orders(f"{at}/qmp")
        got = o.moved(f"{at}/kept")
        if got["status"] != "completed":
            check(f"the move {n + 1} ended", False, str(got) + m.said)
        m.p.kill()
        m.p.wait()
        for t in m.readers:
            t.join()
        os.remove(f"{at}/qmp")
        new = Machine([*machine, "-incoming", f"file:{at}/kept"])
        with new.bell:
            new.heard = m.heard + new.heard
        m, o = new, Orders(f"{at}/qmp")
        for _ in range(3000):
            if o.good("query-status")["status"] == "running":
                break
            time.sleep(0.01)
        else:
            check(f"it goes on after the move {n + 1}", False, m.said)
    m.type("touch /stop")
    heard = m.until(b"=over=\n")[1].decode(errors="replace")
    count = [int(n) for n in m.inside("cat /count?").split()]
    bad = re.findall(r"=bad \w+ vd[ab] \d+ \d+=", heard)
    check(f"moved {times} times while the guest wrote {sum(count)} times in each, and it read all as it was", not bad and min(count, default=0) > 0, " ".join(bad) + str(count))
    calm(m)
    o.good("quit")
    m.p.wait(60)
    print(sh("qemu-img", "check", "-f", "qcow2", names[0][0]).strip())
    sh("qemu-img", "convert", "-f", "qcow2", "-O", "raw", names[0][0], f"{at}/seen.raw")
    differ, written = [], 0
    with open(f"{at}/seen.raw", "rb") as a, open(names[1][0], "rb") as b:
        for n in range(size // cluster):
            one, other = a.read(cluster), b.read(cluster)
            written += any(other)
            if one != other:
                differ.append(n)
    check(f"the {written} clusters that were written are the same in both images", not differ and written, f"{len(differ)} differ: {differ[:50]}")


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


FIO = "fio --name=x --filename=/dev/vda --direct=1 --ioengine=io_uring --bs={bs} --rw={rw} --iodepth={depth} --numjobs={jobs} --group_reporting --runtime={seconds} --time_based --ramp_time=1 --output-format=json --norandommap --randrepeat=0 2>/dev/null"


def drives(program, engine, given, name, format, orders, cores=CORES, queues=None, nothing=False):
    file = f"file={name},format={format},if=none,id=d" + ("" if nothing else ",cache=none,aio=native")
    def qemu(machine, device, more=(), what="qemu-system-x86_64"):
        def start():
            return Machine([what, "-nodefaults", "-no-user-config", "-machine", machine, "-accel", "kvm", "-cpu", "host" if what != "qemu-system-x86_64" else "max,vmx=off,svm=off", "-smp", str(cores), "-m", f"{MEMORY}M", "-display", "none", "-serial", "stdio",
                            "-kernel", given[0], "-initrd", given[1], "-append", QUIET, *more, "-drive", file if what == "qemu-system-x86_64" else file.removesuffix(",aio=native"), "-device", device])
        return start
    thread = ("-object", "iothread,id=t")
    many = f",num-queues={queues}" if queues else ""
    whole = {}
    for one in engine:
        # NAME=PROGRAM,OPTIONS: the options are of the disk.
        called, _, path = one.rpartition("=") if "," not in one else one.partition("=")
        path, _, options = path.partition(",")
        whole[f"{called or 'ours'}, q35"] = qemu("q35", "virtio-blk-pci,drive=d" + many + (f",{options}" if options else ""), what=path)
    return whole | {
        "ours": lambda: ours(program, given, name, format, line=QUIET, orders=orders),
        "ours, 2 queues": lambda: ours(program, given, name, format, "num-queues=2", line=QUIET, orders=orders),
        # Without a thread of its own: with it, 32 at once did not end in any of three turns.
        "QEMU microvm": qemu("microvm", "virtio-blk-device,drive=d"),
        "QEMU q35, no thread": qemu("q35,vmport=off", "virtio-blk-pci,drive=d" + many),
        "QEMU q35": qemu("q35,vmport=off", "virtio-blk-pci,drive=d,iothread=t" + many, thread),
    }


def used(m):
    """Processor of all of it in ms, also of the threads that have ended, that `Machine.used` does not know."""
    with open(f"/proc/{m.p.pid}/stat") as f:
        have = f.read().rsplit(")", 1)[1].split()
    return (int(have[11]) + int(have[12])) * 1000 / os.sysconf("SC_CLK_TCK")


def counts(m):
    """What has been counted until now: by the guest its requests, their bytes and the interrupts of its disk, and by the kernel of the host the exits."""
    got = m.inside("cat /sys/block/vda/stat; grep virtio /proc/interrupts")
    disk = [int(n) for n in re.search(r"^\s*(\d+(?:[ \t]+\d+){10,})\s*$", got, re.M)[1].split()]
    lines = [re.match(r"(?:\s+\d+)+", l) for l in re.findall(r"^\s*\d+:(.*virtio.*)$", got, re.M)]
    c = {"requests": disk[0] + disk[4], "bytes": (disk[2] + disk[6]) * 512, "interrupts": sum(int(n) for l in lines if l for n in l[0].split())}
    for name, file in (("exits", "exits"), ("halts", "halt_exits")):
        try:
            # Of all the machines, and there is only one.
            with open(f"/sys/kernel/debug/kvm/{file}") as f:
                c[name] = int(f.read())
        except OSError:
            c[name] = 0
    return c


def fio(m, name, rw, bs, depth, seconds, jobs=1):
    """What fio says, or None if it did not end: then it is said where it is, by a shell that goes on."""
    m.type(f"({FIO.format(rw=rw, bs=bs, depth=depth, seconds=seconds, jobs=jobs)} >/tmp/fio; echo =fio=) &")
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


RUNS = [(rw, "4k", depth, 1) for depth in (1, 32) for rw in ("randread", "randwrite")] + [(rw, "1m", depth, 1) for depth in (1, 8) for rw in ("read", "write")]


def profile(kinds, runs):
    """Where the processor goes: by thread and by function, with what is asked of the kernel. It is not a measure, as looking at it costs."""
    for name, start in kinds.items():
        m = start()
        m.until(b"= up\n")
        pid = str(m.p.pid)
        for rw, bs, depth, jobs in runs:
            print(f"== {name}, {rw} of {bs}, {depth} at once by {jobs}", flush=True)
            for tool, line in (("perf", ["perf", "record", "-q", "-e", "cpu-clock", "-F", "1999", "-g", "-o", "/tmp/perf", "-p", pid]), ("strace", ["strace", "-f", "-q", "-o", "/tmp/calls", "-e", "trace=!ioctl,futex", "-p", pid])):
                looks = []
                late = threading.Timer(2, lambda: looks.append(subprocess.Popen(line, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)))
                late.start()
                threading.Timer(5, lambda: [p.send_signal(signal.SIGINT) for p in looks]).start()
                before = counts(m)
                x = fio(m, name, rw, bs, depth, 5, jobs)
                looks[0].wait(60)
                check(f"it ended while {tool} looked at it", x)
                n = {k: v - before[k] for k, v in counts(m).items()}
                if tool == "perf":
                    print(f"{x['iops']:.5g} per second while it was looked at; {n['exits'] / n['requests']:.3g} exits and {n['interrupts'] / n['requests']:.3g} interrupts for each")
                    seen = False
                    for more in (["--sort", "comm"], ["--sort", "comm,dso,symbol", "--percent-limit", "0.7"]):
                        got = subprocess.run(["perf", "report", "-i", "/tmp/perf", "--stdio", "--no-children", "-g", "none", *more], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout
                        seen |= "%" in got
                        print("\n".join(l for l in got.splitlines() if l.strip() and not l.startswith("#")), flush=True)
                else:
                    kinds_of, sizes = {}, {}
                    with open("/tmp/calls", errors="replace") as f:
                        for l in f:
                            if c := re.match(r"\d+\s+(\w+)\(", l):
                                kinds_of[c[1]] = kinds_of.get(c[1], 0) + 1
                                if (size := re.search(r"= (\d+)$", l)) and c[1].startswith(("p", "io_")):
                                    sizes[c[1], int(size[1])] = sizes.get((c[1], int(size[1])), 0) + 1
                    seen = bool(kinds_of)
                    print("calls in 3 s:", sorted(kinds_of.items(), key=lambda k: -k[1])[:14])
                    print("what they gave:", sorted(sizes.items(), key=lambda k: -k[1])[:14], flush=True)
                check(f"{tool} saw something", seen)
        m.end()


def alone(name, runs, seconds):
    """The same work on that drive by a program of this computer, with no machine: the best of the two ways in which it can be asked for."""
    got = {}
    for rw, bs, depth, jobs in runs:
        best = {}
        for engine in ("io_uring", "libaio"):
            x = FIO.format(rw=rw, bs=bs, depth=depth, seconds=seconds, jobs=jobs).replace("/dev/vda", name).replace("io_uring", engine)
            out = subprocess.run(x, shell=True, stdout=subprocess.PIPE, text=True).stdout
            try:
                x = json.loads(out[out.index("{"):])["jobs"][0]
            except ValueError:
                print(f"FAIL {engine} by itself: {out[:300]}")
                continue
            side = x["read" if rw.endswith("read") else "write"]
            if side["iops"] > best.get("per second", 0):
                # Its processor is in hundredths of one.
                best = {"per second": side["iops"], "ms of processor for each MiB": (x["usr_cpu"] + x["sys_cpu"]) * 10 / (side["bw_bytes"] / (1 << 20)), "us of delay": side["clat_ns"]["mean"] / 1000}
        got |= {f"{rw} of {bs}, {depth} at once by {jobs}: {k}": v for k, v in best.items()}
    return got


def copies(seconds=1):
    """How many MiB in a second one processor copies, in pieces of 1 MiB, among more memory than its caches have."""
    import ctypes, mmap
    size, piece = 256 << 20, 1 << 20
    a, b = mmap.mmap(-1, size), mmap.mmap(-1, size)
    for m in (a, b):
        for at in range(0, size, 4096):
            m[at] = 1
    here, there = (ctypes.addressof(ctypes.c_char.from_buffer(m)) for m in (a, b))
    n, began = 0, time.monotonic()
    while (took := time.monotonic() - began) < seconds:
        at = n * piece % size
        ctypes.memmove(there + at, here + at, piece)
        n += 1
    return n / took


def ceilings(given, name, kinds, turns, seconds, runs):
    """What the same work gives without the part that is ours, by turns with the whole."""
    by_itself, copied, nothing = {}, [], {}
    def between(turn):
        # Those of 64 KiB are for who measures the disks with no machine.
        for k, v in alone(name, runs + [(rw, "64k", depth, 1) for depth in (1, 32) for rw in ("randread", "randwrite")], seconds).items():
            by_itself.setdefault(k, []).append(v)
        copied.append(copies())
        # The same guest with a disk of its own that does nothing: nobody of this computer has a part in it.
        m = next(iter(kinds.values()))()
        m.until(b"= up\n")
        if "nullb0" in m.inside("insmod /m/null_blk.ko queue_mode=2 irqmode=0 bs=512 gb=1 2>&1; ls /dev/nullb0"):
            for rw, bs, depth, jobs in runs:
                m.type(f"({FIO.format(rw=rw, bs=bs, depth=depth, seconds=seconds, jobs=jobs).replace('/dev/vda', '/dev/nullb0')} >/tmp/fio; echo =fio=) &")
                m.until(b"=fio=\n", 60)
                got = m.inside("cat /tmp/fio")
                if "{" in got:
                    side = json.loads(got[got.index("{"):got.rindex("}") + 1])["jobs"][0]["read" if rw.endswith("read") else "write"]
                    nothing.setdefault(f"{rw} of {bs}, {depth} at once by {jobs}: per second", []).append(side["iops"])
        else:
            print("this kernel has no null_blk")
        m.end()
    measure(kinds, turns, seconds, runs, between)
    cell = lambda v: f"{statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g}, {len(v)} times)" if v else "none"
    print("| | the drive with no machine | a guest with a disk of its own that does nothing |")
    for k, v in by_itself.items():
        print("|", k, "|", cell(v), "|", cell(nothing.get(k)), "|")
    check("there is a ceiling of each", copied and by_itself and all(by_itself.values()), str(by_itself))
    print("| MiB copied in a second |", cell(copied), "| |")


def measure(kinds, turns, seconds, runs, between=lambda turn: None):
    failed = False
    all = {k: {} for k in kinds}
    for turn in range(turns):
        between(turn)
        for name in list(kinds) if turn % 2 == 0 else reversed(list(kinds)):
            m = kinds[name]()
            m.until(b"= up\n")
            for rw, bs, depth, jobs in runs:
                before = counts(m)
                peak, a = Peak(m), used(m)
                x = fio(m, name, rw, bs, depth, seconds, jobs)
                spent = used(m) - a
                most = peak.stop()
                if not x:
                    failed = True
                    break
                # What fio does not count, its first second, is counted here with what it cost.
                n = {k: v - before[k] for k, v in counts(m).items()}
                each = n["bytes"] / (1 << 20)
                got = {"us of delay": x["clat_ns"]["mean"] / 1000, "per second": x["iops"], "us of processor of the whole machine for each": spent * 1000 / n["requests"], "ms of processor for each MiB": spent / each,
                       "exits for each MiB": n["exits"] / each, "halts for each MiB": n["halts"] / each, "interrupts for each MiB": n["interrupts"] / each, "MiB of memory at the most": most}
                print(f"turn {turn}, {name}, {rw} of {bs}, {depth} at once by {jobs}:", ", ".join(f"{v:.5g} {k}" for k, v in got.items()), flush=True)
                for k, v in got.items():
                    all[name].setdefault(f"{rw} of {bs}, {depth} at once by {jobs}: {k}", []).append(v)
            # As a program that reads a file does it: by the memory of the guest's own system, that asks ahead for what comes next.
            for what, line in (("read back", "dd if=/dev/vda bs=1M count=200 2>/dev/null >/dev/null"), ("read back with its sha256sum", "dd if=/dev/vda bs=1M count=200 2>/dev/null | sha256sum")):
                for _ in range(3):
                    m.inside("echo 3 >/proc/sys/vm/drop_caches")
                    before, a, t = counts(m), used(m), time.monotonic()
                    m.inside(line)
                    t, a = time.monotonic() - t, used(m) - a
                    n = {k: v - before[k] for k, v in counts(m).items()}
                    if n["requests"]:
                        for k, v in {"ms": t * 1000, "ms of processor for each MiB": a / 200, "KiB of each request": n["bytes"] / n["requests"] / 1024, "exits for each MiB": n["exits"] * (1 << 20) / n["bytes"]}.items():
                            all[name].setdefault(f"200 MiB {what}: {k}", []).append(v)
            if m.orders:
                print(m.order("spent"), flush=True)
            time.sleep(3)
            all[name].setdefault("MiB of memory 3 s after", []).append(m.spends()["the same, private, KiB"] / 1024)
            a, t = used(m), time.monotonic()
            time.sleep(10)
            all[name].setdefault("thousandths of a processor at rest", []).append((used(m) - a) / (time.monotonic() - t))
            m.end()
    print("|", "", "|", " | ".join(kinds), "|")
    for f in max(all.values(), key=len):
        cell = lambda v: f"{statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g}, {len(v)} times)" if v else "none"
        print("|", f, "|", " | ".join(cell(all[k].get(f)) for k in kinds), "|")
    check("every measure ended", not failed)


def queues(make, turns):
    """What each queue of a disk costs, with few processors and with many: the same machine with one, and with one for each processor."""
    for cores in (2, 64):
        for name in make(cores, None):
            got = {}
            for turn in range(turns):
                for n in (1, cores) if turn % 2 == 0 else (cores, 1):
                    m = make(cores, n)[name]()
                    m.until(b"= up\n", 300)
                    seen = m.inside("ls /sys/block/vda/mq | wc -l").split()[-1]
                    check(f"{name}, {cores} processors: the guest has {n} queues", seen == str(n), seen)
                    m.inside("dd if=/dev/vda of=/dev/null bs=4k count=2000 iflag=direct 2>/dev/null; sync", 120)
                    time.sleep(3)
                    got.setdefault(n, []).append((m.spends()["the same, private, KiB"], len(os.listdir(f"/proc/{m.p.pid}/fd"))))
                    m.end()
            for n, all in got.items():
                memory = [a for a, _ in all]
                print(f"| {name}, {cores} processors, {n} queues | {statistics.median(memory)} KiB ({min(memory)} to {max(memory)}) | {all[0][1]} files |", flush=True)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--engine", action="append", default=[], help="the whole program, to measure its q35 too; or several, as NAME=PROGRAM")
    a.add_argument("--whole", help="the whole program: only that is tried, stopped and begun again while its guest writes")
    a.add_argument("--moves", type=int, help="only this: it goes on in so many other processes, one after another")
    a.add_argument("--turns", type=int, default=5)
    a.add_argument("--seconds", type=int, default=5)
    a.add_argument("--format", default="raw", help="of the image that is measured")
    a.add_argument("--kinds", help="only these machines, with ; between them")
    a.add_argument("--queues", action="store_true", help="only what each queue costs")
    a.add_argument("--measure", action="store_true", help="only that")
    a.add_argument("--first", action="store_true", help="only one row, to see that the measure itself works")
    a.add_argument("--ceilings", action="store_true", help="measure, and also what the same work gives without a machine and with a disk that does nothing")
    a.add_argument("--profile", action="store_true", help="only where the processor goes")
    a.add_argument("--small", action="store_true", help="measure only 4 KiB, asked by one and by as many as processors")
    a.add_argument("--cores", type=int, default=CORES, help="processors of the machines that are measured")
    a = a.parse_args()
    with tempfile.TemporaryDirectory(dir="/var/tmp") as at:
        given = system(at, ["null_blk"] if a.ceilings else [])
        with open("/proc/cpuinfo") as f:
            print(re.search(r"model name\s*: (.*)", f.read())[1], "|", sh("qemu-system-x86_64", "--version").splitlines()[0])
        if a.moves and a.whole:
            for cache in ("none", "writeback"):
                try_moved(a.whole, given, at, a.moves, cache)
            return
        if a.moves:
            for format in ("qcow2", "raw"):
                try_moves(a.program, given, at, format, a.moves)
            return
        if a.whole:
            return try_whole(a.whole, given, at)
        if not a.measure and not a.queues and not a.profile and not a.ceilings:
            for late in (0, 500):
                try_out(a.program, given, at, late)
        for format, options in [("raw", ""), ("raw", "force-legacy=off"), ("raw", "force-legacy=off,packed=on,num-queues=2"), ("qcow2", "force-legacy=off")] * (not a.measure and not a.queues and not a.profile and not a.ceilings):
            try_disk(a.program, given, at, format, options)
        name = image(at, "raw")
        # All of it written, so that no file system has holes to think of.
        sh("dd", "if=/dev/urandom", f"of={name}", "bs=1M", "count=1024", "oflag=direct", stderr=subprocess.DEVNULL)
        if a.format != "raw":
            sh("qemu-img", "convert", "-O", a.format, name, f"{at}/full.{a.format}")
            os.remove(name)
            name = f"{at}/full.{a.format}"
        wanted = lambda kinds: {k: v for k, v in kinds.items() if not a.kinds or k in a.kinds.split(";")}
        if a.queues:
            return queues(lambda cores, n: wanted(drives(a.program, a.engine, given, name, a.format, f"{at}/o", cores, n)), a.turns)
        if not os.path.exists("/sys/kernel/debug/kvm"):
            subprocess.run(["mount", "-t", "debugfs", "none", "/sys/kernel/debug"])
        check("the kernel says how many exits there are", os.path.exists("/sys/kernel/debug/kvm/exits"))
        runs = [(rw, "4k", depth, jobs) for jobs in sorted({1, a.cores}) for depth in (1, 32) for rw in ("randread", "randwrite")] if a.small else RUNS
        if a.profile:
            return profile(wanted(drives(a.program, a.engine, given, name, a.format, f"{at}/o", a.cores)), [("read", "1m", 8, 1), ("write", "1m", 8, 1), ("randread", "4k", 32, 1)][:1 if a.first else None])
        if a.ceilings:
            kinds = wanted(drives(a.program, a.engine, given, name, a.format, f"{at}/o", a.cores))
            kinds |= {f"{k}, a disk that does nothing": v for k, v in wanted(drives(a.program, a.engine, given, "null-co://", "raw", f"{at}/o", a.cores, nothing=True)).items()}
            return ceilings(given, name, kinds, a.turns, a.seconds, RUNS[:1] if a.first else RUNS)
        measure(wanted(drives(a.program, a.engine, given, name, a.format, f"{at}/o", a.cores)), a.turns, a.seconds, runs)


if __name__ == "__main__":
    main()
