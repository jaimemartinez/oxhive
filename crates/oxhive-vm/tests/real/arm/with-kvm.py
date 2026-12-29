#!/usr/bin/env python3
"""A node that is ARM itself and has KVM, for whoever has none: a Debian 13 for ARM in a computer that is translated whole, with the
part of the processor that KVM needs. It is slow and says nothing of speed: only that Oxhive runs its machines with KVM there.

    python3 with-kvm.py PACKAGE.deb ALPINE.iso FOLDER

It installs the package there and runs product.py with the disc of Alpine for ARM."""
import os, subprocess, sys
import fast

MACHINE = "virt,virtualization=on,gic-version=3"


def main():
    package, disc, folder = map(os.path.abspath, sys.argv[1:4])
    fast.DIR = folder
    os.makedirs(folder)
    fast.sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", f"{folder}/key")
    fast.SYSTEMS["node"] = (f"{fast.CLOUD}/trixie/latest", "debian-13-generic-arm64.qcow2", "SHA512SUMS")
    base = fast.image("node")
    fast.sh("cp", "/usr/share/AAVMF/AAVMF_VARS.fd", f"{folder}/vars.fd")
    fast.Machine.command = lambda m: [
        "qemu-system-aarch64", "-machine", MACHINE, "-accel", "tcg", "-cpu", "max,pauth=off,sve=off,sme=off", "-smp", "4", "-m", "8G", "-nodefaults", "-display", "none",
        "-serial", f"file:{m.dir}/console-1", "-device", "virtio-rng-pci",
        "-drive", "if=pflash,unit=0,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd", "-drive", f"if=pflash,unit=1,format=raw,file={folder}/vars.fd",
        "-drive", f"file={m.disk},if=virtio,cache=unsafe", "-drive", f"file={m.dir}/seed.iso,if=virtio,format=raw,readonly=on",
        "-netdev", f"user,id=n,hostfwd=tcp:127.0.0.1:{m.port}-:22", "-device", "virtio-net-pci,netdev=n"]
    m = fast.Machine("node", base, 2310)
    try:
        print(f"it answers by ssh in {m.wait('cloud-init status', 'done', 1500):.0f} s", flush=True)
        fast.look(m, "it has KVM", "ls -l /dev/kvm; sudo dmesg | grep -i kvm; lscpu | head -20; nproc", "/dev/kvm")
        tests = os.path.dirname(os.path.abspath(__file__))
        send = subprocess.Popen(["tar", "-c", "-C", os.path.dirname(package), os.path.basename(package), "-C", os.path.dirname(disc), os.path.basename(disc), "-C", tests, "product.py"], stdout=subprocess.PIPE)
        code, said = m.ssh("tar -x", 1200, stdin=send.stdout)
        fast.look(m, "the package goes in", f"{fast.APT} update -q >x 2>&1; {fast.APT} install -yq --no-install-recommends ./{os.path.basename(package)} qemu-efi-aarch64 python3 >x 2>&1; r=$?; tail -5 x; systemctl is-active oxhive; exit $r", "^active", 2400)
        run = f"sudo python3 product.py /usr/lib/oxhive/oxhive-vm {os.path.basename(disc)}"
        # Only the program by that name, cut as the kernel keeps it: this command has the same words.
        fast.look(m, "a machine for ARM is run with KVM", f"{run} button & p=$!; n=0; while [ $n -lt 900 ]; do pgrep -ax qemu-system-aar | grep -o -- '-accel kvm.*-cpu [a-z]*' && break; sleep 2; n=$((n + 2)); done; wait $p", "-accel kvm.* -cpu host", 3000)
    finally:
        m.console()
        m.p.kill()
    print("FAILED: " + "; ".join(fast.BAD) if fast.BAD else "everything was as it should")
    return 1 if fast.BAD else 0


if __name__ == "__main__":
    sys.exit(main())
