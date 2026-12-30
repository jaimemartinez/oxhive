#!/usr/bin/env python3
"""What a QEMU that runs says of its models of x86 processors, for our own: models.py QEMU OUT.json

It adds to answers.py: which bit each feature is (each one alone over `base`), and which version each name is in each machine.

It wants two files of the branch own-engine beside it: answers.py and cpuid.S."""
import concurrent.futures, json, os, struct, subprocess, sys

import answers


def alone(program, feature):
    """The bits that go on when this feature does: those that are given and those that cannot be."""
    args = ["-machine", "q35", "-accel", "tcg", "-smp", "1", "-m", "64", "-nodefaults", "-display", "none"]
    out = {}
    try:
        q = answers.Asked(program, *args, "-S", "-cpu", f"base,{feature}=on")
        path = q("query-cpus-fast")[0]["qom-path"]
        out = {k: q("qom-get", path=path, property=k) for k in ("feature-words", "filtered-features")}
        out |= {k: q("qom-get", path=path, property=k) for k in ("level", "xlevel", "xlevel2")}
        q.end()
    except answers.Wrong as e:
        return {"wrong": str(e)[-600:]}
    said = subprocess.run([program, *args[:-2], "-display", "none", "-S", "-monitor", "stdio", "-cpu", f"base,{feature}=on"], input=b"quit\n", capture_output=True, timeout=60).stderr.decode(errors="replace")
    out["said"] = [l.split("warning: ", 1)[-1] for l in said.splitlines()]
    return out


def said(program, how, cpu):
    """What it warns of, in its order, and whether it goes on with `enforce`."""
    args = [program, "-machine", "q35", "-accel", how, "-smp", "1", "-m", "64", "-nodefaults", "-display", "none", "-S", "-monitor", "stdio", "-cpu"]
    run = lambda c: subprocess.run([*args, c], input=b"quit\n", capture_output=True, timeout=60).stderr.decode(errors="replace").splitlines()
    return {"cpu": cpu, "said": run(cpu), "enforced": run(cpu + ",enforce=on")}


