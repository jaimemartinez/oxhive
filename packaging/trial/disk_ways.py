#!/usr/bin/env python3
"""What a machine gets of its disks with each way of attending them in QEMU, taking turns in the same computer: fio inside a guest.

    packaging/trial/disk_ways.py IMAGE TURNS NAME=FOLDER...

FOLDER has the files of the packages of a QEMU, as `dpkg-deb -x` leaves them. IMAGE is a Debian for the cloud. In DISKS, "1 copy=SOCKET;3 copies=SOCKET" are
replicated disks that are in use for this, and in PIDS those of who serves them, whose processor also counts. FEW=1 does one turn of a few. Needs KVM and root, and it is
only for a computer that is thrown away after."""
import json, os, random, socket, statistics, subprocess, sys, time

WORK = "/var/tmp/disk-ways"
SECONDS = 5
# Name, of fio, and what is counted.
SHAPES = [
    ("read 4 KiB, 1 at once", "--rw=randread --bs=4k --iodepth=1 --numjobs=1"),
    ("read 4 KiB, 32 at once", "--rw=randread --bs=4k --iodepth=32 --numjobs=1"),
    ("read 4 KiB, 64 at once in 2 processors", "--rw=randread --bs=4k --iodepth=32 --numjobs=2"),
    ("read 1 MiB, 1 at once", "--rw=read --bs=1M --iodepth=1 --numjobs=1"),
    ("read 1 MiB, 8 at once", "--rw=read --bs=1M --iodepth=8 --numjobs=1"),
    ("write 4 KiB, 1 at once", "--rw=randwrite --bs=4k --iodepth=1 --numjobs=1"),
    ("write 4 KiB, 1 at once, each flushed", "--rw=randwrite --bs=4k --iodepth=1 --numjobs=1 --fdatasync=1"),
    ("write 4 KiB, 32 at once", "--rw=randwrite --bs=4k --iodepth=32 --numjobs=1"),
    ("write 1 MiB, 8 at once", "--rw=write --bs=1M --iodepth=8 --numjobs=1"),
]
# Of each way, how many threads for the disk (0 is the main one of QEMU, as today) and how it asks the kernel for a file.
FILES = [(0, "threads"), (1, "threads"), (2, "threads"), (0, "native"), (1, "native"), (2, "native"), (1, "io_uring"), (2, "io_uring")]
GUEST = """#!/bin/bash
# Runs what the computer below asks for, a line each time, and answers in one line.
exec 3<>/dev/virtio-ports/trial
echo ready >&3
while read -r -u 3 line; do
    echo "$(bash -c "$line" 2>/tmp/wrong | tr -d '\\n' || true) $(tail -c 300 /tmp/wrong | tr '\\n' ' ')" >&3
done
"""
UNIT = """[Unit]
After=local-fs.target
[Service]
ExecStart=/usr/local/sbin/trial-disks
[Install]
WantedBy=multi-user.target
"""


def must(*a, **more):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(a)}: {r.stdout.strip()[-3000:]}")
    return r.stdout.strip()


