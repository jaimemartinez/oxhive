#!/usr/bin/env python3
"""The watchdog of q35 (iTCO) with a whole Debian 13: its kernel finds it, it lets the machine go on while somebody feeds it, and restarts it when nobody does.

    packaging/engine/watchdog.py PROGRAM IMG IMAGE OUT [--firmware seabios|ovmf]      PROGRAM is our engine or a QEMU; the rest, as in debian.py

It runs as root in a Debian 13 with KVM. In OUT it leaves `serial.txt` and `events.txt`, what the program said by QMP with the second of each one."""
import argparse, json, os, re, socket, subprocess, sys, threading, time

import debian

EVERY, TURNS = 5, 15


class Events(threading.Thread):
    def __init__(self, path, began, out):
        super().__init__(daemon=True)
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        self.f, self.began, self.out, self.seen, self.answers = self.s.makefile("rw"), began, open(out, "w"), [], []

    def run(self):
        for l in self.f:
            now, said = time.monotonic() - self.began, json.loads(l)
            self.out.write(f"{now:9.3f}  {l}")
            self.out.flush()
            if "event" in said:
                self.seen.append((now, said["event"], said.get("data", {})))
            elif "QMP" not in said:
                self.answers.append(said)

    def order(self, name, arguments=None):
        self.f.write(json.dumps({"execute": name, "arguments": arguments or {}}) + "\n")
        self.f.flush()

    def of(self, name):
        return [e for e in self.seen if e[1] == name]


def main():
    a = argparse.ArgumentParser()
    for n in ("program", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--firmware", choices=["seabios", "ovmf"])
    a = a.parse_args()
    at = "/var/tmp/watchdog"
    os.makedirs(at, exist_ok=True)
    os.makedirs(a.out, exist_ok=True)
    start = debian.firmware(a.firmware, at) if a.firmware else debian.direct(a.img, a.image, at)[0]
    for n in ("disk.qcow2", "serial", "qmp"):
        if os.path.exists(f"{at}/{n}"):
            os.remove(f"{at}/{n}")
    debian.sh(a.img, "create", "-f", "qcow2", "-b", a.image, "-F", "qcow2", f"{at}/disk.qcow2")
    args = [a.program, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-nodefaults", "-display", "none", *start()]
    args += ["-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0"]
    args += ["-serial", f"unix:{at}/serial,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off", "-S"]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        run(p, at, a.out, began)
    finally:
        p.kill()


def run(p, at, out, began):
    serial = debian.Serial(f"{at}/serial", began, f"{out}/serial.txt")
    events = Events(f"{at}/qmp", began, f"{out}/events.txt")
    events.start()
    events.order("qmp_capabilities")
    events.order("cont")

    def enter():
        serial.until(debian.LOGIN, 300)
        serial.s.sendall(b"root\n")
        serial.until(debian.PROMPT, 60)
        serial.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'")

    enter()
    serial.ask("modprobe iTCO_wdt; sleep 1")
    said = serial.ask("journalctl -b -k --no-pager | grep -iE 'itco|lpc_ich'; cd /sys/class/watchdog && grep -H . watchdog*/{identity,timeout,state} 2>&1")
    print(said, flush=True)
    assert "initialized. heartbeat=30 sec" in said, "the kernel did not find the watchdog"
    first = serial.ask("cat /proc/sys/kernel/random/boot_id")
    first = re.search(r"[0-9a-f-]{36}", first)[0]

    # More than twice its time, fed.
    serial.ask(f"exec 3>/dev/watchdog; for i in $(seq {TURNS}); do echo >&3; sleep {EVERY}; done; echo >&3", EVERY * TURNS + 60)
    fed = time.monotonic() - began
    assert not events.of("WATCHDOG") and not events.of("RESET"), events.seen
    print(f"it goes on after {EVERY * TURNS} s in which it was fed", flush=True)

    # And now nobody does.
    enter()
    told, resets = events.of("WATCHDOG"), events.of("RESET")
    assert len(told) == 1 and told[0][2] == {"action": "reset"}, events.seen
    after = told[0][0] - fed
    print(f"without food it ended after {after:.1f} s; RESET came {[round(r[0] - told[0][0], 2) for r in resets]} s after that", flush=True)
    # Its time passes twice: 30 seconds until it warns, and another 30 until it restarts. In QEMU 10.0 too.
    assert 58 < after < 62 and resets, after
    second = re.search(r"[0-9a-f-]{36}", serial.ask("cat /proc/sys/kernel/random/boot_id"))[0]
    assert first != second
    print(serial.ask("journalctl --list-boots --no-pager; uptime"))
    serial.s.sendall(b"poweroff\n")
    code = p.wait(120)
    assert code == 0, code
    print("ok: the watchdog restarted the machine, and Debian started again")


if __name__ == "__main__":
    sys.exit(main())
