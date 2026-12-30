#!/usr/bin/env python3
"""Whether our models of x86 processors answer CPUID as another program does: models-same.py MODELS.json OURS

MODELS.json is of models.py, taken in this same computer; OURS is the example `models` of crates/oxhive-engine-models."""
import collections, json, os, re, subprocess, sys, tempfile


def places(how):
    """Threads, cores, modules and dies of what `-smp` says."""
    words = how.split(",")
    given = dict(w.split("=") for w in words[1:])
    got = {k: int(given.get(k, 1)) for k in ("threads", "cores", "modules", "dies", "sockets")}
    if len(words) == 1:
        got["cores"] = int(words[0])
    return ",".join(str(got[k]) for k in ("threads", "cores", "modules", "dies"))


def ours(program, node, cases):
    """What ours says of each case: its warnings, how it fails and its leaves."""
    out = subprocess.run([program, node], input="".join(f"{c}\n" for c in cases), capture_output=True, text=True, check=True).stdout
    got = []
    for line in out.splitlines():
        if line.startswith("== "):
            got.append({"said": [], "leaves": []})
        elif line.startswith("said "):
            got[-1]["said"].append(line[5:])
        elif line.startswith("wrong "):
            got[-1]["wrong"] = line[6:]
        else:
            got[-1]["leaves"].append(line)
    assert len(got) == len(cases)
    return got


def told(program, node, d):
    """Whether ours says the same of its models to who manages them."""
    ours, bad = {"name": {}, "full": collections.defaultdict(dict), "static": collections.defaultdict(dict)}, 0
    for line in subprocess.run([program, node, "told"], capture_output=True, text=True, check=True).stdout.split("\n")[:-1]:
        kind, name, *rest = line.split("\t")
        if kind == "name":
            ours[kind][name] = rest
        else:
            ours[kind][name][rest[0]] = rest[1]
    word = lambda v: str(v).lower() if isinstance(v, bool) else str(v)
    theirs = {m["name"]: [m.get("alias-of", ""), word(m["deprecated"]), " ".join(m["unavailable-features"])] for m in d["models"]}
    for n in sorted(theirs.keys() | ours["name"].keys()):
        if theirs.get(n) != ours["name"].get(n):
            bad += 1
            if bad < 8:
                print(f"    {n}: original {theirs.get(n)}, ours {ours['name'].get(n)}")
    print(f"{len(theirs) - bad} of {len(theirs)} names the same")
    for how in ("full", "static"):
        differ = collections.defaultdict(list)
        for n, e in d[how].items():
            if "model" in e:
                a, b = {k: word(v) for k, v in e["model"]["props"].items() if k not in ("memory", "realized", "start-powered-off", "hotplugged")}, ours[how].get(n, {})
                for k in a.keys() | b.keys():
                    if a.get(k) != b.get(k):
                        differ[k].append((n, a.get(k), b.get(k)))
        for k, v in sorted(differ.items())[:40]:
            print(f"    {how} {k}: {len(v)} differ, as {v[0]}")
        print(f"What is said in {how} of {len(d[how])} models: {len(differ)} properties differ")
        bad += len(differ)
    return bad


def main():
    d = json.load(open(sys.argv[1]))
    bad = 0
    with tempfile.TemporaryDirectory() as at:
        with open(f"{at}/node", "w") as f:
            for leaf, sub, _, *regs in d.get("kernel", {}).get("leaves", []):
                line = " ".join(f"{n:x}" for n in (leaf, sub, *regs))
                f.write(f"offered {line}\n")
            for all_of in d.get("kernel", {}).get("own", []):
                f.write("own " + " ".join(f"{n:x}" for n in all_of) + "\n")
            if d.get("kernel", {}).get("khz"):
                f.write(f"khz {d['kernel']['khz']:x}\n")
            f.write(f"lmce {d.get('kernel', {}).get('mce', 0) >> 27 & 1}\n")
            f.writelines(f"msr {k} {v:x}\n" for k, v in d.get("kernel", {}).get("msrs", {}).items())
        for how, all_of in d["cpuid"].items():
            node = ("tcg:" if how == "tcg" else "") + f"{at}/node"
            cases = []
            for name, v in all_of.items():
                cpu, smp, machine = (name.split(" ") + ["1", "pc-i440fx-10.0"][len(name.split(" ")) - 1:])[:3]
                # Without these it ended before the last leaf.
                if "leaves" in v and any(l.startswith("40000000") for l in v["leaves"]):
                    cases.append((name, "\t".join((machine.rsplit("-", 1)[1], places(smp), cpu)), v["leaves"]))
            same, by_leaf = 0, collections.defaultdict(list)
            for (name, _, theirs), got in zip(cases, ours(sys.argv[2], node, [c[1] for c in cases])):
                # What is said to Windows is of who speaks as Hyper-V.
                keep = lambda lines: {l.split(" ")[0]: l.split(" ", 1)[1] for l in lines if not ("hv-" in name and l.startswith("4"))}
                a, b = keep(theirs), keep(got["leaves"])
                differ = sorted(k for k in a.keys() | b.keys() if a.get(k) != b.get(k))
                same += not differ
                if "wrong" in got:
                    print(f"{how} {name}: ours does not begin: {got['wrong'][:300]}")
                    continue
                for k in differ:
                    by_leaf[k].append((name, a.get(k), b.get(k)))
            bad += len(cases) - same
            before = None
            for k, them in sorted(by_leaf.items()):
                if before == (k[:8], len(them)):
                    continue
                before = (k[:8], len(them))
                print(f"{how} {k}: {len(them)} differ: {', '.join(n for n, *_ in them[:6])}")
                kinds = collections.OrderedDict(((a, b), n) for n, a, b in them)
                for (a, b), n in list(kinds.items())[:4]:
                    print(f"    original {a}\n    ours     {b}  {n}")
            print(f"CPUID with {how}: {same} of {len(cases)} the same")
        for how, key in (("tcg", "processors"), ("kvm", "processors_kvm")):
            print(f"What is said of the models with {how}:")
            bad += told(sys.argv[2], ("tcg:" if how == "tcg" else "") + f"{at}/node", d[key])
        # What each one warns of, and in which order.
        said = d["said"]
        half = len(said) // 2
        for how, some in (("tcg", said[:half]), ("kvm", said[half:])):
            cut = lambda lines: [re.sub(r"^[^ ]*: (warning: )?", "", l) for l in lines]
            same = 0
            got = ours(sys.argv[2], ("tcg:" if how == "tcg" else "") + f"{at}/node", [f"10.0\t1,1,1,1\t{s['cpu']}{more}" for s in some for more in ("", ",enforce=on")])
            for n, s in enumerate(some):
                for theirs, o in ((s["said"], got[2 * n]), (s["enforced"], got[2 * n + 1])):
                    theirs = cut(theirs)
                    mine = o["said"]
                    if "wrong" in o:
                        first, *rest = o["wrong"].split(" / ")
                        mine = rest + [first]
                    same += theirs == mine
                    if theirs != mine:
                        bad += 1
                        print(f"{how} {s['cpu'][:60]}: original says {len(theirs)}, ours {len(mine)}")
                        for l in [f"- {l}" for l in theirs if l not in mine][:5] + [f"+ {l}" for l in mine if l not in theirs][:5]:
                            print(f"    {l[:200]}")
            print(f"Warnings with {how}: {same} of {2 * len(some)} the same")
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
