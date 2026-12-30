#!/usr/bin/env python3
"""Does QEMU remember an address of an ARM machine for longer than it may? See addresses.c.

    python3 addresses.py QEMU | NAME=QEMU | !NAME=QEMU | ~NAME=QEMU ...

First against its own model of a processor, right and with each of its faults, which proves the test. Then in
each QEMU. One with ! is broken on purpose and has to be caught: it proves that this would notice.
One with ~ has the fault of QEMU 10.0 with the code of large pages (see large-page in packaging/qemu/edits.py): it has
to be wrong there, and nowhere else. One with ? may be wrong there or not, which is only told. OXHIVE_SEEDS says how many different runs of each, 3 if nothing is said.
"""
import collections, os, re, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
SEEDS = int(os.environ.get("OXHIVE_SEEDS", 3))
CPU = "max,pauth=off,sve=off,sme=off"
FAULTS = {1: "forgets no process", 2: "deaf to ASIDE1", 3: "deaf to the other processor", 4: "one page of a block",
          5: "deaf to ranges", 6: "deaf to what is global with an ASID", 7: "keeps what is global above",
          8: "deaf to a range that only begins in a block"}


def run(cmd, limit=600):
    """How many times it was wrong, in how many ways, and what it said. None if it did not reach the end."""
    began = time.time()
    try:
        p = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=limit)
        text = p.stdout.decode(errors="replace")
    except subprocess.TimeoutExpired as e:
        text = (e.stdout or b"").decode(errors="replace") + f"\nstopped after {limit} s"
    text = text.replace("\r", "")
    end = re.search(r"^ADDRESSES (\d+) (\d+)$", text, re.M)
    kinds = re.findall(r"^A (.*) \| (.*) \| (.*) \| (\d+) (\d+)$", text, re.M)
    if end and (len(kinds) != 288 or any(int(k[3]) < 100 for k in kinds)):
        raise SystemExit(f"FAILED: something was not tried: {len(kinds)} ways\n{text[-1500:]}")
    return end and int(end[2]), kinds, text, time.time() - began, end and int(end[1])


def tell(name, broken, cmds, known=""):
    runs = [run(cmd) for cmd in cmds]
    ended = all(r[0] is not None for r in runs)
    wrong, total = (sum(r[n] for r in runs) for n in (0, 4)) if ended else (None, None)
    kinds, text, took = [k for r in runs for k in r[1]], "\n".join(r[2] for r in runs), sum(r[3] for r in runs)
    caught = wrong is None or wrong > 0
    said = "did not reach the end" if wrong is None else f"{wrong:,} of {total:,} wrong ({' '.join(str(r[0]) for r in runs)})"
    good = caught == broken
    if known:
        elsewhere = sum(int(k[4]) for k in kinds if "block" not in k[1])
        good = wrong is not None and not elsewhere and (wrong > 0 or known == "?")
        said += f", {elsewhere:,} of them out of large pages"
    print(f"{'ok    ' if good else 'FAILED'} {name}: {said}, in {took:.0f} s", flush=True)
    if caught:
        where = collections.Counter()
        for way, what, access, _, n in kinds:
            if int(n):
                where[f"{way} | {what}" + (f" | {access}" if known else "")] += int(n)
        for k, n in where.most_common(4 if broken else 40):
            print(f"         {k}: {n:,}")
        lines = [l for l in text.split("\n") if re.match(r"WRONG|UNEXPECTED|CONFLICT|stopped", l)]
        print("\n".join("         " + l for l in (lines or text.split("\n")[-5:])[:2 if broken else 12]), flush=True)
    return good


def main(builds):
    good = True
    with tempfile.TemporaryDirectory() as dir:
        for n in range(len(FAULTS) + 1):
            subprocess.run(["gcc", "-O2", "-Wall", "-Werror", "-pthread", "-DMODEL", f"-DBROKEN={n}", f"{HERE}/addresses.c", "-o", f"{dir}/model"], check=True)
            good &= tell(f"the model{', ' + FAULTS[n] if n else ''}", n > 0, [[f"{dir}/model"]])
        for s in range(SEEDS):
            subprocess.run(["aarch64-linux-gnu-gcc", f"-DSEED={s}", "-O2", "-Wall", "-march=armv8-a", "-mno-outline-atomics", "-mgeneral-regs-only", "-mstrict-align",
                        "-ffreestanding", "-fno-pic", "-no-pie", "-fno-stack-protector", "-nostdlib", "-static", "-Wl,-Ttext=0x40200000", "-Wl,--build-id=none",
                        f"{HERE}/addresses.S", f"{HERE}/addresses.c", "-o", f"{dir}/arm{s}"], check=True)
        for b in builds:
            name, _, qemu = b.rpartition("=")
            good &= tell(name.lstrip("!~?") or qemu, name.startswith("!"),
                         [[qemu, "-accel", "tcg", "-cpu", CPU, "-smp", "2", "-m", "1024", "-machine", "virt", "-nodefaults", "-display", "none",
                          "-serial", "stdio", "-no-reboot", "-kernel", f"{dir}/arm{s}"]
                          for s in range(1 if name.startswith("!") else SEEDS)], name[:1] if name[:1] in ("~", "?") else "")
    if not good:
        raise SystemExit("FAILED: not what was expected")
    print("\nAll as expected.")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    main(sys.argv[1:])
