#!/usr/bin/env python3
"""Whether a processor of our engine lets its guest see the same as that of a QEMU in this computer: CPUID, and every register of the model that can be read, on beginning and after a reset. It needs /dev/kvm.

    packaging/engine/seen.py ENGINE QEMU OUT [MODEL...]      without models, all those that QEMU has, and some with changes

The program of QEMU runs twice: what is not the same in both (the clocks) is not compared. What each one warns of is compared too, and what QMP says of each model."""
import concurrent.futures, json, os, re, socket, struct, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
MORE = ["host,migratable=off", "host,+invtsc", "host,pmu=off", "host,lmce=on", "host,-vmx,-svm", "host,phys-bits=40", "host,hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-time", "qemu64,+invtsc", "Haswell,+vmx", "EPYC,+svm",
        "Skylake-Server,+vmx,pmu=on", "Cascadelake-Server,+arch-capabilities", "qemu64,tsc-frequency=2000000000", "qemu64,ucode-rev=0x1234"]
SHAPES = ["4", "8,sockets=2,cores=2,threads=2", "6,sockets=1,cores=3,threads=2", "12,sockets=1,dies=2,cores=3,threads=2", "8,modules=2,cores=2,threads=2", "3,sockets=3", "16,cores=8,threads=2"]


def firmware(at):
    subprocess.run(["as", "--32", "-o", f"{at}/seen.o", f"{HERE}/seen.S"], check=True)
    subprocess.run(["ld", "-m", "elf_i386", "-Ttext", "0", "--oformat", "binary", "-o", f"{at}/seen.bin", f"{at}/seen.o"], check=True)
    assert os.path.getsize(f"{at}/seen.bin") == 65536
    return f"{at}/seen.bin"


def cut(data):
    """The leaves and the registers of one turn, and where it ends. Nothing if it is not whole."""
    leaves, registers, at = {}, {}, 0
    while len(data) >= at + 24:
        a = struct.unpack_from("<6I", data, at)
        at += 24
        if a == (0xFFFFFFFF,) * 6:
            break
        leaves[f"{a[0]:08x}.{a[1]:x}"] = " ".join(f"{n:08x}" for n in a[2:])
    while len(data) >= at + 12:
        n, low, high = struct.unpack_from("<3I", data, at)
        at += 12
        if (n, low, high) == (0xFFFFFFFF,) * 3:
            return leaves, registers, at
        registers[f"{n:x}"] = f"{high << 32 | low:x}"
    return None


def run(program, rom, model, smp):
    with tempfile.TemporaryDirectory() as at:
        args = [program, "-machine", "q35", "-accel", "kvm", "-cpu", model, "-smp", smp, "-m", "64", "-nodefaults", "-display", "none", "-bios", rom, "-debugcon", f"file:{at}/out", "-qmp", f"unix:{at}/qmp,server=on,wait=off"]
        with open(f"{at}/said", "w") as said:
            p = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=said, stderr=said)
        turns, props = [], None
        try:
            end = time.monotonic() + 60
            while not turns or len(turns) < 2:
                if p.poll() is not None or time.monotonic() > end:
                    break
                time.sleep(0.02)
                try:
                    with open(f"{at}/out", "rb") as f:
                        data = f.read()
                except OSError:
                    continue
                got, left = [], data
                while (one := cut(left)) is not None:
                    got.append(one[:2])
                    left = left[one[2]:]
                if len(got) == 1 and not turns:
                    q = socket.socket(socket.AF_UNIX)
                    q.connect(f"{at}/qmp")
                    q = q.makefile("rw")
                    q.readline()
                    for order in ("qmp_capabilities", "query-cpus-fast", "system_reset"):
                        q.write(json.dumps({"execute": order}) + "\n")
                        q.flush()
                        while "return" not in (a := json.loads(q.readline())):
                            assert "event" in a, a
                        if order == "query-cpus-fast":
                            props = [c["props"] for c in a["return"]]
                turns = got
        finally:
            ended = p.poll()
            p.kill()
            p.wait()
        with open(f"{at}/said") as f:
            said = [re.sub(r"^\S*(qemu-system-x86_64|oxhive-engine): ", "", l).strip() for l in f.read().replace(program, "qemu-system-x86_64").splitlines()]
        return {"turns": turns, "props": props, "said": [re.sub(r"^-accel kvm: |^warning: ", "", l) for l in said], "ended": ended}


def differ(a, b, loose):
    return {k: (a.get(k), b.get(k)) for k in sorted(a.keys() | b.keys()) if a.get(k) != b.get(k) and k not in loose}