def prepare(image):
    """The image with fio and what answers."""
    raw, at = f"{WORK}/raw", f"{WORK}/mounted"
    must("qemu-img", "convert", "-O", "raw", image, raw)
    # A container sees no new partitions, so the first one is found by its place.
    table = json.loads(must("sfdisk", "-J", raw))["partitiontable"]
    root = max(table["partitions"], key=lambda p: p["size"])
    os.makedirs(at, exist_ok=True)
    loop = must("losetup", "-f", "--show", "-o", str(root["start"] * 512), "--sizelimit", str(root["size"] * 512), raw)
    must("mount", loop, at)
    try:
        for d in ("proc", "dev"):
            must("mount", "--bind", f"/{d}", f"{at}/{d}")
        kept = f"{at}/etc/resolv.conf"
        os.path.lexists(kept) and os.rename(kept, kept + ".kept")
        with open(kept, "w") as f:
            f.write(open("/etc/resolv.conf").read())
        must("chroot", at, "sh", "-c", "apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends fio")
        for path, text, mode in (("usr/local/sbin/trial-disks", GUEST, 0o755), ("etc/systemd/system/trial-disks.service", UNIT, 0o644)):
            with open(f"{at}/{path}", "w") as f:
                f.write(text)
            os.chmod(f"{at}/{path}", mode)
        must("chroot", at, "systemctl", "enable", "trial-disks")
        # Nothing of it is needed here, and it waits for a network that is not there.
        must("chroot", at, "sh", "-c", "touch /etc/cloud/cloud-init.disabled; systemctl mask systemd-networkd-wait-online apt-daily.timer apt-daily-upgrade.timer")
    finally:
        for d in ("dev", "proc", ""):
            subprocess.run(["umount", f"{at}/{d}"])
        must("losetup", "-d", loop)
    must("qemu-img", "convert", "-O", "qcow2", raw, f"{WORK}/system.qcow2")
    os.remove(raw)


def used(pids):
    t = 0
    for p in pids:
        v = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
        t += int(v[11]) + int(v[12])
    return t / os.sysconf("SC_CLK_TCK")


class Guest:
    def __init__(self, folder, disk, threads, aio, extra=()):
        """`disk` is a file or the options of a replicated one."""
        self.port = f"{WORK}/port"
        if os.path.exists(self.port):
            os.remove(self.port)
        opened = f"file.driver=file,file.filename={disk},file.aio={aio},file.auto-read-only=off,cache.direct=on" if aio else f"{disk},cache.direct=on"
        a = [f"{folder}/usr/bin/qemu-system-x86_64", "-L", f"{folder}/usr/share/qemu", "-L", "/usr/share/qemu", "-L", "/usr/share/seabios", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1536",
             "-nodefaults", "-display", "none", "-serial", f"file:{WORK}/serial",
             "-drive", f"if=none,id=system,format=qcow2,snapshot=on,file={WORK}/system.qcow2", "-device", "virtio-blk-pci,drive=system,bootindex=1",
             "-chardev", f"socket,id=port,path={self.port},server=on,wait=off", "-device", "virtio-serial-pci", "-device", "virtserialport,chardev=port,name=trial",
             "-drive", f"if=none,id=data,format=qcow2,{opened},discard=unmap,cache.no-flush=off,werror=stop,rerror=stop"]
        device = {"driver": "virtio-blk-pci", "drive": "data", "num-queues": 2, "serial": "data"}
        for i in range(threads):
            a += ["-object", f"iothread,id=io{i}"]
        if threads == 1:
            device["iothread"] = "io0"
        elif threads:
            device["iothread-vq-mapping"] = [{"iothread": f"io{i}"} for i in range(threads)]
        a += ["-device", json.dumps(device), *extra]
        self.p = subprocess.Popen(a, env={**os.environ, "QEMU_MODULE_DIR": f"{folder}/usr/lib/x86_64-linux-gnu/qemu"})
        self.s, self.kept, began = None, b"", time.monotonic()
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(self.port)
                break
            except OSError:
                self.alive(began)
                time.sleep(0.1)
        self.s.settimeout(5)
        while self.line(began) != "ready":
            pass
        self.dev = self.ask("readlink -f /dev/disk/by-id/virtio-data").strip()

    def alive(self, began, limit=300):
        if self.p.poll() is not None or time.monotonic() - began > limit:
            raise SystemExit(f"the machine does not answer: {self.p.poll()} {open(f'{WORK}/serial', errors='replace').read()[-3000:]}")

    def line(self, began):
        while b"\n" not in self.kept:
            try:
                more = self.s.recv(1 << 16)
                if not more:
                    time.sleep(0.2)
                self.kept += more
            except TimeoutError:
                pass
            self.alive(began)
        out, self.kept = self.kept.split(b"\n", 1)
        return out.decode()

    def ask(self, what):
        self.s.sendall(what.encode() + b"\n")
        return self.line(time.monotonic())

    def fio(self, how, pids):
        before, began = used(pids), time.monotonic()
        text = self.ask(f"fio --name=x --filename={self.dev} --size=1G --direct=1 --ioengine=libaio --time_based --runtime={SECONDS} --norandommap --group_reporting --output-format=json {how}")
        took, spent = time.monotonic() - began, used(pids) - before
        try:
            j = json.loads(text[: text.rindex("}") + 1])["jobs"][0]
        except ValueError:
            raise SystemExit(f"fio: {text[-1500:]}")
        if j["error"]:
            raise SystemExit(f"fio: error {j['error']}")
        done = j["read"]["total_ios"] + j["write"]["total_ios"]
        return j["read"]["iops"] + j["write"]["iops"], spent * 1e6 / max(done, 1), took

    def end(self):
        self.s.close()
        self.p.kill()
        self.p.wait()


