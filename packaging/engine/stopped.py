#!/usr/bin/env python3
"""A guest that fills its disk while the disk of the node has no room, with `werror=stop`: the machine stops, is told to go on without more room and stops again with the same request, goes to another program with it waiting, gets
room little by little, and at the end the guest has seen no error and reads all that it wrote. In our engine and in Debian's QEMU, with each controller.

    packaging/engine/stopped.py PROGRAM [CONTROLLER...]

It runs as root in a container that is thrown away (WHAT=stopped firmware.sh), with KVM. It goes on after something that does not do what it should, and ends badly. A disk that cannot be read is not tried here."""
import json, os, socket, subprocess, sys, tempfile, threading, time
import firmware
from firmware import ok
from small import LINE, Machine, system
from tpm import QEMU, with_modules

HERE = os.path.dirname(os.path.abspath(__file__))
# What the guest writes, the room that there is at first and what is added each time, in MiB.
WRITES, ROOM, MORE = 64, 16, 8
# Its machine, its devices, its drivers and the name of the disk.
CONTROLLERS = {
    "ahci": ("q35", ["ide-hd,drive=d,bus=ide.0"], ["ahci", "sd_mod"], "sda"),
    "virtio-blk": ("q35", ["virtio-blk-pci,drive=d"], ["virtio_pci", "virtio_blk"], "vda"),
    "am53c974": ("pc", ["am53c974,id=c", "scsi-hd,drive=d,bus=c.0"], ["am53c974", "sd_mod"], "sda"),
    "pvscsi": ("q35", ["pvscsi,id=c", "scsi-hd,drive=d,bus=c.0"], ["vmw_pvscsi", "sd_mod"], "sda"),
}
USUAL = ["ahci", "virtio-blk"]


class Orders:
    """The orders to a program, and what it tells by itself."""

    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        for _ in range(1000):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.01)
        self.f, self.bell = self.s.makefile("rw"), threading.Condition()
        self.events, self.answers = [], []
        self.f.readline()
        threading.Thread(target=self.listen, daemon=True).start()
        self("qmp_capabilities")

    def listen(self):
        try:
            for l in self.f:
                said = json.loads(l)
                with self.bell:
                    (self.events if "event" in said else self.answers).append(said)
                    self.bell.notify_all()
        except (OSError, ValueError):
            pass

    def __call__(self, what, **about):
        self.f.write(json.dumps({"execute": what, "arguments": about}) + "\n")
        self.f.flush()
        with self.bell:
            if not self.bell.wait_for(lambda: self.answers, 60):
                sys.exit(f"{what}: no answer in 60 s")
            said = self.answers.pop(0)
        if "error" in said:
            sys.exit(f"{what}: {said['error']}")
        return said["return"]

    def take(self, name):
        """How many of those there have been since the last time."""
        with self.bell:
            n = sum(e["event"] == name for e in self.events)
            self.events = [e for e in self.events if e["event"] != name]
            return n


def room(at, mib, first=False):
    subprocess.run(["mount", "-t", "tmpfs", "-o", f"size={mib}m", "tmpfs", at] if first else ["mount", "-o", f"remount,size={mib}m", at], check=True)


def moves(begin, m, orders, file):
    orders("migrate", uri=f"file:{file}")
    for _ in range(1200):
        now = orders("query-migrate")
        if now.get("status") in ("completed", "failed"):
            break
        time.sleep(0.05)
    if now.get("status") != "completed":
        sys.exit(f"it did not go to the file: {now}")
    orders("quit")
    m.p.wait(20)
    if b"=end=" in m.heard:
        sys.exit("the guest had ended before it was moved")
    n, others = begin(["-incoming", f"file:{file}"])
    for _ in range(600):
        now = others("query-status")
        if now["status"] != "inmigrate":
            break
        time.sleep(0.05)
    os.unlink(file)
    return n, others, now["status"]


