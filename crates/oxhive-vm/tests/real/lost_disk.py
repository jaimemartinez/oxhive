"""What a QEMU does after it could not open a disk again: python3 lost_disk.py [QEMU...]

The header of the disk, or of the file below it, is damaged just before the first `cont` of a machine that
arrived, and put right afterwards. `require_drivers` (manager.rs) rests on what this checks, and it is expected that:
- QEMU itself answers the first `cont` with an error, and it can be seen that the disk is lost.
- If it accepts a second one, which starts the guest without its disk, the loss can still be seen. So whoever did not
  hear the first answer can look, and no QEMU that lost a disk is asked again.
- It cannot be given its disk back. If one day it can, there is no need to end it.
OXHIVE_TEST_ACCEL=kvm if there is KVM.

And what giving the machine back rests on (`Woke::Never` in migrate.rs), with three disks and the second one damaged: the
target changes no byte of any of them, also of the one that it had opened well, neither before it is ended nor as it ends, by
force or in order. The source is refused if it asks too soon, loses no disk for it, and then goes on with the same memory.

It ends with 1 if something is not as expected (FAIL), and with 2 if it could not be looked at (BROKE)."""
import hashlib, json, os, socket, subprocess, sys, tempfile, time

QEMU = sys.argv[1:] or ["qemu-system-x86_64"]
ACCEL = os.environ.get("OXHIVE_TEST_ACCEL", "tcg")
LATE = [{"capability": "late-block-activate", "state": True}]


class Refused(Exception):
    pass


class Fail(Exception):
    pass


def check(good, what):
    if not good:
        raise Fail(what)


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

    def refused(self, cmd):
        """The error with which QEMU itself answers. None if it accepts, and a QEMU that ends without a word is no answer."""
        try:
            self(cmd)
        except Refused as e:
            return str(e)
        except OSError as e:
            raise Fail(f"{cmd}: QEMU gave no answer: {e}")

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
        first = target.refused("cont")
        head(below if which == "below" else top, b"QFI\xfb")
        lost = look()
        print(f"{which}: first cont: {first}. Then: {lost}")
        check(first, "the first cont was accepted with a disk that cannot be opened")
        check("is ejected" in (lost or ""), "it is not seen that the disk is lost")
        if which == "back":
            again = {"driver": "qcow2", "node-name": "top", "file": {"driver": "file", "filename": top}}
            why = target.tried("blockdev-reopen", options=[again])
            print("  given back:", why or "yes")
            check(why, "the disk can be given back: see whether the QEMU still has to be ended")
            return
        # What makes the look necessary. If a QEMU refuses it one day, so much the better.
        second = target.refused("cont")
        print("  second cont:", second or "accepted, and the guest is " + target("query-status")["status"])
        check("is ejected" in (look() or ""), "after a second cont it is no longer seen that the disk is lost")
    finally:
        for m in all:
            m.end()


# Counts at 0x8000, for ever: what a guest that goes on has, and one that starts again has not.
COUNTER = bytes.fromhex("fa31c08ed866c706008000000000" "66ff060080" "ebf9").ljust(510, b"\0") + b"\x55\xaa"


def count(m):
    return int(m("human-monitor-command", **{"command-line": "xp /1wx 0x8000"}).split("0x")[-1], 16)


