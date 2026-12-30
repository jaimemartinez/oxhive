#!/usr/bin/env python3
"""Turns what models.py gathered from a QEMU that runs into the data of oxhive-engine-models: models-data.py IN.json >crates/oxhive-engine-models/src/data.rs"""
import json, re, sys

d = json.load(open(sys.argv[1]))
TCG, KVM = (d[k]["full"] for k in ("processors", "processors_kvm"))
REGS = {"EAX": "Eax", "EBX": "Ebx", "ECX": "Ecx", "EDX": "Edx"}
HOST = [0x10a, 0xcf, 0x345, 0x48e, 0x48b, 0x48d, 0x48f, 0x490, 0x485, 0x48c, 0x480, 0x491]
# Of its document: Documentation/virt/kvm/x86/cpuid.rst. The translator says nothing of them.
KVM_BITS = {0: "kvmclock", 1: "kvm-nopiodelay", 2: "kvm-mmu", 3: "kvmclock", 4: "kvm-asyncpf", 5: "kvm-steal-time", 6: "kvm-pv-eoi", 7: "kvm-pv-unhalt", 9: "kvm-pv-tlb-flush", 10: "kvm-asyncpf-vmexit",
            11: "kvm-pv-ipi", 12: "kvm-poll-control", 13: "kvm-pv-sched-yield", 14: "kvm-asyncpf-int", 15: "kvm-msi-ext-dest-id", 24: "kvmclock-stable-bit"}
FIRST = ("pni", "pclmulqdq", "sse4.1", "sse4.2", "nx", "fxsr-opt", "lm")

words = [(w["cpuid-input-eax"], w.get("cpuid-input-ecx"), w["cpuid-register"]) for w in reversed(d["alone"]["avx2"]["feature-words"])]
at = words.index((0x14, 0, "ECX"))
words[at:at] = HOST


def bits_of(feature):
    v = d["alone"][feature]
    if "wrong" in v:
        return {}, None
    said = [m for m in (re.search(r": (CPUID\.|MSR\()(\w+?)H\S*?\.([^\s\]]+) \[bit (\d+)\]", l) for l in v["said"]) if m]
    names = {m[3] for m in said}
    got = {}
    for k in ("feature-words", "filtered-features"):
        for w in v[k]:
            key = (w["cpuid-input-eax"], w.get("cpuid-input-ecx"), w["cpuid-register"])
            for b in range(32):
                # The components of XSAVE follow from the features, and are not one.
                if w["features"] >> b & 1 and key[:2] != (0xd, 0):
                    got[words.index(key), b] = None
    for m in said:
        if m[1] == "MSR(":
            got[words.index(int(m[2], 16)), int(m[4])] = None
        elif not got:
            # One that leans on another goes off before it is written anywhere: only what is said tells it.
            text = re.search(r"CPUID\.(\w+)H:(\w+)", m.string)
            near = [n for n, w in enumerate(words) if isinstance(w, tuple) and w[0] == int(text[1], 16) and w[2] == text[2]]
            got[pick(near, m[3]), int(m[4])] = None
    return got, next(iter(names), None)


def pick(near, name):
    """Several subleaves of a leaf are written in the same way."""
    if len(near) == 1:
        return near[0]
    sub = {"fred": 1, "avx10": 1, "sgx1": 0, "sgx2": 0}.get(name)
    if sub is None:
        sub = 1 if name.startswith("sgx-") and name not in ("sgx-exinfo",) else 0
    if name == "sgx-edeccssa":
        sub = 0
    return next(n for n in near if (words[n][1] or 0) == sub)


table = {}
for f, v in TCG["base"]["model"]["props"].items():
    if v is not False or f not in d["alone"]:
        continue
    got, name = bits_of(f)
    for place in got:
        table.setdefault(place, []).append((f == name, f))
ours = words.index((0x40000001, None, "EAX"))
for b, name in KVM_BITS.items():
    table[ours, b] = [(True, name)] + [(False, o) for o in d["alone"] if o.replace("_", "-") == name and o != name]


def order(x):
    said, name = x
    return (not said, name not in FIRST, "_" in name, "." not in name, name)


table = {k: [x[1] for x in sorted(v, key=order)] for k, v in table.items()}
place = {}
for k, names in table.items():
    for x in names:
        place.setdefault(x, []).append(k)


def text(s):
    return json.dumps(s)


out = ["// Public: what a QEMU that runs answers to anybody who asks it, gathered by packaging/engine/models.py and written by packaging/engine/models-data.py", "//! Of " + d["version"].replace("QEMU emulator version ", "the program: ") + ". Do not change it by hand.",
       "use crate::words::{At, Changes, Reg::*, Word};", "", f"pub(crate) const COUNT: usize = {len(words)};", "pub(crate) static WORDS: [Word; COUNT] = ["]
for n, w in enumerate(words):
    where = f"At::Msr({w:#x})" if isinstance(w, int) else f"At::Leaf({w[0]:#x}, {w[1] or 0}, {REGS[w[2]]})"
    names = ", ".join(f"({b}, &[{', '.join(map(text, names))}])" for (m, b), names in sorted(table.items()) if m == n)
    out.append(f"    Word {{ at: {where}, names: &[{names}] }},")
