#!/usr/bin/env python3
"""Which files of QEMU may be taken over to our engine, by what each one says of itself, and that ours come from no other.

    packaging/engine/licences.py sort QEMU.tar.xz   writes docs/engine-specs/TAKE.tsv, LOOKED.tsv, ASK.tsv and REST.txt
    packaging/engine/licences.py clean QEMU.tar.xz FOLDER   takes out only the files of TAKE.tsv: all that whoever writes may see
    packaging/engine/licences.py check              every module of the crates oxhive-engine* says where it comes from, and may

A module begins with one line or more of these, before any code:

    // From: hw/some/file.c           taken over. The file is in TAKE.tsv or LOOKED.tsv, and its notices of copyright follow
    // Spec: docs/engine-specs/x.md   written from that description, by somebody who has not opened the source of QEMU
    // Public: a document             written from a document that anybody can read, or from a crate that is named
    // Own                            nothing of QEMU: only what holds the rest together

When in doubt a file is GPL. Nobody has to believe this script: it prints nothing of the files, and a person can open the header of any in TAKE.tsv."""
import collections, glob, os, re, sys, tarfile

VERSION = "10.0.16"
SPECS = "docs/engine-specs"
CRATES = "crates/oxhive-engine"  # and all that begin like it
# A choice between several counts if one of them is here.
FREE = {"MIT", "MIT-0", "ISC", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "CC0-1.0", "Unlicense", "Zlib", "FSFAP"}
SPDX = re.compile(r"SPDX-License-Identifier:\s*([^\n]+)")
GRANTS = {
    "MIT": r"permission is hereby granted, free of charge, to any person obtaining a copy",
    "BSD": r"redistribution and use in source and binary forms, with or without modification, are permitted|licensed under the terms of the [23]-clause bsd licen[cs]e",
    "ISC": r"permission to use, copy, modify, and(?:/or)? distribute this (?:software|file)",
    "CC0": r"creativecommons\.org/publicdomain/zero",
    # The short one of GNU: its notice stays in the file.
    "FSFAP": r"copying and distribution of this file, with or without modification, are permitted in any medium without royalty provided the copyright notice and this notice are preserved",
}
# Anywhere in the file: the later changes of many files with a free header are GPL, and it is said below it.
NOT_FREE = re.compile(r"\bA?GPL|\bL?GPL|general public licen|mozilla public|see the copying file", re.I)
# Free, but something for a person to look at first.
DOUBTS = {
    "it says that it comes from somewhere else": r"\b(?:based (?:up)?on|derived from|cop(?:ied|y) (?:from|of (?:the )?(?:code|file))|taken from|adapted from|ported from|borrowed from|stolen from|lifted from|inspired by|cribbed from)\b",
    "it asks to be named in advertisements": r"all advertising materials mentioning",
    "it forbids some use": r"non-?commercial|may not be (?:sold|used)|not for resale",
    "it only says public domain": r"\Zx",
}
INCLUDES = re.compile(r'^\s*#\s*include\s+"([^"]+(?:\.inc|\.c|\.def|template\.h))"', re.M)
# Files in doubt that were looked at again: path -> (what it says of where it comes from, what was found). They are used, and they stay in a list of their own, LOOKED.tsv,
# because the describer looked at them and not a person. Whoever reviews the licences before anything is published begins there. One that comes to be in doubt is taken
# out of here: it is GPL again, and its writer has to be told.
LOOKED = {
    "block/amend.c": ("Heavily based on create.c", "block/create.c is MIT, in TAKE.tsv"),
    "block/qcow2-bitmap.c": ("This file is derived from qcow2-snapshot.c, original copyright: 2004-2006 Fabrice Bellard", "block/qcow2-snapshot.c is MIT, in TAKE.tsv, and its header has that same copyright; the coordinator read both headers too"),
    "hw/arm/olimex-stm32-h405.c": ("implementation is derived from netduinoplus2", "hw/arm/netduinoplus2.c is MIT, in TAKE.tsv"),
    "hw/arm/stm32f100_soc.c": ("implementation is derived from stm32f205_soc", "hw/arm/stm32f205_soc.c is MIT, in TAKE.tsv"),
    "hw/arm/stm32vldiscovery.c": ("implementation is derived from netduinoplus2", "hw/arm/netduinoplus2.c is MIT, in TAKE.tsv"),
    "hw/char/sh_serial.c": ("Based on serial.c - QEMU 16450 UART emulation", "hw/char/serial.c is MIT, in TAKE.tsv"),
    "hw/i386/pc_q35.c": ("This is based on pc.c, but heavily modified", "pc.c is MIT, in 10.0.16 and in 1.2, before this one was made"),
    "hw/ide/core.c": ("These values were based on a Seagate ST3500418AS but have been modified", "It is a table of what a drive that was on sale says of itself, not code of others"),
    "hw/intc/openpic.c": ("Based on OpenPic implementations", "What it names after that are user manuals of Motorola, not code of others. Its header file says no licence: it is not in the folder of who writes, and mac.md has what is needed"),
    "hw/isa/lpc_ich9.c": ("This is based on piix.c, but heavily modified", "No file had that name when this one was made: in 1.2 they were hw/piix_pci.c and hw/piix4.c, both MIT, as hw/isa/piix.c is in 10.0.16"),
    "hw/misc/macio/pmu.c": ("Based on the CUDA device", "hw/misc/macio/cuda.c is MIT, in TAKE.tsv, with those same authors. Its header file says no licence and has a table: it is not in the folder of who writes, and mac.md has what is needed"),
    "hw/net/xgmac.c": ("derived from the Xilinx AXI-Ethernet by Edgar E. Iglesias", "hw/net/xilinx_axienet.c is MIT, in TAKE.tsv, and its header has that same author"),
    "hw/pci-host/gpex.c": ("Code loosely based on q35.c", "q35.c is MIT and is in this same list"),
    "hw/pci-host/q35.c": ("This is based on piix.c, but heavily modified", "The same as lpc_ich9.c; what hw/piix_pci.c had of this is hw/pci-host/i440fx.c in 10.0.16, MIT too"),
    "hw/usb/dev-audio.c": ("lousely based on usb net device code", "hw/usb-net.c is MIT in 0.12, and hw/usb/dev-network.c in 10.0.16"),
    "hw/usb/dev-wacom.c": ("Based on hw/usb-hid.c", "It is MIT in 0.12, and hw/usb/dev-hid.c in 10.0.16"),
    "system/vl.c": ("(it includes qemu-options.def)", "That piece, the list of options, comes from qemu-options.hx, which says no licence: it is not in the folder of who writes, and command-line.md has what is needed"),
}


