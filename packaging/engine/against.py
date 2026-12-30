#!/usr/bin/env python3
"""What an engine spends and how fast it is, with the machines that Oxhive starts. With two engines, by turns in the same computer, and it ends
badly if ours does not spend less and is not faster.

    packaging/engine/against.py measure OUT.json QEMU              only one
    packaging/engine/against.py compare OUT.json QEMU OURS         both
    packaging/engine/against.py control OUT.json QEMU              the same one as if it were two: no difference may be seen
    packaging/engine/against.py show FILE.json ...                 the tables again
      --turns N (5)   --many N (40)   --parts start,rest,doors,disk,ram,net,move,many,arm

It runs as root in a container of Debian 13 that is thrown away (measure.sh), with KVM and the cgroups of the computer. The machine is that of
build_args in crates/oxhive-vm/src/qemu.rs, for a new Linux: if that changes, this has to change.

Each figure is of the engine and not of the guest: its memory without that of the guest, its processor without what the guest used by itself."""
import argparse, glob, json, os, random, re, shutil, signal, socket, statistics, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
CGROUPS = "/sys/fs/cgroup"
NET = "10.214"
MEMORY, CORES, PORTS = 1024, 2, 4
SANDBOX = "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"
MIB = 1 << 20
# What each figure is, and which way is better. `limit`: the part of it that is of the engine is small, so less than this is not asked for: see ENGINE.md.
FIGURES = {
    "start.answers_ms": ("From the start of the process to its first answer by QMP, ms", "less"),
    "start.system_ms": ("From the start of the process to the first program of the guest, ms", "less"),
    "rest.pss_mib": ("Memory at rest, without that of the guest: PSS, MiB", "less"),
    "rest.private_mib": ("The same, private, MiB", "less"),
    "rest.kernel_mib": ("What the kernel keeps for it (tables, KVM, stacks), MiB", "less"),
    "rest.tables_mib": ("Of that, tables of pages, MiB", "less"),
    "rest.threads": ("Threads", "less"),
    "rest.cpu_permille": ("Processor at rest, thousandths of one", "less"),
    "rest.exits_per_s": ("Exits from the guest at rest, per second", "less"),
    "doors.serial_ns": ("One read of a register of the serial port, ns", "less"),
    "doors.clock_ns": ("One read of a register of the clock, ns", "less"),
    "doors.pci_ns": ("One read of the configuration of PCI, ns", "less"),
    # The drive of a computer hides which engine is faster: `ram` is the same with the disk in memory.
    **{f"{part}.{k}": (f"{where}, {w}", way) for part, where in {"disk": "Disk", "ram": "Disk in memory"}.items() for k, w, way in (
        ("read_us", "one read of 4 KiB at a time: delay, us", "less"),
        ("write_us", "one write of 4 KiB at a time: delay, us", "less"),
        ("reads_per_s", "reads of 4 KiB, 32 at once, per second", "more"),
        ("writes_per_s", "writes of 4 KiB, 32 at once, per second", "more"),
        ("read_mb_per_s", "reads of 1 MiB, 4 at once, MB/s", "more"),
        ("write_mb_per_s", "writes of 1 MiB, 4 at once, MB/s", "more"),
        ("reads_cpu_us", "processor of the whole machine for each read of 4 KiB, 32 at once, us", "less"),
        ("writes_cpu_us", "processor of the whole machine for each write of 4 KiB, 32 at once, us", "less"))},
    "work.pss_mib": ("Memory after working, without that of the guest: PSS, MiB", "less"),
    "work.threads": ("The most threads while it works", "less"),
    "net.trip_us": ("Network, there and back: delay, us", "less"),
    "net.trip_cpu_us": ("Processor of the whole machine for each trip, us", "less"),
    "net.send_mb_per_s": ("Network, out of the machine, MB/s", "more"),
    "net.take_mb_per_s": ("Network, into the machine, MB/s", "more"),
    "net.send_cpu_ms_per_gb": ("Processor of the whole machine for each GB that goes out, ms", "less"),
    "net.take_cpu_ms_per_gb": ("The same for each GB that comes in, ms", "less"),
    "move.stopped_ms": ("Move of a machine at rest: time stopped, ms", "less"),
    "move.total_ms": ("Move of a machine at rest: from the beginning to the end, ms", "less"),
    "move.busy_stopped_ms": ("Move of one that writes in its memory (100 MiB/s): time stopped, ms", "less"),
    "many.pss_mib": ("Many machines at rest: memory of the engine for each, PSS, MiB", "less"),
    "many.private_mib": ("The same, private, MiB", "less"),
    "many.kernel_mib": ("What the kernel keeps for each, MiB", "less"),
    "many.cpu_permille": ("Many machines at rest: processor for each, thousandths of one", "less"),
    "many.start_ms": ("Many machines started at once: until the last one is up, ms", "less"),
    "arm.start_ms": ("ARM translated: from the start of the process to the first program, ms", "less"),
    "arm.pss_mib": ("ARM translated: memory after working, without that of the guest, PSS, MiB", "less"),
    **{f"arm.{k}_per_s": (f"ARM translated: {w}, per second", "more") for k, w in {
        "whole": "sums of whole numbers", "float": "sums of floating point", "vectors": "elements of vectors", "memory": "reads all over the memory", "copies": "copies of 1 MiB",
        "branches": "decisions", "calls": "calls to the system", "faults": "new pages"}.items()},
}