out += ["];", ""]

SAME = ("level", "xlevel", "xlevel2", "min-level", "min-xlevel", "min-xlevel2", "level-func7")
out += ["/// One version of a model: its numbers, and its features by the place of their word.", "pub(crate) struct Version {", "    pub number: u8,", "    pub family: u32,", "    pub model: u32,", "    pub stepping: u32,", "    /// The highest leaves by itself: `level`, `xlevel` and `xlevel2`.",
        "    pub levels: [u32; 3],", "    pub avx10: u8,", "    pub vendor: &'static str,", "    pub id: &'static str,", "    /// Whether it has caches of its own.", "    pub caches: bool,", "    pub has: &'static [(u8, u64)],", "}",
        "pub(crate) struct Model {", "    pub name: &'static str,", "    pub deprecated: bool,", "    /// The versions, and the other names of some of them.", "    pub versions: &'static [Version],", "    pub others: &'static [(&'static str, u8)],", "}", "pub(crate) static MODELS: &[Model] = &["]
listed = {m["name"]: m for m in d["processors"]["models"]}
others = {}
last = d["aliases"]["microvm"]
for name, to in d["aliases"]["pc-q35-10.0"].items():
    base, v = to.rsplit("-v", 1)
    if name != base:
        others.setdefault(base, []).append((name, int(v)))
known = {}
for name in listed:
    m = re.fullmatch(r"(.*)-v(\d+)", name)
    if m:
        known.setdefault(m[1], []).append(int(m[2]))
for name in sorted(known, key=str.lower):
    rows = []
    for v in sorted(known[name]):
        t, k = TCG[f"{name}-v{v}"]["model"]["props"], KVM[f"{name}-v{v}"]["model"]["props"]
        has = {}
        for f, on in t.items():
            # The translator takes `vme` away from all of them, and KVM does not.
            if f in place and (k[f] if f == "vme" else on) is True:
                for w, b in place[f]:
                    has[w] = has.get(w, 0) | 1 << b
        bare = d.get("bare", {}).get(f"{name}-v{v}", {})
        levels = [bare.get(x, min(t[x], k[x])) for x in ("min-level", "min-xlevel", "min-xlevel2")]
        has = ", ".join(f"({w}, {x:#x})" for w, x in sorted(has.items()))
        rows.append(f"        Version {{ number: {v}, family: {t['family']}, model: {t['model']}, stepping: {t['stepping']}, levels: [{levels[0]:#x}, {levels[1]:#x}, {levels[2]:#x}], avx10: {t['avx10-version']}, vendor: {text(t['vendor'])}, id: {text(t['model-id'])}, "
                    f"caches: {str(not t['legacy-cache']).lower()}, has: &[{has}] }},")
    also = ", ".join(f"({text(n)}, {v})" for n, v in sorted(others.get(name, [])))
    out += [f"    Model {{ name: {text(name)}, deprecated: {str(listed[f'{name}-v1']['deprecated']).lower()}, others: &[{also}], versions: &["] + rows + ["    ] },"]
out += ["];", ""]


def number(name):
    return [int(x) for x in name.rsplit("-", 1)[1].split(".")]


# What each version of the machine changes, from the newest: it holds for that version and for all those before.
out += ["/// What a machine of a version, and those before it, changes: whose (empty for all), what, and how it is. The last one wins.", "pub(crate) static SINCE: &[Changes] = &["]
seen = []
for m in sorted((m for m in d["machines"] if re.fullmatch(r"pc-q35-\d+\.\d+", m["name"])), key=lambda m: number(m["name"]), reverse=True):
    new = []
    for p in m["compat-props"]:
        kind = p["qom-type"]
        if kind.endswith("x86_64-cpu"):
            row = (kind[:-len("x86_64-cpu")].rstrip("-"), p["property"], p["value"])
            if row not in seen:
                seen.append(row)
                new.append(row)
    if new:
        a, b = number(m["name"])
        out.append(f"    (({a}, {b}), &[{', '.join('(' + ', '.join(map(text, r)) + ')' for r in new)}]),")
out += ["];", ""]
gives = next(x for x in d["said"] if x["cpu"].startswith("base,") and any("TCG" in l for l in x["said"]))
lacks = {(m[1], int(m[2])) for m in (re.search(r"(?:\)|E.X)\.([^\s\]]+) \[bit (\d+)\]", l) for l in gives["said"]) if m}
asked = {x.split("=")[0] for x in gives["cpu"].split(",")[1:]}
have = {}
for (w, b), names in table.items():
    if asked & set(names) and not any((x, b) in lacks for x in names) and w != ours:
        have[w] = have.get(w, 0) | 1 << b
out += ["/// What the translator of that program can give. Ours, when it is there, says its own.", "pub(crate) static TRANSLATED: &[(u8, u64)] = &[" + ", ".join(f"({w}, {x:#x})" for w, x in sorted(have.items())) + "];"]
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("\n".join(out))
print(f"{len(words)} words, {sum(map(len, table.values()))} names, {sum(map(len, known.values()))} versions of {len(known)} models", file=sys.stderr)
