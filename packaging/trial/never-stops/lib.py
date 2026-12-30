"""What the trials of this folder share: a guest that writes without rest, QEMU as a process, and what is heard from outside."""
import hashlib, json, mmap, os, re, shutil, socket, statistics, subprocess, sys, threading, time

AT = "/var/tmp/ns"
OLD = os.environ.get("OLD_QEMU", "qemu-system-x86_64")
NEW = os.environ.get("NEW_QEMU", OLD)
MODULES = "virtio virtio_ring virtio_pci_modern_dev virtio_pci_legacy_dev virtio_pci virtio_blk failover net_failover virtio_net virtio_balloon".split()
wrongs = []


def say(*a):
    print(*a, flush=True)


def check(good, *what):
    if not good:
        wrongs.append(what)
    say("ok  " if good else "FAIL", *what)
    return good


def sh(c, **k):
    return subprocess.run(c, shell=True, check=True, text=True, capture_output=True, **k).stdout.strip()


def read(p, default=""):
    try:
        with open(p) as f:
            return f.read()
    except OSError:
        return default


def prepare():
    here = os.path.dirname(os.path.abspath(__file__))
    shutil.rmtree(AT, True)
    os.makedirs(f"{AT}/root/modules")
    sh(f"gcc -O2 -static -pthread -o {AT}/root/init {here}/guest.c")
    k = sh("ls -d /lib/modules/*-amd64 | sort -V | tail -1 | xargs basename")
    n = 0
    for m in MODULES:
        f = sh(f"find /lib/modules/{k} -name '{m}.ko*' | head -1")
        if not f:
            continue
        to = f"{AT}/root/modules/{n:02}.ko"
        n += 1
        sh(f"xz -dc {f} >{to}" if f.endswith(".xz") else f"zstd -qdc {f} >{to}" if f.endswith(".zst") else f"cp {f} {to}")
    sh(f"cd {AT}/root && find . | cpio -o -H newc --quiet >{AT}/initrd; cp /boot/vmlinuz-{k} {AT}/vmlinuz")
    subprocess.run("ip link del br-ns; ip link add br-ns type bridge && ip addr add 10.9.0.1/24 dev br-ns && ip link set br-ns up", shell=True, capture_output=True)
    sh("ip link show br-ns")
    say("QEMU:", sh(f"{OLD} --version | head -1"), "->", sh(f"{NEW} --version | head -1"))
    say("the node:", os.uname().release, "|", sh("grep -m1 'model name' /proc/cpuinfo"), "|", os.cpu_count(), "processors | inside of", sh("systemd-detect-virt 2>/dev/null || cat /sys/class/dmi/id/sys_vendor || true"))
    say("the guest:", k)


class Refused(Exception):
    pass