def one(program, who, at, name, kernel, disk):
    machine, devices, _, node = CONTROLLERS[name]
    said = f"{who} {name}"
    # What the other one does not do well is only said.
    must = ok if who == "ours" else lambda good, what: print("QEMU:", "well," if good else "NOT WELL,", what, flush=True)
    small = f"{at}/{who}-{name}"
    os.makedirs(small)
    room(small, ROOM, True)
    with open(f"{small}/disk", "wb") as f:
        f.truncate((WRITES + 16) << 20)
    count = 0

    def begin(more=()):
        nonlocal count
        count += 1
        path = f"{at}/{who}-{name}-{count}.qmp"
        args = [program, "-machine", machine, "-accel", "kvm", "-cpu", "host", "-m", "512", "-smp", "2", "-nodefaults", "-display", "none", "-serial", "stdio", "-kernel", kernel, "-initrd", disk, "-append", LINE.replace(" panic=1", ""),
                "-drive", f"if=none,id=d,file={small}/disk,format=raw,werror=stop,rerror=stop", "-qmp", f"unix:{path},server=on,wait=off", *more]
        for d in devices:
            args += ["-device", d]
        return Machine(args), Orders(path)

    m, orders = begin()
    try:
        m.until(b"= up\n")
        print(m.inside(f"for f in /m/*; do insmod $f; done; for n in $(seq 100); do [ -b /dev/{node} ] && break; sleep 0.1; done; ls -l /dev/{node}").strip()[-300:])
        m.type(f"stopped-disk /dev/{node} {WRITES}; echo =end=")
        stops = errors = 0
        has, moved, limit = ROOM, False, time.monotonic() + 300
        while time.monotonic() < limit:
            with m.bell:
                if b"=end=" in m.heard:
                    break
                if m.ended:
                    sys.exit(f"the program ended: {m.said}")
            errors += orders.take("BLOCK_IO_ERROR")
            if not orders.take("STOP"):
                time.sleep(0.02)
                continue
            stops += 1
            # The first time it goes on with the same room. The second one it goes on in another program, with the request waiting, and that one has no more room yet either.
            if stops == 2:
                m, orders, how = moves(begin, m, orders, f"{at}/{who}-{name}.machine")
                moved = True
                # It does not run before somebody says so, and says why.
                must(how == "io-error", f"{said}: in the other program it is {how}")
                if orders("query-status")["running"]:
                    continue
            elif stops > 3:
                has += MORE
                room(small, has)
            if stops == 4:
                # Somebody stops it, as they do not know that it is stopped already.
                orders("stop")
                orders.take("STOP")
            orders("cont")
        out = m.until(b"=end=\n", 5)[1].decode(errors="replace").strip()
        errors += orders.take("BLOCK_IO_ERROR")
        must(stops > 4 and moved, f"{said}: it stopped {stops} times, with {errors} errors told, and went to another program: {moved}")
        must("errors 0, words that are not right 0" in out, f"{said}: {out[-600:]}")
        late = m.inside("dmesg | grep -iE 'i/o error|(^|[^p])reset|timed? ?out|abort' | tail -5").strip()
        must(not late, f"{said}: the kernel of the guest complains of nothing: {late}")
    finally:
        m.p.kill()
        m.p.wait()
        time.sleep(0.2)
        subprocess.run(["umount", "-l", small])


def main():
    program, which = sys.argv[1], sys.argv[2:] or USUAL
    at = tempfile.mkdtemp(dir="/dev/shm")
    kernel, disk = system(at)

    def tools(folder):
        os.makedirs(f"{folder}/bin")
        subprocess.run(["gcc", "-static", "-O2", "-Wall", "-Werror", "-o", f"{folder}/bin/stopped-disk", f"{HERE}/stopped-disk.c"], check=True)

    disk = with_modules(at, disk, sorted({d for w in which for d in CONTROLLERS[w][2]}), tools)
    for name in which:
        for who, bin in (("qemu", QEMU), ("ours", program)):
            try:
                one(bin, who, at, name, kernel, disk)
            except (SystemExit, OSError, subprocess.SubprocessError) as e:
                if who == "ours":
                    ok(False, f"{who} {name}: {e}")
                else:
                    print(f"QEMU {name}: {e}", flush=True)
    sys.exit(firmware.bad and f"{firmware.bad} did not do what they should")


if __name__ == "__main__":
    main()