def sh(*args, **more):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, text=True, **more).stdout


def until(what, limit, every=0.002):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        v = what()
        if v:
            return v
        time.sleep(every)
    return None


# ---------------------------------------------------------------- what is given to the machines

def system(arch, at):
    """A kernel of Debian and a disc in memory with our only program and the modules that it needs."""
    root = f"{at}/{arch}"
    # measure.Dockerfile left it there.
    sh("dpkg-deb", "-x", glob.glob(f"/kernels/{arch}/*.deb")[0], root)
    if not os.path.exists(f"{root}/lib"):
        os.symlink("usr/lib", f"{root}/lib")
    kernel, version = glob.glob(f"{root}/boot/vmlinuz-*")[0], os.listdir(f"{root}/lib/modules")[0]
    sh("depmod", "-b", root, version)
    inside = f"{at}/{arch}-root"
    os.makedirs(f"{inside}/m"), os.makedirs(f"{inside}/dev")
    sh("mknod", f"{inside}/dev/console", "c", "5", "1")
    order = []
    for m in ("virtio_pci", "virtio_blk", "virtio_net", "virtio_balloon"):
        for line in sh("modprobe", "-d", root, "-S", version, "--show-depends", m).splitlines():
            if line.startswith("insmod ") and line.split()[1] not in order:
                order.append(line.split()[1])
    for i, m in enumerate(order):
        out = f"{inside}/m/{i:02}.ko"
        with open(out, "wb") as f:
            subprocess.run(["xz", "-dc", m] if m.endswith(".xz") else ["cat", m], stdout=f, check=True)
    compiler = {"amd64": "gcc", "arm64": "aarch64-linux-gnu-gcc"}[arch]
    sh(compiler, "-O2", "-static", "-pthread", "-Wall", "-o", f"{inside}/init", f"{HERE}/guest.c")
    shutil.copy(f"{inside}/init", f"{at}/{arch}-init")
    subprocess.run(f"find . | cpio -o -H newc --quiet >{at}/{arch}.cpio", shell=True, cwd=inside, check=True)
    return kernel, f"{at}/{arch}.cpio"


