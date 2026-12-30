#!/usr/bin/env python3
"""Writes crates/oxhive-engine-models/src/others.txt: the models of processor of the architectures that are not x86, from what the program that is taken as the model answers: others-data.py ANSWERS >FILE

ANSWERS is the folder of answers.py, with one file for each architecture."""
import glob, json, lzma, os, sys

HEAD = """# The models of processor of the architectures that are not x86: their names and their properties, and what is said of each one. What each one does belongs to its translator.
# Written by packaging/engine/others-data.py from what a QEMU 10.0.16 that runs answers to query-cpu-definitions, query-cpu-model-expansion, qom-list-types and qom-list-properties.
# @ ARCHITECTURE... | what the name of its type ends in | `told` if query-cpu-definitions is there, and which kinds of query-cpu-model-expansion
#   Its names, those that can go in a guest that moves as they are; NAME=THE-ONE-THAT-IT-IS, with ! if it is old, * if it is always the same, ~ if it depends on the computer
# : MODEL... : its properties, NAME/TYPE or NAME/TYPE=WHAT-IT-HAS; `all` are those of every one
# full or static MODEL : what is said of it, NAME (true), -NAME (false) or NAME=VALUE; `< MODEL`, as that one but for what follows, where ^NAME is one that it does not have"""
# Those of every device, or that join it to others.
NOT = {"type", "realized", "hotplugged", "hotpluggable", "parent_bus", "memory", "start-powered-off", "legacy-memory", "description", "static", "migration-safe", "crash-information"}


def names(d):
    types, kids = d["types"], {}
    for n, t in types.items():
        kids.setdefault(t.get("parent"), []).append(n)
    def under(n):
        for k in kids.get(n, []):
            yield k
            yield from under(k)
    return {n: t for n, t in types.items() if n in set(under("cpu")) and not t.get("abstract")}


def value(v):
    return str(v).lower() if isinstance(v, bool) else str(v)


def rows(words, first):
    """In lines of up to 220 letters."""
    line = first
    for w in words:
        if len(line) + len(w) > 219 and line.strip():
            yield line
            line = "   "
        line += " " + w
    yield line


def properties(t):
    out = []
    for p in sorted(t["properties"], key=lambda p: p["name"]):
        if p["name"] in NOT or p["type"].startswith(("link<", "child<")):
            continue
        has = p.get("default-value")
        assert " " not in p["name"] + p["type"] + str(has)
        out.append(f"{p['name']}/{p['type']}" + ("" if has is None else f"={value(has)}"))
    return out


def one(d):
    p, types = d["processors"], names(d)
    told = p["models"] if isinstance(p["models"], list) else None
    kinds = {n.rsplit("-", 2)[-2] for n in types if n.count("-") > 1}
    # PowerPC of 64 bits, and those that have only one and a name for the kind of all.
    ends = f"-{kinds.pop()}-cpu" if len(kinds) == 1 else "-cpu"
    if told:
        # Where each name ends the same.
        for e in sorted({m["typename"][len(m["name"]):] for m in told if m["typename"].startswith(m["name"] + "-")}, key=len):
            if all(m["typename"].endswith(e) for m in told if m["typename"]):
                ends = e
    short = lambda n: n[: -len(ends)] if n.endswith(ends) else n
    kinds = [k for k in ("full", "static") if told and any("model" in v for v in p[k].values())]
    lines = [" | ".join([ends, " ".join((["told"] if told is not None else []) + kinds)]).rstrip()]
    if told is not None:
        words = []
        for m in sorted(told, key=lambda m: m["name"]):
            # In PowerPC the type is said only of those that are another name of one.
            of = short(m["typename"]) or m["name"]
            words.append(m["name"] + (f"={of}" if of != m["name"] else "") + "!" * m["deprecated"] + "*" * m["static"] + "~" * (m.get("migration-safe") is False))
    else:
        words = sorted(short(n) for n in types)
    lines += rows(words, "   ")
    has = {short(n): properties(t) for n, t in types.items() if isinstance(t["properties"], list)}
    if has:
        every = set.intersection(*(set(h) for h in has.values()))
        if every:
            lines += rows(sorted(every), ": all :")
        groups = {}
        for n, h in sorted(has.items()):
            groups.setdefault(tuple(x for x in h if x not in every), []).append(n)
        for h, them in groups.items():
            if h:
                lines += rows(h, f": {' '.join(them)} :")
    for k in kinds:
        before = {}
        for n, v in p[k].items():
            if "model" not in v:
                continue
            now = {a: b for a, b in v["model"].get("props", {}).items() if a not in NOT}
            if v["model"]["name"] != n:
                now["*"] = v["model"]["name"]
            word = lambda a, b: a if b is True else f"-{a}" if b is False else f"{a}={b}"
            best = [word(a, b) for a, b in sorted(now.items())]
            for other, was in before.items():
                change = ["<", other] + [word(a, b) for a, b in sorted(now.items()) if a not in was or was[a] != b] + [f"^{a}" for a in sorted(was) if a not in now]
                if len(change) < len(best):
                    best = change
            before[n] = now
            lines += rows(best, f"{k} {n} :")
    return "\n".join(lines)


def main():
    found = {}
    for f in sorted(glob.glob(f"{sys.argv[1]}/*.json.xz")):
        name = os.path.basename(f)[: -len(".json.xz")]
        if name.endswith("cpuid") or name in ("x86_64", "i386", "ppc64le"):
            continue
        with lzma.open(f) as f:
            found.setdefault(one(json.load(f)), []).append(name)
    print(HEAD)
    for text, them in found.items():
        print(f"@ {' '.join(them)} | {text}")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    main()
