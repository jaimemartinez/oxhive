#!/usr/bin/env python3
"""Whether a node with a TPM opens its encrypted disks alone after a restart, and only with its recovery key if the TPM is cleared.

    packaging/trial/tpm.py --image FILE --package DEB --work DIR

It makes a test machine with a TPM made of software (swtpm), installs the package in it, and deletes it after. Needs KVM, swtpm,
genisoimage and a cloud image with systemd (Debian or Ubuntu), and in the machine the network, for what the package depends on."""
import argparse, os, shutil, subprocess, sys, time

CLOUD = """#cloud-config
write_files:
  - path: /etc/systemd/system/trial.service
    content: |
      [Unit]
      After=network-online.target
      Wants=network-online.target
      [Service]
      ExecStartPre=/bin/sh -c 'mkdir -p /mnt/trial; mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-label/cidata /mnt/trial'
      ExecStart=/usr/bin/python3 /mnt/trial/tpm_guest.py
      [Install]
      WantedBy=multi-user.target
runcmd:
  - systemctl daemon-reload
  - systemctl enable trial.service
  - systemctl start --no-block trial.service
"""


def run(*a, **k):
    return subprocess.run([str(x) for x in a], check=True, **k)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("image", "package", "work"):
        p.add_argument("--" + name, required=True)
    o = p.parse_args()
    image, here, work = os.path.realpath(o.image), os.path.dirname(os.path.realpath(__file__)), os.path.join(os.path.realpath(o.work), "tpm")
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work + "/iso")
    shutil.copy(o.package, work + "/iso/oxhive.deb")
    shutil.copy(here + "/tpm_guest.py", work + "/iso")
    os.chdir(work)
    open("iso/user-data", "w").write(CLOUD)
    open("iso/meta-data", "w").write("instance-id: tpm\nlocal-hostname: tpm-guest\n")
    run("genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata", "-joliet", "-rock", "iso")
    kind = "qcow2" if open(image, "rb").read(4) == b"QFI\xfb" else "raw"
    run("qemu-img", "create", "-q", "-f", "qcow2", "-b", image, "-F", kind, "disk.qcow2", "12G")
    open("serial.log", "w").close()
    good = True
    # Each start, and what the machine says when it has done its part. Before the third one, its TPM is another.
    for n, word in enumerate(("CHOSEN", "ALONE", "RECOVERED", "ALONE-AGAIN")):
        if n == 2:
            shutil.rmtree("tpm")
        os.makedirs("tpm", exist_ok=True)
        tpm = subprocess.Popen(["swtpm", "socket", "--tpm2", "--tpmstate", "dir=tpm", "--ctrl", "type=unixio,path=tpm.sock"])
        while not os.path.exists("tpm.sock"):
            time.sleep(0.1)
        qemu = subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-display", "none", "-nic", "user,model=virtio-net-pci",
                                 "-drive", "file=disk.qcow2,if=virtio", "-drive", "file=seed.iso,media=cdrom,readonly=on",
                                 "-chardev", "socket,id=t,path=tpm.sock", "-tpmdev", "emulator,id=tpm0,chardev=t", "-device", "tpm-crb,tpmdev=tpm0",
                                 "-chardev", "file,id=s,path=serial.log,append=on", "-serial", "chardev:s"])
        try:
            qemu.wait(1500)
        except subprocess.TimeoutExpired:
            print("it did not switch itself off")
        qemu.kill()
        qemu.wait()
        tpm.terminate()
        tpm.wait()
        if os.path.exists("tpm.sock"):
            os.remove("tpm.sock")
        said = open("serial.log", errors="replace").read()
        if f"TRIAL {word}\n" not in said.replace("\r", ""):
            print("it did not get to", word)
            good = False
            break
    said = open("serial.log", errors="replace").read().replace("\r", "")
    lines = [l for l in said.splitlines() if l.startswith("TRIAL")]
    print("\n".join(lines if good else said.splitlines()[-200:]))
    sys.exit(not good or any(l.startswith("TRIAL FAIL") for l in lines))


main()
