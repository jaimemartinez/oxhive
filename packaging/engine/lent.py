#!/usr/bin/env python3
"""A Linux of Debian 13 whose disk and whose folder are served by other processes, by vhost-user: `qemu-storage-daemon` and `virtiofsd`, as Debian has them. It is stopped, begun again, taken to another process, and whoever
serves it is killed and comes again, always while it writes. Then it is measured beside QEMU, with the same one serving.

    TRY=lent.py packaging/engine/disk.sh PROGRAM [--turns N]      PROGRAM is `cargo build --release -p oxhive-engine`"""
import argparse, glob, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
import disk, small
from small import LINE, MEMORY, QUIET, Machine, check, sh

CORES = disk.CORES
WRITES = ("(n=0; while [ ! -e /stop ]; do n=$((n+1)); dd if=/dev/urandom of=/tmp/b bs=64k count=$((n%40+1)) 2>/dev/null; dd if=/tmp/b of=/d/f$((n%50)) bs=64k conv=fsync 2>/dev/null || echo =bad write $n=; "
          "echo 1 >/proc/sys/vm/drop_caches; cmp /tmp/b /d/f$((n%50)) || echo =bad read $n=; echo $n >/count; done; echo =over=) &")


class Serves:
    """Whoever serves a disk or a folder. It can go and come again."""
    def __init__(self, at, what, path):
        self.door, self.log = f"{at}/{what}.sock", f"{at}/{what}.log"
        if what == "disk":
            tool = shutil.which("qemu-storage-daemon")
            self.args = [tool, "--blockdev", f"driver=file,node-name=f,filename={path},cache.direct=on", "--export", f"type=vhost-user-blk,id=e,node-name=f,addr.type=unix,addr.path={self.door},writable=on,num-queues={CORES}"]
        else:
            tool = next(p for p in ("/usr/libexec/virtiofsd", "/usr/lib/qemu/virtiofsd", shutil.which("virtiofsd")) if p and os.path.exists(p))
            self.args = [tool, f"--socket-path={self.door}", f"--shared-dir={path}", "--cache=auto", "--sandbox=none"]
        self.start()

    def start(self):
        if os.path.exists(self.door):
            os.remove(self.door)
        self.p = subprocess.Popen(self.args, stdout=open(self.log, "a"), stderr=subprocess.STDOUT)
        for _ in range(1000):
            if os.path.exists(self.door):
                return
            if self.p.poll() is not None:
                break
            time.sleep(0.01)
        with open(self.log) as f:
            sys.exit(f"{self.args}: it does not serve. {f.read()}")

    def end(self):
        self.p.kill()
        self.p.wait()

    def used(self):
        with open(f"/proc/{self.p.pid}/stat") as f:
            have = f.read().rsplit(")", 1)[1].split()
        return (int(have[11]) + int(have[12])) * 1000 / os.sysconf("SC_CLK_TCK")


def args(program, given, devices, line=LINE, more=()):
    a = [program, "-nodefaults", "-no-user-config", "-machine", "q35,memory-backend=ram", "-object", f"memory-backend-memfd,id=ram,size={MEMORY}M,share=on", "-accel", "kvm", "-smp", str(CORES), "-m", f"{MEMORY}M",
         "-cpu", "max,vmx=off,svm=off" if os.path.basename(program).startswith("qemu") else "host", "-display", "none", "-serial", "stdio", "-kernel", given[0], "-initrd", given[1], "-append", line, *more]
    for n, (door, device) in enumerate(devices):
        a += ["-chardev", f"socket,id=c{n},path={door}" + (",reconnect-ms=100" if "blk" in device else ""), "-device", f"{device},chardev=c{n}"]
    return a


class Orders:
    """Whoever gives the machine its orders."""
    def __init__(self, door):
        for _ in range(1000):
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(door)
                break
            except OSError:
                time.sleep(0.01)
        else:
            sys.exit("nobody takes orders")
        self.s = s.makefile("rw")
        self.s.readline()
        self.good("qmp_capabilities")

    def order(self, what, **a):
        self.s.write(json.dumps({"execute": what, "arguments": a}) + "\n")
        self.s.flush()
        while True:
            line = self.s.readline()
            if not line:
                return {"error": "it has gone"}
            got = json.loads(line)
            if "return" in got or "error" in got:
                return got

    def good(self, what, **a):
        got = self.order(what, **a)
        check(f"{what} is taken", "return" in got, str(got)) if "return" not in got else None
        return got["return"]

    def moved(self, to):
        self.good("migrate", uri=f"file:{to}")
        for _ in range(6000):
            got = self.good("query-migrate")
            if got.get("status") in ("completed", "failed"):
                return got
            time.sleep(0.01)
        sys.exit("the move does not end")


def over(m):
    m.type("touch /stop")
    bad = m.until(b"=over=\n")[1].decode(errors="replace")
    m.inside("rm -f /stop")
    return bad


def fine(said):
    return "=bad" not in said and "differ" not in said