def flat(text):
    return re.sub(r"[\s*#/;\"']+", " ", text).lower()


def heading(text):
    """What a file says before its code: comments, preprocessor and empty lines from the beginning."""
    out, inside, end = [], False, "*/"
    for line in text.split("\n"):
        s = line.strip()
        if inside:
            out.append(s)
            inside = end not in s
        elif s.startswith(("/*", "<!--")):
            end = "-->" if s[0] == "<" else "*/"
            out.append(s)
            inside = end not in s
        elif not s or s.startswith(("//", "#", "*", "@c", "..", ";", "!", "--", '"""', "'''", "dnl", "%", "<?xml")):
            out.append(s)
        else:
            break
    return "\n".join(out)


def free_choice(expression):
    """Whether one of the alternatives needs only free licences. The brackets of the kernel are only around one alternative."""
    words = expression.strip().rstrip("*/-> \"'\\").strip()
    for one in re.split(r"\s+OR\s+", words):
        if "(" in one.strip().lstrip("(") and " AND " in one:
            continue
        if all(p.strip(" ()") in FREE for p in re.split(r"\s+AND\s+", one)):
            return True
    return False


def of(text):
    """(take, ask or rest, licence, why)."""
    top = heading(text)
    said = [m.strip().rstrip("*/-> \"'\\").strip() for m in SPDX.findall(top)]
    grants = [n for n, r in GRANTS.items() if re.search(r, flat(top).replace("  ", " "))]
    if said:
        if not all(map(free_choice, said)):
            return "rest", " AND ".join(sorted(set(said))), ""
        licence = " AND ".join(sorted(set(said)))
        # The choice names the GPL by itself; the rest of the file may not.
        others = SPDX.sub("", text)
    elif grants:
        licence, others = "+".join(grants), text
    elif "public domain" in flat(top):
        licence, others = "public domain", text
        if not NOT_FREE.search(others):
            return "ask", licence, "it only says public domain"
    else:
        return "rest", "", ""
    if NOT_FREE.search(others):
        # Not even in doubt: there is something GPL inside, or that says so.
        return ("ask" if said else "rest"), licence, "it names a licence that is not free"
    for why, r in DOUBTS.items():
        # One of the conditions of the BSD licences speaks of the products that are derived from the file.
        if re.search(r, flat(top).replace("products derived from this", "")):
            return "ask", licence, why
    return "take", licence, ""


