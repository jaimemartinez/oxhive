#!/usr/bin/env python3
"""The smallest machine of our engine: a Linux of Debian 13 with a shell at its serial port, and nothing else. It is tried, stopped, taken to another process, and measured beside QEMU with the same kernel.

    packaging/engine/small.py PROGRAM [--turns N]      PROGRAM is `cargo build --release -p oxhive-engine-kvm --example start`

It runs as root in a container of Debian 13 that is thrown away (small.sh), with KVM. It ends badly if something does not do what it should; the figures decide nothing, they are only said."""
import argparse, glob, os, re, socket, statistics, subprocess, sys, tempfile, threading, time

LINE = "console=ttyS0 reboot=t panic=1"
QUIET = LINE + " quiet loglevel=0"
MEMORY, CORES = 1024, 2
INIT = """#!/bin/busybox sh
/bin/busybox mkdir -p /proc /sys /dev
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
stty -echo -onlcr
echo "= up"
while read -r line; do eval "$line"; done
"""


def sh(*a, **more):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **more).stdout


def system(at):
    """A kernel of Debian and a first disk with a shell."""
    sh("dpkg-deb", "-x", glob.glob("/kernels/*.deb")[0], f"{at}/k")
    with open(glob.glob(f"{at}/k/boot/config-*")[0]) as f:
        print("of the kernel:", *re.findall(r"^CONFIG_(?:X86_MPPARSE|SERIAL_8250_CONSOLE|KVM_GUEST|KERNEL_[A-Z0-9]+|HZ|PVH)=\S+", f.read(), re.M))
    root = f"{at}/r"
    os.makedirs(f"{root}/bin"), os.makedirs(f"{root}/dev")
    sh("cp", "/bin/busybox", f"{root}/bin/busybox")
    sh("mknod", f"{root}/dev/console", "c", "5", "1")
    with open(f"{root}/init", "w") as f:
        f.write(INIT)
    os.chmod(f"{root}/init", 0o755)
    subprocess.run(f"find . | cpio -o -H newc --quiet >{at}/disk", shell=True, cwd=root, check=True)
    return glob.glob(f"{at}/k/boot/vmlinuz-*")[0], f"{at}/disk"


class Machine:
    def __init__(self, args, orders=None):
        self.began = time.monotonic_ns()
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.heard, self.said, self.bell = b"", "", threading.Condition()
        self.ended = False
        self.readers = [threading.Thread(target=t, daemon=True) for t in (self.listen, self.errors)]
        for t in self.readers:
            t.start()
        self.orders = None
        if orders:
            self.orders = socket.socket(socket.AF_UNIX)
            for _ in range(5000):
                try:
                    self.orders.connect(orders)
                    break
                except OSError:
                    time.sleep(0.002)
            else:
                sys.exit(f"it does not listen: {self.said}")
            self.orders = self.orders.makefile("rw")

    def listen(self):
        while got := os.read(self.p.stdout.fileno(), 65536):
            with self.bell:
                self.heard += got
                self.bell.notify_all()
        with self.bell:
            self.ended = True
            self.bell.notify_all()

    def errors(self):
        for l in self.p.stderr:
            self.said += l.decode(errors="replace")

    def until(self, what, limit=60):
        """Waits for that text, takes it out with all before it, and says how many ms after the beginning it was there."""
        with self.bell:
            if not self.bell.wait_for(lambda: what in self.heard or self.ended, limit) or what not in self.heard:
                sys.exit(f"{what!r} was not heard. It said: {self.heard[-6000:].decode(errors='replace')}\n{self.said}")
            at = (time.monotonic_ns() - self.began) / 1e6
            before, self.heard = self.heard.split(what, 1)
            return at, before

    def type(self, line):
        self.p.stdin.write(line.encode() + b"\n")
        self.p.stdin.flush()

    def inside(self, line, limit=60):
        self.type(f"{line}; echo =end=")
        return self.until(b"=end=\n", limit)[1].decode(errors="replace").replace("\r", "")

    def order(self, line):
        self.orders.write(line + "\n")
        self.orders.flush()
        got = self.orders.readline()
        if not got.startswith("ok"):
            sys.exit(f"{line}: {got} {self.said}")
        return got[3:].strip()

    def at(self, what):
        """When it said that, in ms from the beginning."""
        return (int(re.search(rf"\[(\d+)\] {what}", self.said)[1]) - self.began) / 1e6

    def spends(self, memory=MEMORY):
        ours, guests, mine = {"Pss": 0, "Private": 0}, 0, True
        with open(f"/proc/{self.p.pid}/smaps") as f:
            for l in f:
                if head := re.match(r"([0-9a-f]+)-([0-9a-f]+) ", l):
                    mine = int(head[2], 16) - int(head[1], 16) != memory << 20
                    guests += not mine
                elif mine and (m := re.match(r"(Pss|Private)(?:_Clean|_Dirty)?: +(\d+) kB", l)) and not l.startswith("Pss_"):
                    ours[m[1]] += int(m[2])
        if guests != 1:
            sys.exit(f"the memory of the guest was found {guests} times")
        with open(f"/proc/{self.p.pid}/status") as f:
            tables = int(re.search(r"VmPTE:\s+(\d+)", f.read())[1])
        return {"memory without the guest's, PSS, KiB": ours["Pss"], "the same, private, KiB": ours["Private"], "tables of pages, KiB": tables, "threads": len(os.listdir(f"/proc/{self.p.pid}/task"))}

    def where(self, memory=MEMORY):
        """What is its own, by what it is: written, and only read, in KiB."""
        out, name = {}, None
        with open(f"/proc/{self.p.pid}/smaps") as f:
            for l in f:
                if head := re.match(r"([0-9a-f]+)-([0-9a-f]+) (\S+) \S+ \S+ \S+ *(.*)", l):
                    name = (os.path.basename(head[4]) or "without a name") + " " + head[3] if int(head[2], 16) - int(head[1], 16) != memory << 20 else None
                elif name and (m := re.match(r"Private_(Clean|Dirty): +(\d+) kB", l)):
                    out.setdefault(name, [0, 0])[m[1] == "Clean"] += int(m[2])
        most = sorted(out.items(), key=lambda o: -sum(o[1]))[:12]
        return "; ".join(f"{n}: {a}+{b}" for n, (a, b) in most)

    def used(self):
        """Processor of all of it, in ms."""
        total = 0
        for t in os.listdir(f"/proc/{self.p.pid}/task"):
            with open(f"/proc/{self.p.pid}/task/{t}/schedstat") as f:
                total += int(f.read().split()[0])
        return total / 1e6

    def end(self):
        self.p.kill()
        self.p.wait()
        for t in self.readers:
            t.join()