def own():
    """What CPUID says here, to a program."""
    import ctypes, mmap
    code = bytes.fromhex("53 4989d0 89f8 89f1 0fa2 418900 41895804 41894808 4189500c 5b c3")
    m = mmap.mmap(-1, 4096, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
    m.write(code)
    f = ctypes.CFUNCTYPE(None, ctypes.c_uint, ctypes.c_uint, ctypes.c_void_p)(ctypes.addressof(ctypes.c_char.from_buffer(m)))
    regs = (ctypes.c_uint * 4)()

    def ask(leaf, sub):
        f(leaf, sub, ctypes.addressof(regs))
        return list(regs)

    out = []
    for first in (0, 0x80000000):
        for leaf in range(first, min(ask(first, 0)[0], first + 0x40) + 1):
            for sub in range({4: 8, 7: 3, 0xB: 4, 0xD: 64, 0x24: 1, 0x8000001D: 8}.get(leaf, 1)):
                if any(got := ask(leaf, sub)):
                    out.append([leaf, sub, *got])
    return out


def kernel():
    """What KVM offers here, before anybody adds or takes away: KVM_GET_SUPPORTED_CPUID, and the registers of features (Documentation/virt/kvm/api.rst)."""
    import fcntl
    import ctypes
    # The tiles of AMX are only offered to who has asked for them: arch_prctl(ARCH_REQ_XCOMP_GUEST_PERM, 18).
    ctypes.CDLL(None).syscall(158, 0x1025, 18)
    k = os.open("/dev/kvm", os.O_RDWR)
    b = bytearray(struct.pack("<II", 256, 0) + bytes(40 * 256))
    fcntl.ioctl(k, 0xC008AE05, b)
    n = struct.unpack_from("<I", b)[0]
    leaves = [struct.unpack_from("<7I", b, 8 + 40 * i) for i in range(n)]
    b = bytearray(struct.pack("<I", 512) + bytes(4 * 512))
    fcntl.ioctl(k, 0xC004AE0A, b)
    n = struct.unpack_from("<I", b)[0]
    msrs = {}
    for i in struct.unpack_from(f"<{n}I", b, 4):
        b2 = bytearray(struct.pack("<IIIIQ", 1, 0, i, 0, 0))
        if fcntl.ioctl(k, 0xC008AE88, b2) == 1:
            msrs[f"{i:x}"] = struct.unpack_from("<Q", b2, 16)[0]
    b = bytearray(8)
    fcntl.ioctl(k, 0x8008AE9D, b)
    vm = fcntl.ioctl(k, 0xAE01, 0)
    cpu = fcntl.ioctl(vm, 0xAE41, 0)
    khz = fcntl.ioctl(cpu, 0xAEA3, 0)
    for f in (cpu, vm, k):
        os.close(f)
    return {"leaves": leaves, "msrs": msrs, "own": own(), "khz": khz, "mce": struct.unpack("<Q", b)[0]}

# What says of `max` and of old versions what the models by themselves do not.
MORE = ["max,topoext=off", "max,topoext=on", "max,migratable=off", "max,host-cache-info=on", "max,l3-cache=off", "EPYC,topoext=off", "EPYC,x-amd-topoext-features-only=off", "EPYC-Rome,l3-cache=off", "EPYC-Genoa,host-cache-info=on", "Haswell,topoext=on,min-xlevel=0x8000001e", "qemu64,+invtsc", "Skylake-Server,+invtsc,tsc-frequency=2000000000", "Haswell,legacy-cache=on", "EPYC,legacy-cache=on", "qemu64,legacy-cache=on,l3-cache=off", "Skylake-Server,phys-bits=40", "Skylake-Server,host-phys-bits=on,host-phys-bits-limit=42", "GraniteRapids,avx10-version=1", "qemu64,xlevel=0x80000004", "qemu64,level=0x20", "qemu64,vendor=GenuineIntel,family=20,model=200,stepping=9", "qemu64,model-id=Something", "Haswell,cpuid-0xb=off", "Haswell,kvm=off", "Haswell,hypervisor=off"]


def main():
    program, to = sys.argv[1:]
    out = {"version": subprocess.run([program, "--version"], capture_output=True, text=True).stdout.split("\n")[0]}
    out["processors"] = answers.processors(program, "-machine", "none", "-accel", "tcg")
    out["processors_kvm"] = answers.processors(program, "-machine", "none", "-accel", "kvm")
    names = [m["name"] for m in out["processors"]["models"]]
    # The levels of each model by itself, that no feature has raised.
    g = answers.Asked(program, "-machine", "none", "-accel", "tcg")
    out["bare"] = {}
    for n, m in out["processors"]["full"].items():
        if "model" in m:
            off = {k: False for k, v in m["model"]["props"].items() if v is True and k not in ("realized", "hotplugged")}
            got = answers.tried(g, "query-cpu-model-expansion", type="full", model={"name": n, "props": off})
            out["bare"][n] = {k: got["model"]["props"][k] for k in ("min-level", "min-xlevel", "min-xlevel2", "level", "xlevel", "xlevel2", "level-func7")} if "model" in got else got
    g.end()
    g = answers.Asked(program, "-machine", "none")
    out["machines"] = g("query-machines", **{"compat-props": True})
    out["types"] = {t["name"]: answers.tried(g, "qom-list-properties", typename=t["name"]) for t in g("qom-list-types", implements="cpu", abstract=True)}
    g.end()
    base = out["processors"]["full"]["base"]["model"]["props"]
    features = [k for k, v in base.items() if v is False]
    all_on = "base," + ",".join(f"{f}=on" for f in features if not f.startswith(("hv-", "xen-", "x-")) and f not in ("enforce", "migratable", "host-cache-info", "realized", "hotplugged", "start-powered-off"))
    out["said"] = [said(program, how, c) for how in ("tcg", "kvm") for c in (all_on, "Skylake-Server", "SapphireRapids", "EPYC-Genoa", "KnightsMill,+vmx", "host", "max", "Nothing", "qemu64,check=off,+avx512f", "qemu64,phys-bits=60", "qemu64,vendor=x", "qemu64,nothing=on")]
    if os.path.exists("/dev/kvm"):
        out["kernel"] = kernel()
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        out["alone"] = dict(zip(features, pool.map(lambda f: alone(program, f), features)))

        def aliases(m):
            try:
                g = answers.Asked(program, "-machine", m, "-accel", "tcg", "-S", "-nodefaults", "-display", "none", "-m", "64")
                got = {d["name"]: d["alias-of"] for d in g("query-cpu-definitions") if "alias-of" in d}
                g.end()
                return got
            except answers.Wrong as e:
                return {"wrong": str(e)[-300:]}

        kinds = [m["name"] for m in out["machines"] if m["name"].startswith(("pc-", "microvm"))]
        out["aliases"] = dict(zip(kinds, pool.map(aliases, kinds)))
        out["cpuid"] = answers.every_cpuid(program, [n for n in names if n != "host"] + MORE, pool)
    json.dump(out, open(to, "w"), sort_keys=True)
    for how, all_of in out["cpuid"].items():
        bad = [n for n, v in all_of.items() if "leaves" not in v]
        print(f"{how}: {len(all_of) - len(bad)} of {len(all_of)} gave their leaves", *[f"{n}: {all_of[n]['wrong'][-200:]}" for n in bad[:6]], sep="\n  ")
    bad = [f for f, v in out["alone"].items() if "wrong" in v]
    print(f"{len(features) - len(bad)} of {len(features)} features alone; wrong: {' '.join(bad)}")


if __name__ == "__main__":
    main()