def sort(archive):
    kinds, texts = {}, {}
    with tarfile.open(archive) as t:
        for m in t:
            path = m.name.split("/", 1)[-1]
            # The firmware: programs of others, each with its licence, that no engine takes anything from.
            if not m.isfile() or path.startswith("roms/"):
                continue
            raw = t.extractfile(m).read(4 << 20)
            text = "" if b"\0" in raw[:8000] else raw.decode("utf-8", "replace").replace("\r\n", "\n")
            kinds[path] = of(text)
            if kinds[path][0] != "rest":
                texts[path] = text
    assert len(kinds) > 8000, "that is not the source of QEMU"
    # One that is made of pieces is only as free as its pieces.
    again = True
    while again:
        again = False
        for path, text in texts.items():
            if kinds[path][0] != "take":
                continue
            for name in INCLUDES.findall(text):
                near = [os.path.normpath(os.path.join(d, name)).replace("\\", "/") for d in (os.path.dirname(path), "", "include")]
                found = [n for n in near if n in kinds]
                if not found or kinds[found[0]][0] != "take":
                    kinds[path] = ("ask", kinds[path][1], f"a piece of it is {name}, which is not free or was not found")
                    again = True
                    break
    for path, said in LOOKED.items():
        assert kinds[path][0] == "ask", f"{path} is not in doubt"
        kinds[path] = ("looked", kinds[path][1], *said)
    os.makedirs(SPECS, exist_ok=True)

    def table(name, kind, words):
        with open(f"{SPECS}/{name}", "w", encoding="utf-8", newline="\n") as f:
            f.write(f"# QEMU {VERSION}. {words} Written by packaging/engine/licences.py: do not change it by hand.\n")
            for p in sorted(p for p in kinds if kinds[p][0] == kind):
                f.write("\t".join([p, *kinds[p][1:]]).rstrip() + "\n")

    table("TAKE.tsv", "take", "Files that may be taken over, with the licence of their own header.")
    table("LOOKED.tsv", "looked", "Free by their header, and used. LOOKED AT BY THE DESCRIBER, NOT BY A PERSON: the review of the licences begins here. File, licence, what it says of its origin, what was found.")
    table("ASK.tsv", "ask", "Free by their header, with something to look at. Until a person does, they are GPL.")
    folders = collections.defaultdict(list)
    for p in kinds:
        if kinds[p][0] == "rest":
            folders[os.path.dirname(p) or "."].append(os.path.basename(p))
    with open(f"{SPECS}/REST.txt", "w", encoding="utf-8", newline="\n") as f:
        f.write(f"# QEMU {VERSION}. Everything else but the folder roms: GPL, LGPL, or without a word, which is GPL-2.0-or-later.\n")
        f.write("# Only who describes may open these. Written by packaging/engine/licences.py: do not change it by hand.\n")
        for d in sorted(folders):
            f.write(f"{d}: {' '.join(sorted(folders[d]))}\n")
    print({k: sum(v[0] == k for v in kinds.values()) for k in ("take", "looked", "ask", "rest")}, "of", len(kinds))


def to_take():
    """What who writes may have: TAKE.tsv and LOOKED.tsv."""
    out = set()
    for name in ("TAKE.tsv", "LOOKED.tsv"):
        with open(f"{SPECS}/{name}", encoding="utf-8") as f:
            out |= {l.split("\t")[0].strip() for l in f if not l.startswith("#")}
    return out


def clean(archive, folder):
    take, done = to_take(), 0
    os.makedirs(folder)
    with tarfile.open(archive) as t:
        for m in t:
            path = m.name.split("/", 1)[-1]
            if m.isfile() and path in take:
                os.makedirs(os.path.join(folder, os.path.dirname(path)), exist_ok=True)
                with open(os.path.join(folder, path), "wb") as out:
                    out.write(t.extractfile(m).read())
                done += 1
    assert done == len(take), f"only {done} of {len(take)} were there"
    print(f"{done} files, all of them free, in {folder}")


def check():
    take = to_take()
    with open(f"{SPECS}/RECORD.md", encoding="utf-8") as f:
        record = f.read()
    bad, seen = [], 0
    for at, below, files in (w for c in sorted(glob.glob(CRATES + "*")) for w in os.walk(c)):
        below[:] = [d for d in below if d != "target"]
        for f in files:
            path = os.path.join(at, f).replace("\\", "/")
            if not f.endswith((".rs", ".S", ".s", ".c", ".h", ".inc")):
                continue
            seen += 1
            with open(path, encoding="utf-8") as t:
                bad += [f"{path}: {w}" for w in wrong(t.read(), take, record, os.path.exists)]
    if bad:
        sys.exit("Modules of the engine that do not say where they come from, or may not:\n  " + "\n  ".join(bad))
    print(f"{seen} modules of the engine say where they come from")


