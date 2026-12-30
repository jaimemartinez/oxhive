#!/usr/bin/env python3
"""What a guest does with its processor from the moment when its firmware starts the boot loader until its menu, as the kernel of the node sees it.

    packaging/engine/grubtrace.py ENGINE IMG IMAGE QEMU TURNS"""
import collections, os, re, subprocess, sys, threading, time
import debian

engine, img, image, qemu, turns = *map(os.path.abspath, sys.argv[1:5]), int(sys.argv[5])
AT, T = "/var/tmp/grubtrace", "/sys/kernel/tracing"
os.makedirs(AT, exist_ok=True)
start = debian.firmware("ovmf", AT)
if not os.path.exists(f"{T}/events/kvm"):
    subprocess.run(["mount", "-t", "tracefs", "none", T], check=True)


def put(name, text):
    with open(f"{T}/{name}", "w") as f:
        f.write(text)


put("buffer_size_kb", "65536")
put("trace_clock", "mono")
for one in ("kvm_exit", "kvm_pio", "kvm_msr", "kvm_userspace_exit"):
    put(f"events/kvm/{one}/enable", "1")


def turn(who, program, board="q35"):
    disk = f"{AT}/turn.qcow2"
    for f in (disk, f"{AT}/serial"):
        if os.path.exists(f):
            os.remove(f)
    debian.sh(img, "create", "-f", "qcow2", "-b", image, "-F", "qcow2", disk)
    args = [program, "-machine", board, "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-nodefaults", "-display", "none", "-uuid", debian.UUID, *start(), "-drive", f"file={disk},format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0", "-serial", f"unix:{AT}/serial,server=on,wait=off"]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        s = debian.Serial(f"{AT}/serial", began, f"{AT}/serial.txt")
        s.until("BdsDxe: starting", 60)
        put("trace", "")
        put("tracing_on", "1")
        a = time.monotonic()
        s.until("GNU GRUB", 60)
        b = time.monotonic()
        put("tracing_on", "0")
    finally:
        p.kill()
        p.wait()
    print(f"== {who}: {b - a:.3f} s", flush=True)
    parts, rips, all_of, last, gaps, steps = collections.defaultdict(collections.Counter), collections.defaultdict(collections.Counter), collections.Counter(), {}, [], collections.Counter()
    with open(f"{T}/trace", errors="replace") as f:
        for l in f:
            m = re.match(r"\s*(.+?)-(\d+)\s+\[\d+\]\s+\S*\s+(\d+\.\d+): (\w+): (.*)", l)
            if not m:
                continue
            at, event, text = float(m[3]) - a, m[4], m[5]
            slot = int(at * 20)
            if event == "kvm_exit":
                why = re.search(r"reason (\S+)", text)
                rip = re.search(r"rip (0x[0-9a-f]+)", text)
                what = "exit " + (why[1] if why else "?")
                if rip:
                    rips[slot][rip[1]] += 1
            elif event == "kvm_pio":
                n = re.search(r"pio_(\w+) at (0x[0-9a-f]+)", text)
                what = f"{n[1]} {n[2]}" if n else "pio ?"
            elif event == "kvm_userspace_exit":
                n = re.search(r"reason (\S+)", text)
                what = "to the program " + (n[1] if n else "?")
            else:
                n = re.search(r"msr_(\w+) (\w+)", text)
                what = f"msr {n[1]} {n[2]}" if n else "msr ?"
            parts[slot][what] += 1
            all_of[what] += 1
            steps[int(at * 200)] += "0xcf" in what
            if m[2] in last and at - last[m[2]][0] > 0.004:
                gaps.append((round(at - last[m[2]][0], 4), round(last[m[2]][0], 4), last[m[2]][1], what))
            last[m[2]] = (at, (what + " " + text)[:110])
    print("  in all:", ", ".join(f"{k} {n}" for k, n in all_of.most_common(16)))
    if who.endswith(("0", "1")):
        for slot in sorted(parts):
            print(f"  {slot * 50:5} ms:", ", ".join(f"{k} {n}" for k, n in parts[slot].most_common(5)), "| at", ", ".join(f"{k} {n}" for k, n in rips[slot].most_common(3)))
    print("  the longest without any exit:", sorted(gaps, reverse=True)[:8], flush=True)
    # Each stretch with accesses of the configuration of PCI and without them: which one is longer when the whole is longer?
    turns_of, at_last = [], None
    for slot in sorted(steps):
        kind = "looks for devices" if steps[slot] > 5 else "works"
        if turns_of and turns_of[-1][0] == kind:
            turns_of[-1][2] = slot
        else:
            turns_of.append([kind, slot, slot])
    print("  stretches:", ", ".join(f"{k} {(y - x + 1) * 5} ms" for k, x, y in turns_of if y - x > 2), flush=True)
    return b - a


for n in range(turns):
    for who, program in (("ours", engine), ("theirs", qemu))[:: 1 if n % 2 == 0 else -1]:
        turn(f"{who} {n}", program)
for who, program in (("ours pc", engine), ("theirs pc", qemu)):
    turn(who, program, "pc")
