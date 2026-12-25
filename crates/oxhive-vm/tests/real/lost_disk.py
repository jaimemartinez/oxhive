"""What a QEMU does after it could not open a disk again: python3 lost_disk.py [QEMU...]

The header of the disk, or of the file below it, is damaged just before the first `cont` of a machine that
arrived, and put right afterwards. `require_drivers` (manager.rs) rests on what this checks. It also says whether
that QEMU can be given its disk back, which is only looked at. OXHIVE_TEST_ACCEL=kvm if there is KVM."""
import json, os, socket, subprocess, sys, tempfile, time

QEMU = sys.argv[1:] or ["qemu-system-x86_64"]
ACCEL = os.environ.get("OXHIVE_TEST_ACCEL", "tcg")
LATE = [{"capability": "late-block-activate", "state": True}]


class Refused(Exception):
    pass


class Machine:
    def __init__(self, folder, name, drive, *extra):
        path = f"{folder}/{name}.sock"
        self.log = open(f"{folder}/{name}.log", "w+")
        self.p = subprocess.Popen([*QEMU, "-machine", "q35", "-accel", ACCEL, "-m", "64", "-nodefaults", "-display", "none", "-S",
                                   "-qmp", f"unix:{path},server=on,wait=off", *drive, *extra], stderr=self.log)
        for _ in range(200):
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.settimeout(30)
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.05)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, cmd, **args):
        self.f.write(json.dumps({"execute": cmd, "arguments": args}) + "\n")
        self.f.flush()
        while line := self.f.readline():
            r = json.loads(line)
            if "return" in r:
                return r["return"]
            if "error" in r:
                raise Refused(r["error"]["desc"])
        raise ConnectionError("QEMU ended")

    def tried(self, cmd, **args):
        try:
            self(cmd, **args)
        except (Refused, OSError) as e:
            return str(e)

    def end(self):
        self.p.kill()
        self.p.wait()


def head(path, what):
    with open(path, "r+b") as f:
        f.write(what)


def case(folder, which):
    below, top = f"{folder}/{which}-below.qcow2", f"{folder}/{which}-top.qcow2"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", below, "1G"], check=True)
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", below, top], check=True)
    drive = ["-drive", f"if=none,id=disk0,format=qcow2,node-name=top,werror=stop,rerror=stop,file={top}", "-device", "virtio-blk-pci,drive=disk0"]
    all = []
    try:
        all.append(source := Machine(folder, f"{which}-a", drive))
        source("cont")
        all.append(target := Machine(folder, f"{which}-b", drive, "-incoming", "defer"))
        for m in all:
            m("migrate-set-capabilities", capabilities=LATE)
        target("migrate-incoming", uri=f"unix:{folder}/{which}")
        source("migrate", uri=f"unix:{folder}/{which}")
        while (how := source("query-migrate").get("status")) != "completed":
            assert how != "failed", "the memory did not arrive"
            time.sleep(0.02)
        while target("query-status")["status"] == "inmigrate":
            time.sleep(0.02)
        look = lambda: target.tried("query-named-block-nodes", flat=True)
        assert look() is None, "nothing is wrong yet"
        head(below if which == "below" else top, b"XXXX")
        first = target.tried("cont")
        head(below if which == "below" else top, b"QFI\xfb")
        lost = look()
        print(f"{which}: first cont: {first}. Then: {lost}")
        assert first and "is ejected" in (lost or ""), "it is not seen that the disk is lost"
        if which == "back":
            again = {"driver": "qcow2", "node-name": "top", "file": {"driver": "file", "filename": top}}
            print("  given back:", target.tried("blockdev-reopen", options=[again]) or "yes")
            return
        # What makes the look necessary. If a QEMU refuses it one day, so much the better.
        print("  second cont:", target.tried("cont") or "accepted, and the guest is " + target("query-status")["status"])
    finally:
        for m in all:
            m.end()


with tempfile.TemporaryDirectory(prefix="lost") as folder:
    print(subprocess.run([*QEMU, "--version"], capture_output=True, text=True, check=True).stdout.splitlines()[0])
    for which in ("top", "below", "back"):
        case(folder, which)