def ours(program, given, line=QUIET, cores=CORES, orders=None, memory=MEMORY):
    return Machine([program, given[0], "--disk", given[1], "--line", line, "--memory", str(memory), "--cpus", str(cores)] + (["--orders", orders] if orders else []), orders)


def qemu(machine):
    def start(given):
        return Machine(["qemu-system-x86_64", "-nodefaults", "-no-user-config", "-machine", machine, "-accel", "kvm", "-cpu", "max,vmx=off,svm=off", "-smp", str(CORES), "-m", f"{MEMORY}M", "-display", "none", "-serial", "stdio",
                        "-kernel", given[0], "-initrd", given[1], "-append", QUIET])
    return start


def check(what, good, why=""):
    print(f"{'ok' if good else 'FAIL'} {what}", flush=True)
    if not good:
        sys.exit(str(why))


def try_shell(program, given, cores):
    m = ours(program, given, LINE, cores)
    ms, log = m.until(b"= up\n")
    if cores == 1:
        print(log.decode(errors="replace").replace("\r", ""))
    print(f"with {cores} processors, up in {ms:.0f} ms")
    said = m.inside("echo $((6*7))")
    check("a shell answers", said.strip() == "42", repr(said))
    got = m.inside("nproc; cat /proc/interrupts; cat /sys/devices/system/clocksource/clocksource0/current_clocksource; head -5 /proc/meminfo; cat /proc/iomem /proc/ioports")
    if cores == CORES:
        print(got)
    check(f"it has its {cores} processors", got.split()[0] == str(cores), got)
    m.type("reboot -f")
    check("it ends when its guest starts again", m.p.wait(30) == 0, m.said)
    print(m.said)


# Counts without stopping, and says it if its own count jumps, or if the time goes back or jumps forward more than a second.
COUNT = "n=0; b=$(cut -d. -f1 /proc/uptime); while :; do n=$((n+1)); u=$(cut -d. -f1 /proc/uptime); d=$((u-b)); [ $d -lt 0 -o $d -gt 1 ] && echo =jump $b $u=; b=$u; echo =$n=; done"


def follow(m, count, after=0):
    """Reads that many numbers and sees that none is missing nor twice."""
    n = after
    for _ in range(count):
        before = m.until(b"=\n")[1]
        n += 1
        text = before.decode(errors="replace")
        if text.replace("\r", "") != f"={n}":
            check("every number once", False, f"after {n - 1} came {text!r}")
    return n


def try_stops(program, given, at):
    m = ours(program, given, orders=f"{at}/o")
    m.until(b"= up\n")
    m.type(f"({COUNT}) &")
    n = 0
    for round in range(200):
        n = follow(m, 5, n)
        m.order("stop")
        if round % 50 == 0:
            time.sleep(3)
        m.order("go")
    check(f"stopped 200 times, and {n} numbers in their order", True)
    # From one process to another, over and over.
    taken, back = [], []
    for round in range(10):
        n = follow(m, 20, n)
        t = [time.monotonic()]
        m.order("stop")
        m.order(f"save {at}/kept")
        t.append(time.monotonic())
        # What it had said before it stopped is still to be read.
        m.p.kill()
        m.p.wait()
        for r in m.readers:
            r.join()
        rest = m.heard
        if round == 0:
            time.sleep(3)
        t.append(time.monotonic())
        m = Machine([program, "--from", f"{at}/kept", "--orders", f"{at}/o"], f"{at}/o")
        m.heard = rest + m.heard
        n = follow(m, 20, n)
        t.append(time.monotonic())
        taken.append((t[1] - t[0]) * 1000)
        back.append((t[3] - t[2]) * 1000)
    check(f"in 11 processes, one after another, and {n} numbers in their order", True)
    print(f"stopped and written: {statistics.median(taken):.0f} ms; read and going on: {statistics.median(back):.0f} ms; the file: {os.path.getsize(f'{at}/kept') >> 20} MiB")
    m.type("kill $!")
    time.sleep(0.5)
    with m.bell:
        m.heard = b""
    got = m.inside("dmesg | tail -15; cat /proc/interrupts; cat /sys/devices/system/clocksource/clocksource0/current_clocksource")
    print(got)
    check("the kernel complains of nothing", not re.search(r"unstable|stall|lockup|BUG|WARNING|backwards", got), "see above")
    print(m.said)
    m.end()