def given_back(folder, by_force):
    files = [f"{folder}/{by_force}-{i}.qcow2" for i in range(3)]
    boot = f"{folder}/boot.raw"
    with open(boot, "wb") as f:
        f.write(COUNTER)
    drives = []
    for i, f in enumerate(files):
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", f, "64M"], check=True)
        # Something of each one, that has to be there at the end.
        subprocess.run(["qemu-io", "-f", "qcow2", "-c", f"write -P {i + 1} 1M 1M", *(["-c", f"write -s {boot} 0 512"] if i == 0 else []), f], check=True, stdout=subprocess.DEVNULL)
        drives += ["-drive", f"if=none,id=disk{i},format=qcow2,node-name=top{i},file.auto-read-only=off,discard=unmap,werror=stop,rerror=stop,file={f}", "-device", f"virtio-blk-pci,drive=disk{i}" + (",bootindex=1" if i == 0 else "")]
    everything = lambda: [hashlib.sha256(open(f, "rb").read()).hexdigest() for f in files]
    all = []
    try:
        all.append(source := Machine(folder, f"{by_force}-a", drives))
        source("cont")
        end = time.time() + 30
        while count(source) < 1000:
            assert time.time() < end, "the guest does not count"
            time.sleep(0.1)
        all.append(target := Machine(folder, f"{by_force}-b", drives, "-incoming", "defer"))
        for m in all:
            m("migrate-set-capabilities", capabilities=LATE)
        target("migrate-incoming", uri=f"unix:{folder}/{by_force}")
        source("migrate", uri=f"unix:{folder}/{by_force}")
        while (how := source("query-migrate").get("status")) != "completed":
            assert how != "failed", "the memory did not arrive"
            time.sleep(0.02)
        while target("query-status")["status"] == "inmigrate":
            time.sleep(0.02)
        had, number = everything(), count(source)
        head(files[1], b"XXXX")
        check(why := target.refused("cont"), "the target runs without a disk")
        check((how := target("query-status")["status"]) != "running", f"after refusing it, the target is {how}")
        head(files[1], b"QFI\xfb")
        check(everything() == had, "the target changed a disk before it was ended")
        check(early := source.refused("cont"), "the source goes on with the QEMU of the target still there")
        check(source("query-status")["status"] != "running", "the source was refused, and it runs")
        check(source.tried("query-named-block-nodes", flat=True) is None, "the source lost a disk by asking too soon")
        check(everything() == had, "asking too soon changed a disk")
        if by_force:
            target.end()
        else:
            target("quit")
            target.p.wait(30)
        check(everything() == had, "the target changed a disk as it ended")
        why_not = source.refused("cont")
        check(why_not is None and source("query-status")["status"] == "running", f"the source does not go on: {why_not}")
        check(count(source) >= number, "it is not the memory that it had")
        source("human-monitor-command", **{"command-line": 'qemu-io disk1 "write -P 9 2M 1M"'})
        now = count(source)
        time.sleep(0.5)
        check(count(source) > now, "the guest does not go on")
        source("quit")
        source.p.wait(30)
        for i, f in enumerate(files):
            check(subprocess.run(["qemu-img", "check", "-q", f]).returncode == 0, f"disk {i} is damaged")
            for c in [f"read -P {i + 1} 1M 1M"] + (["read -P 9 2M 1M"] if i == 1 else []):
                out = subprocess.run(["qemu-io", "-f", "qcow2", "-c", c, f], check=True, capture_output=True, text=True).stdout
                check("verification failed" not in out, f"disk {i} does not have what was written: {out}")
        print(f"given back, the target ended {'by force' if by_force else 'in order'}: {why}. No byte changed in {len(files)} disks. Too soon: {early}. The guest went on from {number}")
    finally:
        for m in all:
            m.end()


with tempfile.TemporaryDirectory(prefix="lost") as folder:
    print(subprocess.run([*QEMU, "--version"], capture_output=True, text=True, check=True).stdout.splitlines()[0])
    bad = {"FAIL": [], "BROKE": []}
    for name, trial in [(w, lambda w=w: case(folder, w)) for w in ("top", "below", "back")] + [(f"given back, {'by force' if f else 'in order'}", lambda f=f: given_back(folder, f)) for f in (True, False)]:
        try:
            trial()
            print(f"ok: {name}")
        except Exception as e:
            bad["FAIL" if isinstance(e, Fail) else "BROKE"].append(f"{name}: {e if isinstance(e, Fail) else repr(e)}")
    for kind, all in bad.items():
        print(f"{len(all)} {kind}", *(f"{kind}: {x}" for x in all), sep="\n")
sys.exit(1 if bad["FAIL"] else 2 if bad["BROKE"] else 0)