class Machine:
    made = 0

    def __init__(self, work, program, given, arch="amd64", memory=MEMORY, disk=None, net=False, arriving=False):
        Machine.made += 1
        self.n, self.memory, self.arch = Machine.made, memory, arch
        self.at = tempfile.mkdtemp(prefix=f"m{self.n}-", dir=work)
        self.group = f"{CGROUPS}/engine-{os.getpid()}-{self.n}"
        self.tap = None
        kernel, disc = given
        a = [program, "-name", f"oxhive-{self.n}", "-nodefaults"]
        if arch == "arm64":
            a += ["-machine", "virt", "-accel", "tcg", "-cpu", "max,pauth-impdef=on", "-smp", str(CORES), "-m", f"{memory}M"]
        else:
            more = min(os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE") // MIB, memory + 8192) - memory
            more = max(more // 128 * 128, 0)
            a += ["-machine", "q35,vmport=off", "-accel", "kvm", "-cpu", "max,vmx=off,svm=off", "-smp", f"{CORES},maxcpus={min(8, os.cpu_count())}"]
            a += ["-m", f"{memory}M,maxmem={memory + more}M", "-object", f"memory-backend-ram,id=more,size={more}M,reserve=off"]
            a += ["-device", "virtio-mem-pci,id=memory,memdev=more,block-size=2M,requested-size=0M,unplugged-inaccessible=auto,addr=0xb"]
            a += ["-device", "virtio-balloon-pci,id=balloon,free-page-reporting=on,deflate-on-oom=on,addr=0xc"]
            a += ["-display", "none", "-vnc", "none,key-delay-ms=0,lock-key-sync=off", "-vga", "std", "-device", "qemu-xhci", "-device", "usb-tablet"]
            a += ["-parallel", "none", "-monitor", "none"]
            for p in range(PORTS):
                a += ["-device", f"pcie-root-port,id=port{p},chassis={p + 1},slot={p + 1},addr={9 + p // 8:#x}.{p % 8},io-reserve=0{',multifunction=on' if p % 8 == 0 else ''}"]
        if arch == "arm64":
            a += ["-display", "none", "-monitor", "none"]
        a += ["-qmp", f"unix:{self.at}/qmp,server=on,wait=off", "-chardev", f"socket,id=text,path={self.at}/serial,server=on,wait=off", "-serial", "chardev:text"]
        if disk:
            a += ["-drive", f"if=none,id=disk0,format=qcow2,file.auto-read-only=off,discard=unmap,cache.direct=on,cache.no-flush=off,werror=stop,rerror=stop,file={disk}"]
            a += ["-device", f"virtio-blk-pci,num-queues={CORES},drive=disk0,bootindex=1,id=dev-disk0,bus=port0,serial=disk0"]
        if arch == "amd64":
            a += ["-device", "ide-cd,bus=ide.5,id=cdrom,bootindex=100"]
        if net:
            self.tap = f"eng{self.n}"
            sh("ip", "tuntap", "add", "dev", self.tap, "mode", "tap", "vnet_hdr")
            sh("ip", "link", "set", self.tap, "master", "engine0", "up")
            a += ["-netdev", f"tap,id=net0,ifname={self.tap},script=no,downscript=no,vhost=off", "-device", f"virtio-net-pci,romsize=524288,netdev=net0,mac=52:54:00:0e:{self.n >> 8 & 255:02x}:{self.n & 255:02x}"]
        else:
            a += ["-nic", "none"]
        if arch == "amd64":
            a += ["-chardev", f"socket,id=agent,path={self.at}/agent,server=on,wait=off", "-device", "virtio-serial-pci,id=serial,max_ports=2,addr=0xe"]
            a += ["-device", "virtserialport,bus=serial.0,chardev=agent,name=org.qemu.guest_agent.0", "-sandbox", SANDBOX]
        a += ["-kernel", kernel, "-initrd", disc, "-append", ("console=ttyS0" if arch == "amd64" else "console=ttyAMA0") + " quiet loglevel=0 panic=1"]
        if arriving:
            a += ["-incoming", "defer", "-S"]
        os.mkdir(self.group)
        self.log = open(f"{self.at}/log", "w+")
        group = self.group

        def enter():
            with open(f"{group}/cgroup.procs", "w") as f:
                f.write(str(os.getpid()))
        self.began = time.monotonic()
        self.process = subprocess.Popen(a, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, preexec_fn=enter)
        self.pid = self.process.pid
        self.qmp = self.connect("qmp")
        self.rest = b""
        self.events = []
        self.message()
        self.answers_ms = (time.monotonic() - self.began) * 1000
        self.ask("qmp_capabilities")
        self.serial, self.heard = self.connect("serial"), b""

    def said(self):
        self.log.flush()
        with open(f"{self.at}/log") as f:
            return f.read()[-1500:]

    def connect(self, name):
        s = socket.socket(socket.AF_UNIX)

        def one():
            if self.process.poll() is not None:
                sys.exit(f"it ended by itself: {self.said()}")
            try:
                s.connect(f"{self.at}/{name}")
                return True
            except OSError:
                return False
        if not until(one, 60, 0.0005):
            sys.exit(f"it does not open {name}: {self.said()}")
        s.settimeout(120)
        return s

    def message(self):
        while b"\n" not in self.rest:
            got = self.qmp.recv(65536)
            if not got:
                sys.exit(f"it ended: {self.said()}")
            self.rest += got
        line, self.rest = self.rest.split(b"\n", 1)
        return json.loads(line)

    def ask(self, command, **arguments):
        self.qmp.sendall(json.dumps({"execute": command, "arguments": arguments}).encode() + b"\n")
        while True:
            m = self.message()
            if "event" in m:
                self.events.append(m)
            elif "error" in m:
                raise RuntimeError(f"{command}: {m['error']}")
            else:
                return m["return"]

    def answer(self, limit=120):
        self.serial.settimeout(limit)
        while True:
            for line in self.heard.split(b"\n")[:-1]:
                if line.startswith(b"= "):
                    self.heard = self.heard.split(line + b"\n", 1)[1]
                    text = line[2:].decode().strip()
                    if text.startswith("error"):
                        sys.exit(f"inside: {text}")
                    return json.loads(text)
            try:
                got = self.serial.recv(65536)
            except socket.timeout:
                sys.exit(f"nothing was heard from inside in {limit} s: {self.heard[-1500:]!r} {self.said()}")
            if not got:
                sys.exit(f"it ended: {self.said()}")
            self.heard += got

    def up(self):
        self.answer(240)
        return (time.monotonic() - self.began) * 1000

    def inside(self, line, limit=120):
        self.serial.sendall(line.encode() + b"\n")
        return self.answer(limit)

    # ------------------------------------------------------------ what it spends

    def used(self):
        """Seconds of processor of all of it, and those of them that the guest used by itself."""
        with open(f"{self.group}/cpu.stat") as f:
            whole = int(re.search(r"usage_usec (\d+)", f.read())[1]) / 1e6
        with open(f"/proc/{self.pid}/stat") as f:
            guest = int(f.read().rsplit(")", 1)[1].split()[40]) / os.sysconf("SC_CLK_TCK")
        return whole, guest

    def spent(self, what):
        """What `what` gives, and the processor that it took."""
        a = self.used()
        v = what()
        b = self.used()
        return v, b[0] - a[0], b[1] - a[1]

    def threads(self):
        return len(os.listdir(f"/proc/{self.pid}/task"))

    def memory_of(self):
        """MiB of the engine: everything but the memory of the guest, which is known by its size."""
        ours, guests, size = {"Pss": 0, "private": 0}, 0, None
        sizes = {self.memory << 10}
        with open(f"/proc/{self.pid}/smaps") as f:
            for line in f:
                head = re.match(r"([0-9a-f]+)-([0-9a-f]+) ", line)
                if head:
                    size = (int(head[2], 16) - int(head[1], 16)) >> 10
                    mine = size not in sizes
                    guests += not mine
                    continue
                key, value = line.split(":", 1)
                if mine and key == "Pss":
                    ours["Pss"] += int(value.split()[0])
                elif mine and key in ("Private_Clean", "Private_Dirty"):
                    ours["private"] += int(value.split()[0])
        if guests != 1:
            sys.exit(f"the memory of the guest was found {guests} times")
        with open(f"{self.group}/memory.stat") as f:
            stat = dict(l.split() for l in f)
        with open(f"/proc/{self.pid}/status") as f:
            tables = int(re.search(r"VmPTE:\s+(\d+)", f.read())[1])
        return {"pss_mib": ours["Pss"] / 1024, "private_mib": ours["private"] / 1024, "kernel_mib": int(stat["kernel"]) / MIB, "tables_mib": tables / 1024 + int(stat.get("sec_pagetables", 0)) / MIB}

    def exits(self):
        found = glob.glob(f"/sys/kernel/debug/kvm/{self.pid}-*/exits")
        if not found:
            sys.exit("KVM does not say how many exits this machine has: it needs debugfs and the process numbers of the computer")
        total = 0
        for p in found:
            with open(p) as f:
                total += int(f.read())
        return total

    def end(self):
        self.process.kill()
        self.process.wait()
        for s in (self.qmp, self.serial, self.log):
            s.close()
        if self.tap:
            sh("ip", "link", "del", self.tap)
        until(lambda: not self.busy(), 10)
        shutil.rmtree(self.at)

    def busy(self):
        try:
            os.rmdir(self.group)
        except OSError:
            return True


# ---------------------------------------------------------------- the parts

def part_start(w, program):
    m = Machine(w.at, program, w.system, disk=w.disk(), net=True)
    out = {"start.answers_ms": m.answers_ms, "start.system_ms": m.up()}
    m.end()
    return out


def part_rest(w, program):
    m = Machine(w.at, program, w.system, disk=w.disk(), net=True)
    m.up()
    time.sleep(10)
    exits, began = m.exits(), time.monotonic()
    _, whole, _ = m.spent(lambda: time.sleep(20))
    took = time.monotonic() - began
    out = {f"rest.{k}": v for k, v in m.memory_of().items()}
    out |= {"rest.threads": m.threads(), "rest.cpu_permille": whole / took * 1000, "rest.exits_per_s": (m.exits() - exits) / took}
    m.end()
    return out


def part_doors(w, program):
    m = Machine(w.at, program, w.system, disk=w.disk(), net=True)
    m.up()
    # The state of the serial line, the number of the register of the clock, and the address of PCI: reading them changes nothing.
    out = {f"doors.{n}_ns": m.inside(f"door {port} 200000")["ns"] for n, port in {"serial": "0x3fd", "clock": "0x71", "pci": "0xcf8"}.items()}
    m.end()
    return out


def with_disk(w, program, part, disk):
    m = Machine(w.at, program, w.system, disk=disk, net=True)
    m.up()
    most, over = [0], threading.Event()

    def watch():
        while not over.wait(0.05):
            most[0] = max(most[0], m.threads())
    t = threading.Thread(target=watch)
    t.start()
    out = {}
    for way in ("read", "write"):
        k = {"read": "rr", "write": "wr"}[way]
        out[f"{part}.{way}_us"] = m.inside(f"disk /dev/vda 4096 {k} 1 4")["us"]
        v, whole, _ = m.spent(lambda: m.inside(f"disk /dev/vda 4096 {k} 32 4"))
        out[f"{part}.{way}s_per_s"], out[f"{part}.{way}s_cpu_us"] = v["per_s"], whole / v["ops"] * 1e6
        out[f"{part}.{way}_mb_per_s"] = m.inside(f"disk /dev/vda 1048576 {k[0]}s 4 4")["mb_per_s"]
    over.set()
    t.join()
    if part == "disk":
        out |= {"work.pss_mib": m.memory_of()["pss_mib"], "work.threads": most[0]}
    m.end()
    return out


def part_disk(w, program):
    return with_disk(w, program, "disk", w.disk())


def part_ram(w, program):
    return with_disk(w, program, "ram", w.fast())


def part_net(w, program):
    m = Machine(w.at, program, w.system, disk=w.disk(), net=True)
    m.up()
    m.inside(f"address {NET}.1.{m.n % 250 + 1}")
    # The bridge learns, and both know each other's address.
    m.inside(f"ping {NET}.0.1 1")
    v, whole, _ = m.spent(lambda: m.inside(f"ping {NET}.0.1 4"))
    out = {"net.trip_us": v["us"], "net.trip_cpu_us": whole / v["ops"] * 1e6}
    for way in ("send", "take"):
        v, whole, _ = m.spent(lambda: m.inside(f"{way} {NET}.0.1 4"))
        out[f"net.{way}_mb_per_s"], out[f"net.{way}_cpu_ms_per_gb"] = v["mb_per_s"], whole * 1000 / (v["bytes"] / 1e9)
    m.end()
    return out


def moved(w, program, busy):
    disk = w.disk()
    a = Machine(w.at, program, w.system, disk=disk)
    a.up()
    if busy:
        a.inside(f"dirty {busy}")
        time.sleep(3)
    b = Machine(w.at, program, w.system, disk=disk, arriving=True)
    b.ask("migrate-incoming", uri=f"unix:{b.at}/arrive")
    for m in (a, b):
        m.ask("migrate-set-capabilities", capabilities=[{"capability": "late-block-activate", "state": m is b}])
    a.ask("migrate-set-parameters", **{"max-bandwidth": 1250 * 10**6, "downtime-limit": 300})
    a.ask("migrate", uri=f"unix:{b.at}/arrive")

    def done():
        s = a.ask("query-migrate")
        if s.get("status") == "failed":
            sys.exit(f"the move failed: {s} {b.said()}")
        return s if s.get("status") == "completed" else None
    end = until(done, 180, 0.002)
    if not end:
        sys.exit("the move did not end")
    until(lambda: b.ask("query-status")["status"] != "inmigrate", 20, 0.001)
    b.ask("cont")
    # The time of both is that of the same computer.
    when = lambda m, name: next((e["timestamp"]["seconds"] * 1000 + e["timestamp"]["microseconds"] / 1000 for e in m.events if e["event"] == name), None)
    until(lambda: a.ask("query-status") and b.ask("query-status") and when(b, "RESUME"), 5)
    stopped = when(b, "RESUME") - when(a, "STOP")
    b.inside("door 0x3fd 1000")
    a.end(), b.end()
    return stopped, end["total-time"]


def part_move(w, program):
    stopped, total = moved(w, program, 0)
    busy, _ = moved(w, program, 100)
    return {"move.stopped_ms": stopped, "move.total_ms": total, "move.busy_stopped_ms": busy}


def part_many(w, program):
    began, all_ = time.monotonic(), []
    for i in range(w.many):
        all_.append(Machine(w.at, program, w.system, memory=256, disk=w.small(i), net=True))
    [m.up() for m in all_]
    out = {"many.start_ms": (time.monotonic() - began) * 1000}
    time.sleep(15)
    a, began = [m.used()[0] for m in all_], time.monotonic()
    time.sleep(20)
    out["many.cpu_permille"] = sum(m.used()[0] - x for m, x in zip(all_, a)) / (time.monotonic() - began) / len(all_) * 1000
    each = [m.memory_of() for m in all_]
    out |= {f"many.{k}": statistics.mean(e[k] for e in each) for k in ("pss_mib", "private_mib", "kernel_mib")}
    [m.end() for m in all_]
    return out


def part_arm(w, program):
    program = os.path.join(os.path.dirname(program), "qemu-system-aarch64")
    m = Machine(w.at, program, w.arm(), arch="arm64")
    out = {"arm.start_ms": m.up()}
    out |= {f"arm.{k}_per_s": v for k, v in m.inside("compute 2").items()}
    out["arm.pss_mib"] = m.memory_of()["pss_mib"]
    m.end()
    return out


PARTS = {k[5:]: v for k, v in list(globals().items()) if k.startswith("part_")}


class Work:
    def __init__(self, many):
        self.at, self.many, self.made = tempfile.mkdtemp(prefix="engine-"), many, None
        self.system = system("amd64", self.at)
        # Each thing that uses the disk begins with the same one, all of it written: a hole is quicker to read.
        with open(f"{self.at}/data", "wb") as f:
            for _ in range(1024):
                f.write(os.urandom(MIB))
        sh("qemu-img", "convert", "-O", "qcow2", f"{self.at}/data", f"{self.at}/disk.qcow2")
        os.remove(f"{self.at}/data")
        sh("ip", "link", "add", "engine0", "type", "bridge")
        sh("ip", "addr", "add", f"{NET}.0.1/16", "dev", "engine0")
        sh("ip", "link", "set", "engine0", "up")
        self.peer = subprocess.Popen([f"{self.at}/amd64-init", "serve", f"{NET}.0.1"])
        os.sync()

    def disk(self):
        return f"{self.at}/disk.qcow2"

    def fast(self):
        """The same disk in memory, new for each engine: what the one before wrote may not help or hinder the next."""
        at = f"{self.at}/ram"
        if not os.path.ismount(at):
            os.makedirs(at)
            sh("mount", "-t", "tmpfs", "-o", "size=2G", "tmpfs", at)
        return shutil.copyfile(self.disk(), f"{at}/disk.qcow2")

    def small(self, i):
        path = f"{self.at}/small{i}.qcow2"
        if not os.path.exists(path):
            sh("qemu-img", "create", "-q", "-f", "qcow2", path, "1G")
        return path

    def arm(self):
        self.made = self.made or system("arm64", self.at)
        return self.made

    def end(self):
        self.peer.kill()
        self.peer.wait()
        sh("ip", "link", "del", "engine0")
        if os.path.ismount(f"{self.at}/ram"):
            sh("umount", f"{self.at}/ram")
        shutil.rmtree(self.at)


# ---------------------------------------------------------------- what the figures say

def surely(a, b, way, rounds=4000):
    """How much better b is than a, as a ratio (over 1 is better), with the limits that 95 of each 100 repetitions would give."""
    a, b = (a, b) if way == "less" else (b, a)
    r = random.Random(1)
    middle = statistics.median
    ratio = lambda x, y: 1.0 if x == y else x / max(y, 1e-9)
    many = sorted(ratio(middle(r.choices(a, k=len(a))), middle(r.choices(b, k=len(b)))) for _ in range(rounds))
    return ratio(middle(a), middle(b)), many[rounds // 40], many[-rounds // 40 - 1]


def table(out):
    names, turns = out["engines"], out["turns"]
    print(f"\n{out['computer']}\n")
    two, bad = len(names) == 2, []
    print("| | " + " | ".join(names) + (" | better by | |" if two else " |"))
    print("|---|" + "---|" * (len(names) + 2 * two))
    for key, (what, way) in FIGURES.items():
        each = [[t[i][key] for t in turns if key in t[i]] for i in range(len(names))]
        if not all(each):
            continue
        cells = [f"{statistics.median(e):.4g} ({min(e):.4g} to {max(e):.4g})" for e in each]
        if two:
            v, low, high = surely(*each, way)
            good = len(each[0]) >= 5 and low > 1
            cells += [f"{v:.2f} ({low:.2f} to {high:.2f})", "yes" if good else "WORSE" if high < 1 else "NOT PROVED"]
            if not good:
                bad.append(key)
        print(f"| {what} | " + " | ".join(cells) + " |")
    return bad


def computer():
    with open("/proc/cpuinfo") as f:
        cpu = re.search(r"model name\s*: (.*)", f.read())[1]
    return f"{cpu}, {os.cpu_count()} processors, {os.sysconf('SC_PHYS_PAGES') * os.sysconf('SC_PAGE_SIZE') >> 30} GiB, Linux {os.uname().release}"


def test():
    a = [100, 101, 99, 103, 98, 100]
    assert surely(a, [80, 82, 79, 81, 84, 80], "less")[1] > 1 and surely([80, 82, 79, 81, 84, 80], a, "less")[2] < 1
    assert surely(a, [120, 122, 121, 119, 125, 120], "more")[1] > 1 and surely([120, 122, 121, 119, 125, 120], a, "more")[2] < 1
    for way in ("less", "more"):
        _, low, high = surely(a, a[::-1], way)
        assert low <= 1 <= high
    assert surely([0] * 5, [0] * 5, "less") == (1, 1, 1)


def main():
    p = argparse.ArgumentParser(usage=__doc__)
    p.add_argument("what", choices=["measure", "compare", "control", "show"])
    p.add_argument("out")
    p.add_argument("engines", nargs="*")
    p.add_argument("--turns", type=int, default=5)
    p.add_argument("--many", type=int, default=40)
    p.add_argument("--parts", default=",".join(PARTS))
    o = p.parse_args()
    test()
    if o.what == "show":
        for f in [o.out, *o.engines]:
            with open(f) as t:
                table(json.load(t))
        return
    engines = o.engines * 2 if o.what == "control" else o.engines
    assert len(engines) == (1 if o.what == "measure" else 2)
    names = [sh(e, "--version").splitlines()[0] for e in engines]
    if o.what == "control":
        names = [f"{n}, {w}" for n, w in zip(names, ("first", "second"))]
    with open(f"{CGROUPS}/cgroup.subtree_control", "w") as f:
        f.write("+cpu +memory")
    if not os.path.isdir("/sys/kernel/debug/kvm"):
        sh("mount", "-t", "debugfs", "none", "/sys/kernel/debug")
    w = Work(o.many)
    out = {"engines": names, "computer": computer(), "turns": []}
    try:
        for t in range(o.turns):
            turn = [{} for _ in engines]
            for part in o.parts.split(","):
                # Neither is always the first, which finds the computer as the other one left it.
                for i in sorted(range(len(engines)), reverse=t % 2 == 1):
                    began = time.monotonic()
                    turn[i] |= PARTS[part](w, engines[i])
                    print(f"turn {t + 1}, {part}, {i + 1}: {time.monotonic() - began:.0f} s", flush=True)
            out["turns"].append(turn)
            with open(o.out, "w") as f:
                json.dump(out, f, indent=1)
    finally:
        w.end()
    bad = table(out)
    if o.what == "compare" and bad:
        sys.exit("ours does not spend less, or is not faster, in: " + ", ".join(bad))
    if o.what == "control":
        print(f"\n{len(FIGURES)} figures; the same engine twice was not told apart in {len(bad)}")


if __name__ == "__main__":
    main()
