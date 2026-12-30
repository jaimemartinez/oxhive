#!/usr/bin/env python3
"""How many times a guest that starts writes in the old memory of the screen and has to come out for it: 0xa0000 to 0xbffff, by QEMU.

    screenwrites.py DEBIAN WINDOWS OUT"""
import collections, json, os, re, socket, subprocess, sys, threading, time

debian, windows, out = map(os.path.abspath, sys.argv[1:4])
T, AT = "/sys/kernel/tracing", "/var/tmp/screenwrites"
CODE, VARS = "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
os.makedirs(AT, exist_ok=True)
os.makedirs(out, exist_ok=True)
if not os.path.exists(f"{T}/events/kvm"):
    subprocess.run(["mount", "-t", "tracefs", "none", T], check=True)


def put(name, text):
    with open(f"{T}/{name}", "w") as f:
        f.write(text)


put("buffer_size_kb", "65536")
put("events/kvm/kvm_mmio/filter", "gpa >= 0xa0000 && gpa < 0xc0000")
put("events/kvm/kvm_mmio/enable", "1")
counts, now = collections.Counter(), [None, 0.0]


def reads():
    with open(f"{T}/trace_pipe", errors="replace") as f:
        for l in f:
            m = re.search(r"kvm_mmio: mmio (\S+) len (\d+) gpa (0x[0-9a-f]+)", l)
            if "LOST" in l:
                counts["lost"] += 1
            if m and now[0]:
                counts[(int((time.monotonic() - now[1]) / 5) * 5, m[1], "len " + m[2], hex(int(m[3], 16) & ~0x7fff))] += 1


threading.Thread(target=reads, daemon=True).start()


def order(f, name, **given):
    f.write(json.dumps({"execute": name, "arguments": given}) + "\n")
    f.flush()
    while True:
        got = json.loads(f.readline())
        if "return" in got or "error" in got:
            return got


def start(name, seconds, *args):
    counts.clear()
    for p in (f"{AT}/qmp",):
        if os.path.exists(p):
            os.remove(p)
    now[:] = [name, time.monotonic()]
    p = subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "4096", "-display", "none", "-nic", "none", "-qmp", f"unix:{AT}/qmp,server=on,wait=off", *args])
    try:
        s, end = socket.socket(socket.AF_UNIX), time.monotonic() + 20
        while True:
            try:
                s.connect(f"{AT}/qmp")
                break
            except OSError:
                if time.monotonic() > end:
                    raise
                time.sleep(0.05)
        f = s.makefile("rw")
        f.readline()
        order(f, "qmp_capabilities")
        for n in range(seconds):
            if "windows" in name and n < 12:
                order(f, "send-key", keys=[{"type": "qcode", "data": "ret"}])
            time.sleep(1)
            if n in (5, 10, 20, 40, seconds - 1):
                order(f, "screendump", filename=f"{out}/{name}-{n:03}.ppm")
    finally:
        now[0] = None
        p.kill()
        p.wait()
    time.sleep(1)
    all_of = dict(counts)
    print(f"== {name}: {sum(n for k, n in all_of.items() if k != 'lost')} in {seconds} s, lost {all_of.get('lost', 0)}")
    for k, n in sorted((k, n) for k, n in all_of.items() if k != "lost"):
        print(f"  from {k[0]:3} s: {k[1]} {k[2]} at {k[3]}: {n}")
    sys.stdout.flush()


subprocess.run(["cp", VARS, f"{AT}/vars"], check=True)
ovmf = ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={CODE}", "-drive", f"if=pflash,unit=1,format=raw,snapshot=on,file={AT}/vars"]
for board in ("pc", "q35"):
    for vga in ("std", "cirrus"):
        start(f"debian-bios-{board}-{vga}", 45, "-machine", board, "-vga", vga, "-snapshot", "-drive", f"file={debian},format=qcow2,if=virtio")
start("debian-ovmf-q35-std", 45, "-machine", "q35", "-vga", "std", *ovmf, "-snapshot", "-drive", f"file={debian},format=qcow2,if=virtio")
start("windows-bios-pc-std", 120, "-machine", "pc", "-vga", "std", "-cdrom", windows)
start("windows-ovmf-q35-std", 120, "-machine", "q35", "-vga", "std", *ovmf, "-cdrom", windows)