def wrong(text, take, record, there):
    top = []
    for line in text.split("\n"):
        if line.strip() and not line.startswith("//"):
            break
        top.append(line)
    top = "\n".join(top)
    origins = re.findall(r"^// (From|Spec|Public): *(.*?) *$", top, re.M)
    if not origins and not re.search(r"^// Own$", top, re.M):
        yield "it does not say it"
    for kind, what in origins:
        if not what:
            yield f"{kind} what"
        elif kind == "From":
            if what not in take:
                yield f"{what} is not in TAKE.tsv or LOOKED.tsv"
            if not re.search(r"^//.*copyright", top, re.M | re.I):
                yield f"the notices of {what} are missing"
        elif kind == "Spec":
            if not (what.startswith(SPECS + "/") and there(what)):
                yield f"there is no description {what}"
            elif what.rsplit("/", 1)[1] not in record:
                yield f"{what} is not in RECORD.md"


def test():
    mit = "/*\n * Copyright (c) 2004 X\n *\n * Permission is hereby granted, free of charge, to any person obtaining a copy\n * of this software\n */\n"
    assert of(mit + "int x;\n")[0] == "take"
    assert of(mit + "/* Contributions after 2012 are under the GNU GPL, version 2 */\nint x;")[0] == "rest"
    assert of(mit + "int x;\n/* this part: see the COPYING file */")[0] == "rest"
    assert of(mit.replace("2004 X", "2004 X\n * Based on the driver of Y"))[0] == "ask"
    bsd = "/* Redistribution and use in source and binary forms, with or without\n * modification, are permitted. Not to promote products derived from this software */\n"
    assert of(bsd)[0] == "take" and of(bsd + "/* derived from x.c */\n")[0] == "ask"
    assert of("/* This file is licensed under the terms of the 3-clause BSD license */\n")[0] == "take"
    assert of("int x;\n" + mit)[0] == "rest"
    xml = '<?xml version="1.0"?>\n<!-- Copyright (C) 2008 X\n\n     Copying and distribution of this file, with or without modification,\n     are permitted in any medium without royalty provided the copyright\n     notice and this notice are preserved.  -->\n<feature/>'
    assert of(xml)[:2] == ("take", "FSFAP") and of(xml.replace("Copying and", "Under the GNU GPL. Copying and"))[0] == "rest"
    assert of("int x;")[0] == "rest" and of("")[0] == "rest"
    assert of("/* SPDX-License-Identifier: MIT */\n")[0] == "take"
    assert of("/* SPDX-License-Identifier: GPL-2.0-or-later */\n" + mit)[0] == "rest"
    assert of("/* SPDX-License-Identifier: ((GPL-2.0 WITH Linux-syscall-note) OR BSD-3-Clause) */\n")[0] == "take"
    assert of("/* SPDX-License-Identifier: MIT AND GPL-2.0-only */\n")[0] == "rest"
    assert of("/* SPDX-License-Identifier: LGPL-2.1-or-later */\n")[0] == "rest"
    assert of("/* This file is in the public domain */\n")[0] == "ask"
    take, record = {"tcg/a.c"}, "a.md"
    no = lambda t: list(wrong(t, take, record, lambda p: p.endswith(("a.md", "b.md"))))
    assert not no("// From: tcg/a.c\n// Copyright (c) X\n\nfn a() {}") and not no("// Own\nfn a() {}")
    assert not no("// Spec: docs/engine-specs/a.md\n// Public: the data sheet\nfn a() {}")
    for t in ("fn a() {}", "// From: tcg/a.c\nfn a() {}", "// From: hw/b.c\n// Copyright\n", "// Spec: docs/engine-specs/b.md\n", "// Spec: docs/engine-specs/c.md\n", "// Public:\nfn a() {}", "fn a() {}\n// Own\n"):
        assert no(t), t


if __name__ == "__main__":
    test()
    what, given = sys.argv[1:2], [os.path.abspath(a) for a in sys.argv[2:]]
    os.chdir(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
    if what == ["sort"] and len(given) == 1:
        sort(*given)
    elif what == ["clean"] and len(given) == 2:
        clean(*given)
    elif what == ["check"] and not given:
        check()
    else:
        sys.exit(__doc__)
