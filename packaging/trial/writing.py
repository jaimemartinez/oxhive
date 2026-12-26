#!/usr/bin/env python3
"""Whether a container with little memory that writes fast goes on, with the kernel of another system: what a kernel does with the
memory of what is not written yet changes between versions, and that of the computer of the trial is not the one of the product.

    packaging/trial/writing.py --image FILE --test PROGRAM --box PROGRAM --work DIR

PROGRAM are the test `real` of oxhive-box, built, and its module. It makes a test machine from the cloud image, with one more drive
for each file system, one of them with sectors of 4 KiB, and deletes it after. Needs KVM, genisoimage and, in the machine, the network. It takes
about half an hour. It ends with 1 if a container was ended (FAIL), and with 2 if the trial could not look (BROKE)."""
import argparse, os, shutil, subprocess, sys, time

CLOUD = """#cloud-config
runcmd:
  - [sh, -c, "mkdir -p /mnt/trial && mount -o ro /dev/disk/by-label/cidata /mnt/trial && systemd-run --unit trial bash /mnt/trial/writing_guest.sh"]
"""
SIZE = 8 << 30


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("image", "test", "box", "work"):
        p.add_argument("--" + name, required=True)
    p.add_argument("--memory", default="3072", help="MiB of the machine: a limit of the drive is kept as a part of it")
    p.add_argument("--compare", action="store_true", help="only compare the ways of holding back")
    o = p.parse_args()
    here = os.path.dirname(os.path.realpath(__file__))
    files = {"real": o.test, "box": o.box, "writing_guest.sh": here + "/writing_guest.sh", "writing.sh": here + "/../../crates/oxhive-box/tests/writing.sh"}
    files = {name: os.path.realpath(f) for name, f in files.items()}
    image, work = os.path.realpath(o.image), os.path.join(os.path.realpath(o.work), "writing")
    # Only what an earlier one left.
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work + "/iso")
    for name, f in files.items():
        shutil.copy(f, f"{work}/iso/{name}")
    if o.compare:
        open(work + "/iso/compare", "w").close()
    os.chdir(work)
    for name, text in (("user-data", CLOUD), ("meta-data", "instance-id: writing\nlocal-hostname: writing-guest\n")):
        with open("iso/" + name, "w") as f:
            f.write(text)
    subprocess.run(["genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata", "-joliet", "-rock", "iso"], check=True)
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", image, "-F", "qcow2", "disk.qcow2", "20G"], check=True)
    a = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", o.memory, "-display", "none", "-nic", "user,model=virtio-net-pci",
         "-serial", "file:console.log", "-serial", "file:trial.log", "-drive", "file=disk.qcow2,if=none,id=system,discard=unmap", "-device", "virtio-blk-pci,drive=system,bootindex=1",
         "-drive", "file=seed.iso,format=raw,readonly=on,if=none,id=seed", "-device", "ide-cd,bus=ide.0,drive=seed"]
    for name, more in (("large", ",logical_block_size=4096,physical_block_size=4096"), ("xfs", ""), ("btrfs", "")):
        with open(name + ".img", "wb") as f:
            f.truncate(SIZE)
        a += ["-drive", f"file={name}.img,format=raw,if=none,id=d-{name},discard=unmap", "-device", f"virtio-blk-pci,drive=d-{name},serial={name}{more}"]
    for name in ("console.log", "trial.log"):
        open(name, "w").close()

    def said(name="trial.log"):
        with open(name, errors="replace") as f:
            return f.read().replace("\r", "")

    qemu = subprocess.Popen(a)
    end, last, size, why = time.time() + 7800, time.time(), 0, "the machine ended before the trial"
    try:
        while qemu.poll() is None:
            now = os.path.getsize("trial.log")
            if now != size:
                size, last = now, time.time()
            if any(l in ("TRIAL DONE", "TRIAL END") for l in said().splitlines()):
                break
            if time.time() - last > (240 if size else 420) or time.time() > end:
                why = f"the machine has said nothing for {time.time() - last:.0f} s" if time.time() < end else "it did not end in two hours"
                break
            time.sleep(2)
    finally:
        qemu.kill()
        qemu.wait()
    lines = said().splitlines()
    print("\n".join(lines))
    if any(l.startswith("TRIAL BROKE") for l in lines) or "TRIAL DONE" not in lines:
        print("===== the end of its console =====", *said("console.log").splitlines()[-120:], sep="\n")
        print("BROKE", next((l for l in lines if l.startswith("TRIAL BROKE")), why))
        sys.exit(2)
    if bad := [l for l in lines if l.startswith("TRIAL FAIL")]:
        print("FAIL", *bad)
        sys.exit(1)
    print("good")


main()
