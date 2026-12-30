#!/usr/bin/env python3
"""How long QEMU stops a machine of 1 GiB with its firmware in two files, in one and without UEFI.

    firmware-pause.py [--turns N] [QEMU...]

Each turn starts a machine without a system, waits until its firmware is done and moves it to nowhere. Linux with
KVM, and the package `ovmf`. The figure is the `downtime` that QEMU gives. See docs/MIGRATION.md.
"""
import argparse, json, os, shutil, socket, statistics, subprocess, tempfile, time

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("--turns", type=int, default=8)
o.add_argument("--wait", type=float, default=15)
o.add_argument("qemu", nargs=argparse.REMAINDER)
o = o.parse_args()
QEMU = o.qemu or ["qemu-system-x86_64"]
CODE, VARS = "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"


def turn(folder, how):
    at, path = f"{folder}/vars.fd", f"{folder}/qmp"
    firmware = []
    if how == "two":
        shutil.copy(VARS, at)
        firmware = ["-drive", f"if=pflash,format=raw,readonly=on,file={CODE}", "-drive", f"if=pflash,format=raw,file={at}"]
    elif how == "one":
        with open(at, "wb") as f:
            for part in (VARS, CODE):
                with open(part, "rb") as p:
                    f.write(p.read())
        firmware = ["-drive", f"if=pflash,format=raw,file={at}"]
    if os.path.exists(path):
        os.unlink(path)
    p = subprocess.Popen([*QEMU, "-machine", "q35", "-accel", "kvm", "-cpu", "max", "-m", "1024", "-display", "none", "-nodefaults",
                          "-qmp", f"unix:{path},server=on,wait=off", *firmware])
    try:
        while not os.path.exists(path):
            assert p.poll() is None, "QEMU does not start"
            time.sleep(0.05)
        time.sleep(0.2)
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(60)
        s.connect(path)
        f = s.makefile("rw")
        f.readline()

        def ask(cmd, **args):
            f.write(json.dumps({"execute": cmd, "arguments": args}) + "\n")
            f.flush()
            while True:
                r = json.loads(f.readline())
                if "return" in r:
                    return r["return"]
                assert "error" not in r, r

        ask("qmp_capabilities")
        time.sleep(o.wait)
        assert ask("query-status")["status"] == "running"
        ask("migrate-set-parameters", **{"max-bandwidth": 1 << 40})
        ask("migrate", uri="exec:cat > /dev/null")
        while (r := ask("query-migrate")).get("status") != "completed":
            assert r.get("status") != "failed", r
            time.sleep(0.02)
        return r["downtime"]
    finally:
        p.kill()
        p.wait()


print(subprocess.run([*QEMU, "--version"], capture_output=True, text=True, check=True).stdout.splitlines()[0])
ways = {"two": "Two files", "one": "One file", "none": "Without UEFI"}
took = {how: [] for how in ways}
with tempfile.TemporaryDirectory(prefix="fw") as folder:
    # In turns, so that what else the computer does falls on all alike.
    for _ in range(o.turns):
        for how in ways:
            took[how].append(turn(folder, how))
for how, name in ways.items():
    t = took[how]
    print(f"{name}: median {statistics.median(t):.0f} ms, from {min(t)} to {max(t)}; load {os.getloadavg()[0]:.1f}")