class Qemu:
    n = 0

    def __init__(self, args, exe=None, keep=(), talk=True, group=None):
        Qemu.n += 1
        self.name = f"q{Qemu.n}"
        self.tap = f"ns{Qemu.n}"
        sh(f"ip tuntap add {self.tap} mode tap && ip link set {self.tap} master br-ns up")
        self.path, self.log = f"{AT}/{self.name}.qmp", f"{AT}/{self.name}.log"
        self.args = [exe or OLD, "-nodefaults", "-display", "none", "-no-user-config", "-serial", f"file:{AT}/{self.name}.serial",
                     "-qmp", f"unix:{self.path},server=on,wait=off", *[a.replace("@TAP", self.tap) for a in args]]

        def seat():
            with open(f"{group}/cgroup.procs", "w") as f:
                f.write("0")
        self.began = time.monotonic()
        self.p = subprocess.Popen(self.args, stdin=subprocess.DEVNULL, stdout=open(self.log, "w"), stderr=subprocess.STDOUT, pass_fds=keep, preexec_fn=seat if group else None)
        self.lock = threading.Lock()
        self.events = []
        if talk:
            try:
                self.connect()
            except BaseException:
                self.end()
                raise

    def connect(self):
        until = time.monotonic() + 30
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.settimeout(30)
                self.s.connect(self.path)
                break
            except OSError:
                if self.p.poll() is not None or time.monotonic() > until:
                    raise ConnectionError(f"QEMU did not start: {read(self.log)[-600:]}")
                time.sleep(0.002)
        self.f = self.s.makefile("r")
        self.f.readline()
        self("qmp_capabilities")
        self.ready = time.monotonic() - self.began

    def __call__(self, cmd, fd=None, **args):
        with self.lock:
            text = (json.dumps({"execute": cmd, "arguments": args}) + "\n").encode()
            if fd is None:
                self.s.sendall(text)
            else:
                socket.send_fds(self.s, [text], [fd])
            while line := self.f.readline():
                r = json.loads(line)
                if "return" in r:
                    return r["return"]
                if "error" in r:
                    raise Refused(r["error"]["desc"])
                self.events.append(r)
        raise ConnectionError("QEMU ended: " + read(self.log)[-400:])

    def set(self, **caps):
        self("migrate-set-capabilities", capabilities=[{"capability": k.replace("_", "-"), "state": v} for k, v in caps.items()])

    def status(self):
        return self("query-status")["status"]

    def moving(self):
        return self("query-migrate").get("status")

    def until(self, *states, limit=60, of=None, every=0.0005):
        end = time.monotonic() + limit
        while (now := (of or self.moving)()) not in states:
            if time.monotonic() > end:
                raise TimeoutError(f"{self.name} is {now} and not {states}")
            time.sleep(every)
        return now

    def rollup(self):
        """What it has in the memory of the node, in MiB."""
        t = read(f"/proc/{self.p.pid}/smaps_rollup")
        return {k: int(v) >> 10 for k, v in re.findall(r"^(\w+): +(\d+) kB", t, re.M)}

    def has(self):
        """MiB of the node, also those in its shared memory that it has not mapped now."""
        r = self.rollup()
        blocks = 0
        for f in os.listdir(f"/proc/{self.p.pid}/fd"):
            p = f"/proc/{self.p.pid}/fd/{f}"
            try:
                if "memfd:" in os.readlink(p):
                    blocks = max(blocks, os.stat(p).st_blocks >> 11)
            except OSError:
                pass
        return r["Anonymous"] + blocks

    def end(self):
        if self.p.poll() is None:
            self.p.kill()
        self.p.wait()
        subprocess.run(f"ip link del {self.tap}", shell=True, capture_output=True)


class Memory:
    """The memory of a guest, as a file without a name that this process opened."""

    def __init__(self, mib):
        self.size, self.fd = mib << 20, os.memfd_create("oxhive-ram", 0)
        os.ftruncate(self.fd, self.size)

    def args(self, large=False):
        """Without `align` QEMU puts it anywhere, and then the kernel can never give it large pages."""
        return ["-object", f"memory-backend-file,id=pc.ram,mem-path=/proc/self/fd/{self.fd},size={self.size},share=on{',align=2M' if large else ''}"]

    def pages(self):
        """A short sum of each page that there is, looked at while nobody runs."""
        sums, at = {}, 0
        m = mmap.mmap(self.fd, self.size, prot=mmap.PROT_READ)
        while at < self.size:
            try:
                at = os.lseek(self.fd, at, os.SEEK_DATA)
            except OSError:
                break
            end = os.lseek(self.fd, at, os.SEEK_HOLE)
            for p in range(at, end, 4096):
                sums[p >> 12] = hashlib.blake2b(m[p:p + 4096], digest_size=8).digest()
            at = end
        m.close()
        return sums

    def close(self):
        os.close(self.fd)


def machine(mib, disk=None, rate=0, use=None, writes=True, ram=None, cpus=2, accel="kvm", more=(), say=""):
    """`ram`: what gives it its memory; without it, that of QEMU, which is only of one process. `say`: more for the guest."""
    a = ["-machine", "q35,vmport=off" + (",memory-backend=pc.ram" if ram else "") + (",aux-ram-share=on" if "aux" in more else ""),
         "-accel", accel, "-cpu", "host,migratable=on", "-smp", str(cpus), "-m", f"{mib}M", *(ram or []),
         "-kernel", f"{AT}/vmlinuz", "-initrd", f"{AT}/initrd", "-append", f"console=ttyS0 quiet panic=1 net.ifnames=0 use={use or mib // 2} rate={rate} disk={int(bool(disk and writes))} {say}",
         "-vga", "std", "-netdev", "tap,id=n0,ifname=@TAP,script=no,downscript=no,vhost=off", "-device", "virtio-net-pci,netdev=n0,mac=52:54:00:09:00:02",
         "-device", "virtio-balloon-pci,id=balloon,free-page-reporting=on,deflate-on-oom=on", *[m for m in more if m != "aux"]]
    if disk:
        a += ["-drive", f"if=none,id=d0,format=qcow2,file={disk},file.auto-read-only=off,discard=unmap,cache.direct=on,werror=stop,rerror=stop", "-device", "virtio-blk-pci,drive=d0"]
    return a


