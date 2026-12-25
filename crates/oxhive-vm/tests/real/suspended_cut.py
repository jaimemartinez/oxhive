#!/usr/bin/env python3
"""A server that loses its power while a machine is suspended, or while it takes its memory back.

    sudo python3 crates/oxhive-vm/tests/real/suspended_cut.py --throwaway TEST debian-13-generic-amd64.qcow2

TEST is the program with the tests of the library of oxhive-vm. The server is a virtual machine (packaging/trial/servers.py),
and its data is on drives that lose what they were not told to keep: one half of it, and the other all of it. A test of
manager/memory.rs gets to an exact point and stays there, the power goes, and another looks at what is left: the machine goes on where it was
with the disks of that instant, or starts from its disks, and never with a memory after which its guest has already run.
Before that, all the tests of the memory run with the QEMU of that system. It ends with 1 if Oxhive did something
wrong (FAIL), and with 2 if the trial could not look (BROKE)."""
import os, re, shlex, sys, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, f"{HERE}/../../../../packaging/trial")
from servers import Disk, Servers, say, until

POINTS = ["suspended", "started", "poured", "spent", "awake"]
# What has to be there after each one is in the test. Twice, because which part is lost is chosen by chance.
TURNS = 2
DRIVES = {"half": "ext4", "none": "xfs"}
TESTS = "manager::memory::tests::"
fails, broke = [], []


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    if not good:
        fails.append(" ".join(map(str, what))[:300])
    return good


def mount(a):
    for name in DRIVES:
        a.sh(f"mkdir -p /data/{name} && mount /dev/disk/by-id/virtio-{name} /data/{name}", 120)


def lost(drive):
    """How many blocks each cut has lost of it."""
    return [int(n) for n in re.findall(r"^power cut: (\d+) blocks", drive.says(), re.M)]


def test(name, folder, cut):
    return f"env TMPDIR=/data/{folder} OXHIVE_CUT={shlex.quote(cut)} /root/test --exact --ignored --nocapture {TESTS}{name}"


def one(a, drive, point):
    what = f"{point}, on the drive that keeps {drive.name}"
    a.sh("systemctl reset-failed held 2>/dev/null; rm -f /root/held.log; "
         f"systemd-run -q --unit=held -p StandardOutput=file:/root/held.log -p StandardError=inherit {test('held_until_the_power_goes', drive.name, point)}")

    def held():
        text = a.sh("cat /root/held.log 2>/dev/null; true")
        # The harness may write the name of the test in the same line.
        if m := re.search(r"HELD (\w+ \d+ /\S+)", text):
            return m[1]
        if a.run("systemctl is-active held")[1].strip() not in ("active", "activating"):
            raise SystemExit(f"{what}: the machine did not get there:\n{text[-3000:]}")
    said = until(f"{what}: the machine is there", held, 300)
    # In the memory of the drive, so that every cut has something to lose.
    a.sh(f"dd if=/dev/urandom of=/data/{drive.name}/apart bs=4k count=500 oflag=direct conv=notrunc status=none")
    cuts = len(lost(drive))
    a.cut_power()
    a.start()
    now = lost(drive)
    if len(now) != cuts + 1 or not now[-1]:
        broke.append(f"{what}: the drive lost nothing, so the cut proves nothing: {now}")
    mount(a)
    code, text = a.run(test("after_the_power_is_back", drive.name, said), 300)
    if check(code == 0 and "1 passed" in text, what, *(re.findall(r"suspended: .*", text) or [""])[:1]):
        return
    say(f"{code}\n{text[-4000:]}")
    # What it left does not count for the next one.
    a.run(f"pkill -9 qemu-system; rm -rf /data/{drive.name}/oxhive-lab-*")


def trial(program, image):
    drives = [Disk("8G", name="half", forgets=0.5), Disk("8G", name="none", forgets=0.0)]
    with Servers(["a"], image=image, disks={"a": drives}) as s:
        a = s["a"]
        a.packages("qemu-system-x86", "qemu-utils", "xfsprogs")
        a.put(program, "/root/test")
        version = a.sh("chmod 755 /root/test; qemu-system-x86_64 --version | head -1")
        say("the server:", a.sh("uname -r"), version, "KVM inside:", a.kvm)
        if a.sh(f"/root/test --list --ignored {TESTS}").count(": test") < 2:
            raise SystemExit("the program does not have the tests that this needs")
        for name, system in DRIVES.items():
            a.sh(f"mkfs.{system} -q /dev/disk/by-id/virtio-{name}", 120)
        mount(a)
        for name in DRIVES:
            a.sh(f"fallocate -l 2M /data/{name}/apart && sync")
        code, text = a.run("env TMPDIR=/var/tmp /root/test --test-threads 2 manager::memory::", 2400)
        ran = re.search(r"(\d+) passed; (\d+) failed", text)
        if not ran or ran[1] == "0" and ran[2] == "0":
            broke.append(f"the tests of the memory did not get to the end: {code} {text[-1500:]}")
        elif not check(code == 0, f"all the tests of the memory with {version}:", ran[0]):
            say(text[-6000:])
        for turn in range(TURNS):
            for drive in drives:
                for point in POINTS:
                    one(a, drive, point)


if __name__ == "__main__":
    if len(sys.argv) != 4 or sys.argv[1] != "--throwaway":
        sys.exit(__doc__)
    try:
        trial(*sys.argv[2:])
    except BaseException as e:
        traceback.print_exc()
        broke.append(repr(e)[:1500])
    for kind, those in (("FAIL", fails), ("BROKE", broke)):
        for x in those:
            print(kind, x)
    say(f"{len(fails)} FAIL, {len(broke)} BROKE")
    sys.exit(1 if fails else 2 if broke else 0)