def try_big(program, given, at, cores, memory):
    """Many processors, and memory over 4 GiB, also after going to another process."""
    m = ours(program, given, LINE, cores, f"{at}/o", memory)
    try:
        ms, log = m.until(b"= up\n", 180)
    except SystemExit:
        m.end()
        if "does not take its state (0x7)" not in m.said:
            raise
        # Some nodes that are themselves machines do not run so many processors: seen in a Xeon 6975P, with QEMU 13 times of 14. If QEMU gets there, it is ours that fails.
        its = Machine(["qemu-system-x86_64", "-nodefaults", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(cores), "-m", f"{memory}M", "-display", "none", "-serial", "stdio", "-kernel", given[0], "-initrd", given[1], "-append", LINE])
        try:
            its.until(b"= up\n", 60)
        except SystemExit:
            print(f"NOT PROVED HERE: this node does not run {cores} processors, neither ours nor QEMU's")
            return
        finally:
            its.end()
        raise
    print(f"with {cores} processors and {memory} MiB, up in {ms:.0f} ms")
    ask = "nproc; sed -n 's/^MemTotal: *//p' /proc/meminfo; dmesg | grep -iE 'warn|bug|fail|stall|disabl' | tail -20"
    # What it writes at the end of its memory has to be there in the other one.
    m.inside("mount -t tmpfs -o size=90% t /mnt 2>/dev/null || { mkdir -p /mnt; mount -t tmpfs -o size=90% t /mnt; }")
    m.inside("dd if=/dev/urandom of=/mnt/a bs=1M count=300 2>/dev/null")
    before, sum = m.inside(ask), m.inside("md5sum /mnt/a")
    print(before)
    check(f"it has its {cores} processors and its memory", before.split()[0] == str(cores) and int(before.split()[1]) > memory * 1024 * 0.8, before)
    m.order("stop")
    began = time.monotonic()
    m.order(f"save {at}/kept")
    m.p.kill()
    m.p.wait()
    m = Machine([program, "--from", f"{at}/kept", "--orders", f"{at}/o"], f"{at}/o")
    after = m.inside("md5sum /mnt/a; nproc")
    check("in another process it has all of it", after.split() == [*sum.split(), str(cores)], f"{sum} {after}")
    print(f"in another process in {(time.monotonic() - began) * 1000:.0f} ms, with {os.path.getsize(f'{at}/kept') >> 20} MiB in the file")
    m.end()


def measure(kinds, given, turns):
    all = {k: {} for k in kinds}
    for turn in range(turns):
        for name in list(kinds) if turn % 2 == 0 else reversed(list(kinds)):
            m = kinds[name](given)
            got = {"to the shell, ms": m.until(b"= up\n")[0]}
            if name == "ours":
                got["to the first instruction, ms"] = m.at("the processors go")
            time.sleep(3)
            got |= m.spends()
            if name == "ours" and turn == 0:
                print("where it is, written and only read, in KiB:", m.where())
            a = m.used()
            time.sleep(5)
            got["processor at rest, thousandths of one"] = (m.used() - a) / 5
            for k, v in got.items():
                all[name].setdefault(k, []).append(v)
            m.end()
    figures = dict.fromkeys(k for one in all.values() for k in one)
    print("|", "", "|", " | ".join(kinds), "|")
    for f in figures:
        cell = lambda v: f"{statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g})" if v else "-"
        print("|", f, "|", " | ".join(cell(all[k].get(f)) for k in kinds), "|")


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--turns", type=int, default=9)
    a = a.parse_args()
    with tempfile.TemporaryDirectory(dir="/dev/shm") as at:
        given = system(at)
        with open("/proc/cpuinfo") as f:
            print(re.search(r"model name\s*: (.*)", f.read())[1], "|", sh("qemu-system-x86_64", "--version").splitlines()[0])
        for cores in (1, 2, 8):
            try_shell(a.program, given, cores)
        try_stops(a.program, given, at)
        try_big(a.program, given, at, 64, 6144)
        try_big(a.program, given, at, 200, 2048)
        measure({"ours": lambda g: ours(a.program, g), "QEMU microvm": qemu("microvm"), "QEMU q35": qemu("q35,vmport=off")}, given, a.turns)


if __name__ == "__main__":
    main()