def try_disk(program, given, at):
    name, qmp = disk.image(at, "raw"), ("-qmp", f"unix:{at}/qmp,server=on,wait=off")
    s = Serves(at, "disk", name)
    device = [(s.door, "vhost-user-blk-pci")]
    m = Machine(args(program, given, device, more=qmp))
    _, log = m.until(b"= up\n")
    o = Orders(f"{at}/qmp")
    got = m.inside("cat /sys/block/vda/size /sys/block/vda/queue/write_cache; ls /sys/block/vda/mq | wc -l; dmesg | grep vda")
    print(got)
    check("Linux sees the disk that another process serves", got.split()[0] == str((1 << 30) // 512), log.decode(errors="replace")[-3000:] + got + m.said)
    m.inside("mount /dev/vda /d")

    m.type(WRITES)
    for _ in range(100):
        time.sleep(0.02)
        o.good("stop")
        o.good("cont")
    bad = over(m)
    check("stopped 100 times, every file was read as it was written", fine(bad), bad + m.said)

    # Whoever serves is killed with work of the guest, and comes again.
    m.type(WRITES)
    for turn in range(10):
        time.sleep(0.3 + turn / 20)
        s.end()
        m.inside("echo")
        time.sleep(0.1)
        s.start()
    time.sleep(1)
    bad = over(m)
    check("who serves it was killed 10 times, and no write was lost nor came to another place", fine(bad), bad + m.said)
    disk.calm(m)

    for turn in range(10):
        m.inside("dd if=/dev/urandom of=/d/kept bs=64k count=20 2>/dev/null; md5sum </d/kept >/d/sum; sync")
        m.type(WRITES)
        time.sleep(0.3 + turn / 20)
        o.good("system_reset")
        m.until(b"= up\n")
        got = m.inside("mount /dev/vda /d && md5sum </d/kept | cmp - /d/sum && echo =the same=")
        check(f"begun again {turn + 1} times while it wrote: it is mounted, and what was safe is there", re.search(r"^=the same=$", got, re.M), got + m.said)

    # To another program, with who serves always the same.
    m.type(WRITES)
    for turn in range(5):
        time.sleep(0.5)
        got = o.moved(f"{at}/kept")
        check(f"the move {turn + 1} ended", got["status"] == "completed", str(got) + m.said)
        heard = m.heard
        m.end()
        m = Machine(args(program, given, device, more=(*qmp, "-incoming", f"file:{at}/kept")))
        m.heard = heard + m.heard
        o = Orders(f"{at}/qmp")
        for _ in range(1000):
            if o.good("query-status")["status"] == "running" or "return" in o.order("cont"):
                break
            time.sleep(0.01)
    time.sleep(1)
    bad = over(m)
    check("taken to 5 programs while it wrote, every file was read as it was written", fine(bad), bad + m.said)
    disk.calm(m)

    # One that neither answers nor goes. The shell does, and the machine does not begin again over somebody who writes.
    os.kill(s.p.pid, signal.SIGSTOP)
    m.type("(dd if=/dev/vda of=/dev/null bs=4k count=1 skip=100000 iflag=direct 2>/dev/null; echo =late $?=) &")
    t = time.monotonic()
    for _ in range(20):
        m.inside("echo; cat /proc/interrupts >/dev/null")
    check(f"with nobody who answers the shell does, 20 times in {(time.monotonic() - t) * 1000:.0f} ms", time.monotonic() - t < 2)
    t = time.monotonic()
    got = o.order("system_reset")
    status = o.good("query-status")
    print("system_reset:", got, status, f"after {time.monotonic() - t:.1f} s", m.said[-600:])
    check("it does not begin again while somebody may write", status["status"] != "running", str(status))
    os.kill(s.p.pid, signal.SIGCONT)
    m.end()
    disk.sound(at, name, "raw")
    s.end()


def try_folder(program, given, at):
    here = f"{at}/folder"
    os.makedirs(here)
    with open(f"{here}/from", "w") as f:
        f.write("of the host\n")
    s = Serves(at, "folder", here)
    m = Machine(args(program, given, [(s.door, "vhost-user-fs-pci,tag=here")], more=("-qmp", f"unix:{at}/qmp,server=on,wait=off")))
    m.until(b"= up\n")
    o = Orders(f"{at}/qmp")
    got = m.inside("mount -t virtiofs here /d && cat /d/from && echo of the guest >/d/to && sync && ls -la /d")
    check("the guest reads and writes in a folder of the host", "of the host" in got and open(f"{here}/to").read() == "of the guest\n", got + m.said)
    m.type(WRITES)
    for _ in range(100):
        time.sleep(0.02)
        o.good("stop")
        o.good("cont")
    bad = over(m)
    check("stopped 100 times, every file of the folder was read as it was written", fine(bad), bad + m.said)
    got = o.order("migrate", uri=f"file:{at}/kept")
    time.sleep(0.5)
    got = got if "error" in got else o.good("query-migrate")
    check("a machine with a folder says that it cannot be moved, and goes on", "return" not in got and got.get("status") != "completed" and m.inside("echo $((6*7))").strip() == "42", str(got))
    print(got)
    m.end()
    s.end()


def measure(kinds, given, at, turns, seconds):
    name = disk.image(at, "raw")
    s = Serves(at, "disk", name)
    def of(program, options):
        return lambda: Machine(args(program, given, [(s.door, "vhost-user-blk-pci" + options)], QUIET))
    # What the one that serves spends is the same for both, and is not in the figures.
    disk.measure({k: of(p, o) for k, (p, o) in kinds.items()}, turns, seconds, disk.RUNS)
    s.end()


def main():
    a = argparse.ArgumentParser()
    a.add_argument("program")
    a.add_argument("--turns", type=int, default=5)
    a.add_argument("--seconds", type=int, default=5)
    a = a.parse_args()
    with tempfile.TemporaryDirectory(dir="/var/tmp") as at:
        given = disk.system(at, ["virtiofs"])
        with open("/proc/cpuinfo") as f:
            print(re.search(r"model name\s*: (.*)", f.read())[1], "|", sh("qemu-system-x86_64", "--version").splitlines()[0])
        try_disk(a.program, given, at)
        try_folder(a.program, given, at)
        measure({"ours, q35": (a.program, ""), "QEMU q35": ("qemu-system-x86_64", "")}, given, at, a.turns, a.seconds)


if __name__ == "__main__":
    main()