def new_disk(name="disk"):
    p = f"{AT}/{name}.qcow2"
    sh(f"rm -f {p}; qemu-img create -q -f qcow2 {p} 1G")
    return p


class Heard:
    """What the guest says, and a connection of TCP that is always open."""

    def __init__(self):
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
        self.s.bind(("10.9.0.1", 9000))
        self.forget()
        self.tcp, self.echoed, self.tcp_error, self.on = None, 0, None, True
        threading.Thread(target=self.hear, daemon=True).start()

    def forget(self):
        self.at, self.last, self.back = [], None, 0

    def hear(self):
        while True:
            t = self.s.recv(600).decode().split()
            v = [int(x) for x in t[:9]] + [t[9]]
            # Its count, its passes and what it wrote never go back.
            if self.last and any(v[i] < self.last[i] for i in (0, 2, 3, 5, 6)):
                self.back += 1
            self.last = v
            self.at.append((time.monotonic(), v[0], v[3], v[5]))

    def wait(self, what, limit=120):
        end = time.monotonic() + limit
        while not what():
            if time.monotonic() > end:
                raise TimeoutError(f"the guest: {self.last}")
            time.sleep(0.01)

    def begin(self, limit=200, talk=True):
        """When it was first heard and when it had its memory full."""
        self.forget()
        self.wait(lambda: self.last, limit)
        a = time.monotonic()
        self.wait(lambda: self.last[1], limit)
        b = time.monotonic()
        self.wait(lambda: self.last[2] >= 2, limit)
        if talk:
            self.open()
        return a, b

    def open(self):
        self.on = True
        self.tcp_error, self.echoed = None, 0
        c = socket.create_connection(("10.9.0.2", 7), 10)
        c.settimeout(60)
        self.tcp = c

        def talk():
            n = 0
            try:
                while self.on:
                    n += 1
                    out = (b"%d," % n) * 40
                    c.sendall(out)
                    got = b""
                    while len(got) < len(out):
                        d = c.recv(4096)
                        if not d:
                            raise OSError("closed")
                        got += d
                    if got != out:
                        raise OSError("it gave back something else")
                    self.echoed = n
                    time.sleep(0.002)
            except OSError as e:
                self.tcp_error = str(e)
            c.close()
        self.talker = threading.Thread(target=talk, daemon=True)
        self.talker.start()

    def silence(self, since, until=None):
        """The longest one, in ms."""
        t = [since] + [a[0] for a in list(self.at) if since <= a[0] <= (until or 1e18)] + ([until] if until else [])
        return max((b - a for a, b in zip(t, t[1:])), default=0) * 1000

    def speed(self, seconds=5):
        """Pages per second of its memory, and MiB of its disk."""
        a, b = self.last, time.monotonic()
        time.sleep(seconds)
        c, d = self.last, time.monotonic()
        return (c[3] - a[3]) / (d - b), (c[5] - a[5]) / 4 / (d - b)

    def right(self, *what, passes=2, limit=120):
        """That it has gone through all of its memory again, and everything was as it should."""
        p, e = self.last[2], self.echoed
        self.wait(lambda: self.last[2] >= p + passes + 1, limit)
        self.wait(lambda: self.echoed > e + 5 or self.tcp_error, 70)
        v = self.last
        return check(not v[4] and not v[7] and not self.back and not self.tcp_error, *what,
                     f"memory wrong {v[4]} ({v[9]}), disk wrong {v[7]}, went back {self.back}, connection {self.tcp_error or 'alive'}")

    def close(self):
        self.on = False
        if self.tcp:
            self.talker.join(5)
            self.tcp = None


def spread(v, unit="ms"):
    v = sorted(v)
    return f"{statistics.median(v):.1f} {unit} ({v[0]:.1f} to {v[-1]:.1f}, {len(v)})" if v else "none"


def parts(all):
    prepare()
    h = Heard()
    for part in [a for a in sys.argv[1:] if a in all] or list(all):
        say("----", part)
        try:
            all[part](h)
        except Exception:
            import traceback
            check(False, part, "could not be finished:", traceback.format_exc())
            subprocess.run("pkill -9 -f 'vmport=of[f]'", shell=True)
            h.close()
    say("wrong:", len(wrongs))
    sys.exit(bool(wrongs))