def case(engine, qemu, rom, model, smp):
    theirs, again, ours = (run(p, rom, model, smp) for p in (qemu, qemu, engine))
    out = {"model": model, "smp": smp, "said": (theirs["said"], ours["said"]), "wrong": []}
    if len(theirs["turns"]) < 2 or len(again["turns"]) < 2:
        out["none"] = True
        if len(ours["turns"]) >= 2:
            out["wrong"].append("the original does not begin and ours does")
        return out
    if len(ours["turns"]) < 2:
        out["wrong"].append(f"ours does not begin, or not again: {ours['said'][-3:]}, {ours['ended']}")
        return out
    if theirs["props"] != ours["props"]:
        out["wrong"].append(f"places: {theirs['props'][-1]} and ours {ours['props'][-1]}")
    for turn in (0, 1):
        for part, name in ((0, "leaf"), (1, "register")):
            a, b, c = (x["turns"][turn][part] for x in (theirs, again, ours))
            # Those of the first turn that the second one changes are clocks too.
            loose = {k for k in a if a.get(k) != b.get(k)}
            out["wrong"] += [f"{name} {k}{', after the reset' if turn else ''}: original {x}, ours {y}" for k, (x, y) in differ(a, c, loose).items()]
    if theirs["said"] != ours["said"]:
        out["wrong"].append(f"said: {theirs['said'][:3]}, ours {ours['said'][:3]}")
    out["registers"] = len(theirs["turns"][0][1])
    return out


def told(program, rom):
    """What QMP says of every model where the guests go with KVM, each answer or its error."""
    p = subprocess.Popen([program, "-machine", "q35", "-accel", "kvm", "-S", "-bios", rom, "-nodefaults", "-display", "none", "-qmp", "stdio"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def ask(order, **with_):
        p.stdin.write(json.dumps({"execute": order, "arguments": with_}) + "\n")
        p.stdin.flush()
        while True:
            a = json.loads(p.stdout.readline())
            if "return" in a or "error" in a:
                return a.get("return", a.get("error"))

    try:
        p.stdout.readline()
        ask("qmp_capabilities")
        out = {f"definition {m['name']}": {**m, "unavailable-features": sorted(m["unavailable-features"])} for m in ask("query-cpu-definitions")}
        for name in [k.split()[1] for k in out] + ["no-such"]:
            for props in (None, {"avx": True, "stepping": 5}, {"vmx": "off", "model-id": "x"}, {"no-such": True}, {"avx": 5}):
                for how in ("full", "static"):
                    if props is None or name in ("host", "qemu64", "EPYC-v2", "base"):
                        a = ask("query-cpu-model-expansion", type=how, model={"name": name} if props is None else {"name": name, "props": props})
                        out[f"{how} {name} {props or ''}".strip()] = {**a["model"].get("props", {}), "is": a["model"]["name"]} if "model" in a else a
        for order in ("query-sgx", "query-sgx-capabilities"):
            out[order] = ask(order)
        return out
    finally:
        p.kill()
        p.wait()


def same_told(engine, qemu, rom):
    theirs, ours = told(qemu, rom), told(engine, rom)
    wrong = []
    for k in sorted(theirs.keys() | ours.keys()):
        a, b = theirs.get(k, {}), ours.get(k, {})
        wrong += [f"QMP {k.split()[0]}: {k}, {p}: original {x}, ours {y}" for p, (x, y) in differ(a, b, ()).items()]
    return {"model": "all", "smp": "QMP", "said": len(theirs), "wrong": wrong}


def main():
    engine, qemu, to, *models = sys.argv[1:]
    with tempfile.TemporaryDirectory() as at:
        rom = firmware(at)
        if not models:
            text = subprocess.run([qemu, "-cpu", "help"], capture_output=True, text=True, check=True).stdout
            models = re.findall(r"^  (\S+)", text.split("Recognized CPUID")[0].split("Available CPUs:")[1], re.M) + MORE
        cases = [(m, "1") for m in models] + [(m, s) for m in ("host", "qemu64", "EPYC-Milan", "Skylake-Server") for s in SHAPES]
        with concurrent.futures.ThreadPoolExecutor(max(1, os.cpu_count() // 2)) as pool:
            all_of = list(pool.map(lambda c: case(engine, qemu, rom, *c), cases))
        all_of.append(same_told(engine, qemu, rom))
    with open(to, "w") as f:
        json.dump(all_of, f, indent=1)
    kinds = {}
    for c in all_of:
        for w in c["wrong"]:
            kinds.setdefault(re.sub(r"\{.*|\[.*", "", w.split(":")[0]), []).append((c["model"], c["smp"], w))
    for k, them in sorted(kinds.items(), key=lambda x: -len(x[1])):
        print(f"{k}: in {len(them)}, as {them[0][0]} with {them[0][1]}: {them[0][2][:500]}")
    ran = [c for c in all_of if "none" not in c]
    good = sum(not c["wrong"] for c in all_of)
    print(f"{good} of {len(all_of)} cases the same; {len(all_of) - len(ran)} of them the original does not begin with; the fewest registers seen, {min(c['registers'] for c in ran if 'registers' in c)}")
    sys.exit(good != len(all_of))


if __name__ == "__main__":
    main()
