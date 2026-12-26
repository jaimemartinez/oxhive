#!/usr/bin/env python3
"""Whether the page tells how each kind of drive is, and one that begins to fail, with the real smartctl and the drives that QEMU
and the kernel can imitate: NVMe that says that it fails, SATA with its SMART turned off, SAS, RAID card, USB and SCSI.

    packaging/trial/smart.py --image FILE --package DEB --work DIR

It makes a test machine, installs the package in it, and deletes it after. Needs KVM, genisoimage and a cloud image of Debian or
Ubuntu with its whole kernel (`generic`, not `genericcloud`), and in the machine the network. It takes about half an hour. It ends with 1 if the page did not do
what it should, and with 2 (BROKE) if the trial could not look; then the picture of the screen is in DIR/smart/screen.png."""
import argparse, json, os, re, shutil, socket, subprocess, sys, time

CLOUD = """#cloud-config
write_files:
  - path: /etc/systemd/system/trial.service
    content: |
      [Unit]
      After=network-online.target
      Wants=network-online.target
      [Service]
      ExecStartPre=/bin/sh -c 'mkdir -p /mnt/trial; mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-label/cidata /mnt/trial'
      ExecStart=/usr/bin/python3 /mnt/trial/smart_guest.py
runcmd:
  - systemctl daemon-reload
  - systemctl start --no-block trial.service
"""
# How each one hangs from the machine. Without a name of QEMU where it can be, or it would be taken for one given by a hypervisor.
DRIVES = (("nvme", ["nvme,id=nvme,serial=NVME0001"]),
          ("sata", ["ide-hd,bus=ide.1,serial=SATA0001,model=EXAMPLE1000,rotation_rate=7200"]),
          ("sas", ["mptsas1068,id=sas", "scsi-hd,bus=sas.0,serial=SAS00001,vendor=EXAMPLE,product=SAS1000"]),
          ("raid", ["megasas,id=raid", "scsi-hd,bus=raid.0,serial=RAID0001,vendor=EXAMPLE,product=RAID1000"]),
          ("usb", ["qemu-xhci,id=xhci", "usb-storage,bus=xhci.0,id=usb,serial=USB00001"]))


def screen(qmp):
    """What the machine shows, for when it says nothing: a picture, and its letters if it is still in the mode of the firmware."""
    qmp("screendump", filename="screen.png", format="png")
    said = qmp("human-monitor-command", **{"command-line": "xp /2000hx 0xb8000"}).get("return", "")
    text = "".join(chr(int(x, 16) & 0x7F) for x in re.findall(r"0x([0-9a-f]{4})\b", said))
    return "\n".join(l for l in (re.sub(r"[^ -~]", " ", text[k:k + 80]).rstrip() for k in range(0, len(text), 80)) if l)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("image", "package", "work"):
        p.add_argument("--" + name, required=True)
    o = p.parse_args()
    image, here, work = os.path.realpath(o.image), os.path.dirname(os.path.realpath(__file__)), os.path.join(os.path.realpath(o.work), "smart")
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work + "/iso")
    shutil.copy(o.package, work + "/iso/oxhive.deb")
    for f in ("smart_guest.py", "drives.py"):
        shutil.copy(f"{here}/{f}", work + "/iso")
    os.chdir(work)
    with open("iso/user-data", "w") as f:
        f.write(CLOUD)
    with open("iso/meta-data", "w") as f:
        f.write("instance-id: smart\nlocal-hostname: smart-guest\n")
    subprocess.run(["genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata", "-joliet", "-rock", "iso"], check=True)
    with open(image, "rb") as f:
        kind = "qcow2" if f.read(4) == b"QFI\xfb" else "raw"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", image, "-F", kind, "disk.qcow2", "12G"], check=True)
    open("serial.log", "w").close()
    a = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-display", "none", "-nic", "user,model=virtio-net-pci",
         "-qmp", "unix:qmp.sock,server=on,wait=off", "-chardev", "file,id=s,path=serial.log,append=on", "-serial", "chardev:s",
         # The firmware looks for a system in one drive only: without this, in one of those that are empty.
         "-drive", "file=disk.qcow2,if=none,id=system", "-device", "virtio-blk-pci,drive=system,bootindex=1", "-drive", "file=seed.iso,format=raw,readonly=on,if=none,id=seed", "-device", "ide-cd,bus=ide.0,drive=seed"]
    for name, devices in DRIVES:
        with open(name + ".img", "wb") as f:
            f.truncate(64 << 20)
        a += ["-drive", f"file={name}.img,format=raw,if=none,id=d-{name}"]
        for d in devices[:-1]:
            a += ["-device", d]
        a += ["-device", f"{devices[-1]},drive=d-{name}"]
    qemu = subprocess.Popen(a)
    end, why, size, last = time.time() + 5400, "the machine ended before the trial", 0, time.time()
    try:
        s = socket.socket(socket.AF_UNIX)
        while qemu.poll() is None and s.connect_ex("qmp.sock"):
            time.sleep(0.1)
        talk = s.makefile("rw")
        talk.readline()

        def qmp(what, **args):
            talk.write(json.dumps({"execute": what, "arguments": args}) + "\n")
            talk.flush()
            while True:
                r = json.loads(talk.readline())
                if "return" in r or "error" in r:
                    return r

        qmp("qmp_capabilities")
        done, told = 0, 0
        while qemu.poll() is None:
            now = os.path.getsize("serial.log")
            if now != size:
                size, last = now, time.time()
            # One step may wait seven minutes for a drive to be looked at again.
            if time.time() - last > (900 if size else 300) or time.time() > end:
                why = f"the machine has said nothing for {time.time() - last:.0f} s" if time.time() < end else "it did not end in an hour and a half"
                print(f"The screen ({work}/screen.png):\n{screen(qmp)}", flush=True)
                break
            with open("serial.log", errors="replace") as f:
                whole = [l for l in f.read().replace("\r", "").splitlines(True) if l.startswith("TRIAL ") and l.endswith("\n")]
            # As it goes: if somebody cuts this, what was already seen is not lost.
            print("".join(whole[told:]), end="", flush=True)
            told, asks = len(whole), [l.split()[2:] for l in whole if l.startswith("TRIAL ASKS ")]
            for what, *value in asks[done:]:
                r = qmp("qom-set", path="/machine/peripheral/nvme", property="smart_critical_warning", value=int(value[0])) if what == "warning" else qmp("device_del", id="usb")
                print("asked:", what, *value, r, flush=True)
            done = len(asks)
            time.sleep(1)
    finally:
        qemu.kill()
        qemu.wait()
    with open("serial.log", errors="replace") as f:
        said = f.read().replace("\r", "")
    lines = [l for l in said.splitlines() if l.startswith("TRIAL")]
    good = "TRIAL DONE" in lines
    print("\n".join(lines[told:] if good else said.splitlines()[-200:]))
    if any(l.startswith("TRIAL FAIL") for l in lines):
        sys.exit(1)
    if not good:
        print("BROKE", why)
        sys.exit(2)


main()
