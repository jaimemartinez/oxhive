#!/usr/bin/env python3
"""Do ARM instructions leave exactly the same in several builds of QEMU? See exact.c.

    sudo python3 exact.py DIR [--real FILE] QEMU [NAME=QEMU | !NAME=QEMU ...]    after `trial.py prepare DIR`

The first build is the one that is taken as good, and each of the others has to give the same sums. One
with ! is broken on purpose and has to differ: it proves that this would notice. FILE is what `exact`
said in a real ARM processor: where the first build differs from it, it is only told, since then the
fault was there before. For each difference the same cases are run again and the first ones shown.
"""
import concurrent.futures, os, re, subprocess, sys, time
import trial

SHOWN = 6  # Instructions looked at case by case in each build.


def run(qemu, sets="exact"):
    v = {**trial.BASE, "qemu": qemu, "cpu": trial.CANDIDATE, "sets": sets, "smp": 1, "mem": 1024}
    began = time.time()
    # One that translates only programs needs no machine around.
    alone = [qemu, "-cpu", v["cpu"], f"{trial.DIR}/arm/trial/exact", *sets[len("exact"):].split(":")]
    p = subprocess.run([a for a in alone if a] if "/user/" in qemu else trial.command(v), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=1800)
    text = p.stdout.decode(errors="replace").replace("\r", "")
    if "\nEXACT\n" not in "\n" + text:
        raise SystemExit(f"FAILED: {qemu} did not finish: {text[-1500:]}")
    return text, time.time() - began


def sums(text):
    out = {m[3]: (int(m[1]), m[2].split()) for m in re.finditer(r"^E (\d+) (.*) \| (.+)$", text, re.M)}
    if len(out) < 900:
        raise SystemExit(f"FAILED: only {len(out)} instructions")
    return out


def different(a, b):
    """Instruction, number and the modes that differ, of those that both have."""
    if set(a) != set(b):
        raise SystemExit("FAILED: not the same instructions: " + ", ".join(sorted(set(a) ^ set(b))[:9]))
    return [(k, a[k][0], [m for m, (x, y) in enumerate(zip(a[k][1], b[k][1])) if x != y] or [0])
            for k in a if a[k][1] != b[k][1] and "absent" not in a[k][1] + b[k][1]]


def mode(m):
    f = m // 2
    how = f"{['to nearest', 'up', 'down', 'to zero'][f & 3]}{', FZ' if f & 4 else ''}{', DN' if f & 8 else ''}" if f < 16 else ["FZ16", "FZ16, DN, FZ", "AHP"][f - 16]
    return how + (", inexact before" if m & 1 else "")


def main(real, good, others):
    print("node:", re.search(r"model name\s*: (.*)", trial.read("/proc/cpuinfo"))[1])
    print("flags:", " ".join(f for f in trial.read("/proc/cpuinfo").split("flags")[1].split("\n")[0].split() if re.match(r"aes|sha|pclmul|fma|avx|gfni|vaes|vpcl|f16c|bmi", f)))
    failed = []
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        runs = {n: pool.submit(run, q) for n, q in [("", good), *others.items()]}
        base = sums(runs[""].result()[0])
        print(f"{good}: {len(base)} instructions in {runs[''].result()[1]:.0f} s")
        if real:
            a = sums(open(real).read())
            missing = [k for k in a if "absent" in a[k][1]]
            d = different(a, base)
            print(f"\n## Against a real processor: {len(d)} of {len(a) - len(missing)} instructions differ, and it does not have {len(missing)}\n")
            print("absent there:", ", ".join(missing[:40]))
            for k, _, m in d:
                print(f"- {k}: in {len(m)} modes, the first {mode(m[0])}")
        for n, q in others.items():
            d = different(base, sums(runs[n].result()[0]))
            print(f"\n## {n}: {len(d)} instructions differ, in {runs[n].result()[1]:.0f} s\n")
            if bool(d) != n.startswith("!"):
                failed.append(n)
            for k, number, m in d:
                print(f"- {k}: in {len(m)} modes: {'; '.join(map(mode, m[:4]))}{' ...' if len(m) > 4 else ''}")
            for k, number, m in d[:SHOWN]:
                x, y = (re.findall(r"^C .*$", t, re.M) for t, _ in pool.map(run, (good, q), [f"exact:{number}:{m[0]}"] * 2))
                bad = [(p, r) for p, r in zip(x, y) if p != r]
                print(f"\n{k}, {mode(m[0])}: {len(bad)} of {len(x)} cases. v0 v1 v2 v3 > v0 x4 conditions FPSR")
                for p, r in bad[:4]:
                    print(f"  good {p}\n  this {' ' * (len(p) - len(p.split('> ')[1]))}{r.split('> ')[1]}")
            sys.stdout.flush()
    if failed:
        raise SystemExit(f"FAILED: not what was expected of {failed}")
    print("\nAll as expected.")


if __name__ == "__main__":
    args = sys.argv[1:]
    if len(args) < 2:
        raise SystemExit(__doc__)
    trial.DIR, args = os.path.abspath(args[0]), args[1:]
    real = args[1] if args[0] == "--real" else None
    args = args[2:] if real else args
    main(real, args[0], dict(a.split("=", 1) for a in args[1:]))
