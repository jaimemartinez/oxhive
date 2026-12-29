#!/usr/bin/env python3
"""A server that loses its power while a machine is suspended or takes its memory back, or while its disks change.

    sudo python3 crates/oxhive-vm/tests/real/suspended_cut.py --throwaway FOLDER debian-13-generic-amd64.qcow2 memory|disks [--short]

FOLDER has `test`, the program with the tests of the library of oxhive-vm, and `oxhive-vm`, which they start. With --short, only one
cut in each drive and some of the tests: whether the trial itself works. The server is a virtual machine (packaging/trial/servers.py),
and its data is on drives that lose what they were not told to keep: one half of it, and the other all of it. A test gets to an
exact point and stays there, the power goes, and another looks at what is left.

`memory` (manager/memory.rs): the machine goes on where it was with the disks of that instant, or starts from its disks, and never
with a memory after which its guest has already run. Before that, all the tests of the memory run with the QEMU of that system.
`disks` (manager/hot/tests.rs): a disk is added, taken out and given to another machine. Each file is there once, of one machine, with
what its system was told that was kept, and whatever the person was told that was done is done. It ends with 1 if Oxhive did something
wrong (FAIL), and with 2 if the trial could not look (BROKE)."""
import os, re, shlex, sys, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, f"{HERE}/../../../../packaging/trial")
from servers import Disk, Failed, Servers, say, until

# What has to be there after each one is in the tests.
PARTS = {
    "memory": ("manager::memory::tests::", "held_until_the_power_goes", "after_the_power_is_back", ["suspended", "started", "poured", "spent", "awake"]),
    "disks": ("manager::hot::tests::", "held_with_its_disks_until_the_power_goes", "its_disks_after_the_power_is_back",
              [f"{p} {place}" for place in ("data", "a") for p in ("created", "added", "plugged", "unplugged", "detached", "written", "renamed", "given", "taken", "gave")]),
}
# Twice, because which part is lost is chosen by chance.
TURNS = 2
DRIVES = {"half": "ext4", "none": "xfs"}
ACCEL = ""
fails, broke = [], []


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    if not good:
        fails.append(" ".join(map(str, what))[:300])
    return good


def mount(a):
    # The system keeps things by itself after some seconds. Not here: only what somebody asked for counts.
    a.sh("sysctl -qw vm.dirty_expire_centisecs=360000 vm.dirty_writeback_centisecs=0; modprobe xfs; sysctl -qw fs.xfs.xfssyncd_centisecs=720000")
    for name, system in DRIVES.items():
        a.sh(f"mkdir -p /data/{name} && mount {'-o commit=3600' if system == 'ext4' else ''} /dev/disk/by-id/virtio-{name} /data/{name}", 120)


def lost(drive):
    """How many blocks each cut has lost of it."""
    return [int(n) for n in re.findall(r"^power cut: (\d+) blocks", drive.says(), re.M)]


def test(name, folder, cut):
    return ours(f"/data/{folder}", f"--exact --ignored --nocapture {name}", f"OXHIVE_CUT={shlex.quote(cut)}")


def ours(folder, args, more=""):
    # Not root, as the product. The tests look for oxhive-vm beside them.
    return f"runuser -u trial -- env TMPDIR={folder} {ACCEL} {more} /opt/trial/test {args}"


def one(a, drive, part, point):
    where, hold, after, _ = PARTS[part]
    what = f"{point}, on the drive that keeps {drive.name}"
    a.sh("systemctl reset-failed held 2>/dev/null; rm -f /root/held.log; "
         f"systemd-run -q --unit=held -p StandardOutput=file:/root/held.log -p StandardError=inherit {test(where + hold, drive.name, point)}")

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
    code, text = a.run(test(where + after, drive.name, said), 300)
    if check(code == 0 and "1 passed" in text, what, *(re.findall(r"suspended: .*|the machine has .*", text) or [""])[:1]):
        return
    say(f"{code}\n{text[-4000:]}")
    # What it left does not count for the next one.
    a.run(f"pkill -9 qemu-system; rm -rf /data/{drive.name}/oxhive-lab-*")


def trial(folder, image, part, short):
    global ACCEL
    drives = [Disk("8G", name="half", forgets=0.5), Disk("8G", name="none", forgets=0.0)]
    with Servers(["a"], image=image, disks={"a": drives}) as s:
        a = s["a"]
        a.packages("qemu-system-x86", "qemu-utils", "ovmf", "swtpm", "xfsprogs")
        a.sh("mkdir -p /opt/trial && useradd -m trial && usermod -aG kvm trial")
        for program in ("test", "oxhive-vm"):
            a.put(f"{folder}/{program}", f"/opt/trial/{program}")
        version = a.sh("chmod 755 /opt/trial/*; qemu-system-x86_64 --version | head -1").strip()
        ACCEL = "OXHIVE_TEST_ACCEL=kvm" if a.kvm else ""
        say("the server:", a.sh("uname -r"), version, "KVM inside:", a.kvm)
        where, hold, after, points = PARTS[part]
        if not all(f"{where}{n}: test" in a.sh(f"/opt/trial/test --list --ignored {where}") for n in (hold, after)):
            raise SystemExit("the program does not have the tests that this needs")
        for name, system in DRIVES.items():
            a.sh(f"mkfs.{system} -q /dev/disk/by-id/virtio-{name}", 120)
        mount(a)
        for name in DRIVES:
            a.sh(f"chown trial: /data/{name} && fallocate -l 2M /data/{name}/apart && sync")
        if part == "memory":
            code, text = a.run(ours("/var/tmp", f"--test-threads 2 {where + 'does_not' if short else 'manager::memory::'}"), 2400)
            ran = re.search(r"(\d+) passed; (\d+) failed", text)
            if not ran or ran[1] == "0" and ran[2] == "0":
                broke.append(f"the tests of the memory did not get to the end: {code} {text[-1500:]}")
            elif not check(code == 0, f"all the tests of the memory with {version}:", ran[0]):
                say(text[-6000:])
        for turn in range(1 if short else TURNS):
            for i, drive in enumerate(drives):
                for point in [points[-1 - i]] if short else points:
                    try:
                        one(a, drive, part, point)
                    except (Failed, SystemExit) as e:
                        # The rest can still be looked at, from a server that has just started.
                        say("BROKE", e)
                        broke.append(f"{point}, on the drive that keeps {drive.name}: {str(e)[-1500:]}")
                        if a.on:
                            a.cut_power()
                        a.start()
                        mount(a)
                        a.sh(f"rm -rf /data/{drive.name}/oxhive-lab-*")


if __name__ == "__main__":
    short = sys.argv[5:] == ["--short"]
    if len(sys.argv) != 5 + short or sys.argv[1] != "--throwaway" or sys.argv[4] not in PARTS:
        sys.exit(__doc__)
    try:
        trial(*sys.argv[2:5], short)
    except BaseException as e:
        traceback.print_exc()
        broke.append(repr(e)[:1500])
    for kind, those in (("FAIL", fails), ("BROKE", broke)):
        for x in those:
            print(kind, x)
    say(f"{len(fails)} FAIL, {len(broke)} BROKE")
    sys.exit(1 if fails else 2 if broke else 0)