def main(image, turns, *those):
    qemus = dict(t.split("=", 1) for t in those)
    os.makedirs(WORK, exist_ok=True)
    first = next(iter(qemus))
    for name, f in qemus.items():
        print(name, must(f"{f}/usr/bin/qemu-system-x86_64", "--version").split("\n")[0], flush=True)
    print(next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), os.cpu_count(), "processors", flush=True)
    prepare(image)
    img = f"{qemus[first]}/usr/bin/qemu-img"
    local = f"{WORK}/data.qcow2"
    must(img, "create", "-q", "-f", "qcow2", local, "4G")
    served = [int(p) for p in os.environ.get("PIDS", "").split()]
    ways = [("a file", first, local, threads, aio) for threads, aio in FILES]
    for what, at in (d.split("=", 1) for d in os.environ.get("DISKS", "").split(";") if d):
        disk = f"file.driver=nbd,file.server.type=unix,file.server.path={at},file.export={os.environ['SESSION']},file.reconnect-delay=300"
        # The disk is a little larger than what qcow2 says, which has its tables besides.
        must(img, "create", "-q", "-f", "qcow2", f"nbd+unix:///{os.environ['SESSION']}?socket={at}", "4G")
        ways += [(what, q, disk, threads, None) for q in qemus for threads in (0, 1, 2)]
    if os.environ.get("FEW"):
        turns, ways = 1, [w for w in ways if w[3] != 2 or w[4] == "native"]
    # What is read has to be there, and not be a hole.
    for what, disk, aio in {(w[0], w[2], "threads" if w[4] else None) for w in ways}:
        g = Guest(qemus[first], disk, 0, aio)
        said = g.ask(f"dd if=/dev/urandom of={g.dev} bs=1M count=1024 oflag=direct status=none && sync && echo filled")
        g.ask("sync")
        g.end()
        if "filled" not in said:
            raise SystemExit(f"{what} could not be filled: {said}")
    took = {}
    for turn in range(int(turns)):
        random.shuffle(ways)
        for what, q, disk, threads, aio in ways:
            g = Guest(qemus[q], disk, threads, aio)
            try:
                for name, how in SHAPES:
                    # The guest is in its QEMU, so its processor counts too: it does the same in every way.
                    speed, processor, _ = g.fio(how, [g.p.pid, *(served if aio is None else [])])
                    took.setdefault((name, what, q, threads, aio or "-"), []).append((speed, processor))
            finally:
                g.end()
        print(f"turn {turn + 1} is over", flush=True)
    middle = lambda v: f"{statistics.median(v):.0f} ({min(v):.0f} to {max(v):.0f})"
    for (name, what, q, threads, aio), v in sorted(took.items(), key=lambda t: (t[0][1], t[0][0], t[0][2:])):
        print("RESULT |", " | ".join([what, name, q, f"{threads} threads", aio, middle([x[0] for x in v]), middle([x[1] for x in v]) + " us"]))


if __name__ == "__main__":
    main(*sys.argv[1:])
