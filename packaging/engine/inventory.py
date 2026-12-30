#!/usr/bin/env python3
"""Every test of QEMU, the part of the engine that it judges, and whether ours passes it: inventory.py RAW.json [--check]

RAW.json is what judge.sh writes. It makes docs/engine-specs/CASES.tsv, with the name of each one, and TESTS.md, whose TOTAL is the only one that is told; with --check it only says whether
that page is as this program would write it. What ours passes is read from docs/engine-specs/PASSED.tsv: kind, target, program, case. Only what
is there counts as passed."""
import collections, json, os, re, sys

HERE = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/engine-specs"))
PARTS = {1: "The disk tools", 2: "The ground", 3: "A Linux that starts", 4: "All that Oxhive gives to a machine", 5: "Moves, sleep, copies", 6: "Windows and what comes from others",
         7: "Translation", 8: "ARM machines", 9: "Old PCs and their devices", 10: "The other architectures", 11: "The rest of the tools"}
KINDS = {"qtest": "Devices and machines, by its own protocol (`qtest`)", "unit": "Of its functions, from inside (`unit`)", "schema": "The language of its schemas (`qapi-schema`)",
         "decode": "Its reader of instructions (`decodetree`)", "float": "Floating point (`softfloat`)", "func": "Whole systems started (`functional`)", "tcg": "Instructions and programs (`tcg`)", "disk": "Disks (`iotests`)"}
# These join its own functions or its own tools, so they cannot run against another program: each has one of ours beside it that proves the same.
INSIDE = ("unit", "schema", "decode", "float")
# Which part a program of tests waits for in a PC. A name that is not here stops this program: nothing is left without its part.
PC = {
    2: "machine-none-test qmp-test qmp-cmd-test readconfig-test empty_cpu_model version",
    3: "boot-serial-test rtc-test i440fx-test q35-test lpc-ich9-test tco-test fw_cfg-test bios-tables-test numa-test test-x86-cpuid-compat endianness-test boot-order-test device-plug-test i82801b11-test "
       "ioh3420-test vmcoreinfo-test vmgenid-test pvpanic-test pvpanic-pci-test acpi_bits cpu_queries x86_cpu_model_versions mem_addr_space linux_initrd virtio_version pc_cpu_hotplug_props x86_64_tuxrun i386_tuxrun",
    4: "ahci-test cpu-plug-test drive_del-test hd-geo-test cdrom-test pxe-test tpm-crb-test tpm-crb-swtpm-test tpm-tis-test tpm-tis-swtpm-test usb-hcd-uhci-test usb-hcd-ehci-test usb-hcd-xhci-test "
       "virtio-balloon-test fuzz-virtio-scsi-test vnc-display-test display-vga-test intel-hda-test netdev-socket virtio-net-failover test-netfilter test-filter-mirror test-filter-redirector virtio_balloon vnc "
       "info_usernet netdev_ethtool virtio_gpu x86_64_hotplug_blk x86_64_hotplug_cpu",
    5: "migration-test migration",
    6: "fuzz-e1000e-test",
    9: "ide-test fdc-test qom-test device-introspect-test test-hmp qos-test rtl8139-test fuzz-megasas-test fuzz-lsi53c895a-test fuzz-sb16-test fuzz-sdcard-test am53c974-test wdt_ib700-test ipmi-kcs-test ipmi-bt-test "
       "erst-test",
    11: "amd-iommu-test intel-iommu-test intel_iommu ivshmem-test cxl-test dbus-display-test x86_64_kvm_xen multiprocess x86_64_reverse_debug x86_64_replay i386_replay",
}
UNIT = {
    1: "block aio bdrv replication hbitmap image-locking write-threshold throttle thread-pool coroutine bufferiszero check-block-qdict nested-aio timed-average crypto-block iov",
    2: "check- error-report visitor cutils qapi qmp opts keyval logging yank char qdev uuid base64 authz crypto io- util fifo bitops bitcnt bitmap int128 div128 shift128 mul64 rcu rcutorture qdist qht qtree interval qgraph seccomp xml envlist",
    3: "resv-mem x86-topo smp-parse ptimer", 4: "dmabuf", 5: "vmstate xbzrle", 11: "qga xs-node",
}
WHERE = {w: p for p, names in PC.items() for w in names.split()}
ARM, OTHERS_FIRST = ("arm", "aarch64"), ("riscv32", "riscv64", "xtensa")


def group(target):
    return target.split("-")[0].removesuffix("_be") if target.startswith("aarch64") else target.split("-")[0]


def part(kind, target, name):
    if kind == "disk":
        return 1
    if kind == "schema":
        return 2
    if kind in ("decode", "float"):
        return 7
    if kind == "unit":
        for p, words in UNIT.items():
            if any(w in name for w in words.split()):
                return p
        sys.exit(f"no part for the unit test {name}")
    cpu = group(target)
    if kind == "tcg":
        return 7 if cpu in (*ARM, "armeb", "i386", "x86_64", *OTHERS_FIRST, "xtensaeb") else 10
    if cpu in ARM:
        return 8
    if cpu not in ("i386", "x86_64"):
        return 10
    if name not in WHERE:
        sys.exit(f"no part for {kind} {target} {name}")
    return WHERE[name]


def every(raw):
    """(kind, target, program, case) of each test."""
    LOST.clear()
    for t in raw["tests"]:
        suites, name = [s.split(":")[-1] for s in t["suites"]], t["name"]
        if any(s.startswith("block") for s in suites):
            continue  # They are those of `disk` with five of the formats.
        if "qtest" in suites:
            kind, (target, name) = "qtest", name.removeprefix("qtest-").split("/", 1)
        elif name.startswith("func-"):
            kind, (_, target, name) = "func", name.split("-", 2)
        else:
            kind = next((k for s, k in {"unit": "unit", "softfloat": "float", "softfloat-slow": "float", "decodetree": "decode", "qapi-schema": "schema"}.items() if s in suites), None)
            target = ""
            if not kind:
                sys.exit(f"what is {name}, of {suites}?")
        if not t["cases"]:
            LOST.append(f"{t['name']}: {t['wrong'].splitlines()[-1][:100] if t['wrong'] else 'nothing said'}")
        for c in t["cases"]:
            yield kind, target, name, c
    for t in raw["tcg"]:
        for c in t["cases"]:
            yield "tcg", t["name"], c.removeprefix("run-"), c
    for t in raw["iotests"]:
        for f in t["formats"]:
            for p in t["protocols"]:
                yield "disk", p, t["name"], f


LOST = []


def table(head, rows):
    return "\n".join(["| " + " | ".join(head) + " |", "|---" + "|---:" * (len(head) - 1) + "|"] + ["| " + " | ".join(f"{c:,}" if isinstance(c, int) else c for c in r) + " |" for r in rows])


def page(raw, passed):
    all_ = list(every(raw))
    twice = [k for k, n in collections.Counter(all_).items() if n > 1]
    if twice:
        sys.exit(f"these are counted twice: {twice[:5]}")
    strange = passed - set(all_)
    if strange:
        sys.exit(f"PASSED.tsv has what is not a test: {sorted(strange)[:5]}")
    kinds, parts, programs = collections.Counter(), collections.defaultdict(collections.Counter), collections.defaultdict(lambda: [0, 0, set()])
    done_kind, done_part = collections.Counter(), collections.Counter()
    for t in all_:
        kind, target, name, _ = t
        p = part(kind, target, name)
        kinds[kind] += 1
        parts[p][kind] += 1
        done_kind[kind] += t in passed
        done_part[p] += t in passed
        g = programs[p, kind, name if kind not in ("tcg", "disk") else target]
        g[0] += 1
        g[1] += t in passed
        g[2].add(target)
    total = len(all_)
    out = f"""# The tests of QEMU

Written by `packaging/engine/inventory.py`: do not change it by hand.

**Ours passes {len(passed):,} of {total:,}.** That is the only total. It is of QEMU 10.0.16, with everything that it can emulate and in the thorough mode of its tests.

{table(["Kind", "All", "Ours passes", "Run as they are"], [(KINDS[k], kinds[k], done_kind[k], "no: one of ours beside each" if k in INSIDE else "yes") for k in KINDS])}

How each one is counted:

- `qtest` and `unit`: each case that its programs say that they have in their thorough mode, once for each architecture.
- `functional`: each function of a file whose name begins with `test`, once for each architecture. One that a class takes from another is not seen.
- `tcg`: each program that would be built if there were a compiler for each architecture. Those of QEMU build fewer in most computers.
- `iotests`: each file, with each format and each protocol that it accepts by its own declaration. The cache, the way of reading and the options of an image
  do not multiply. QEMU registers with `meson` the same files for five of its formats, also those that they do not accept: those are not counted again.

Two that QEMU itself does not always pass, and it is not its fault: `bios-tables-test` of `i386` and `x86_64`, in the cases with 54 processors or more. In some
runners of GitHub (Intel Xeon 6975P-C, themselves machines) KVM refuses now and then the first entry of a processor that is well, with the error 7 of Intel.
`packaging/engine/manycpus.c` gets the same refusal there without any engine: 4 machines of 4,240, all with 200 processors and the interrupts in the kernel. QEMU
gets it far more often: about half of its machines with 130 processors, whatever its options. In three other runners (AMD EPYC, Intel Xeon 8573C) QEMU did not
get it in any of 300, and in an AMD EPYC those tests passed 48 of 48 times. What is wrong below, the kernel or what is under it, was not found. So that failure
counts only if it is repeated in a computer of another kind. Without KVM those cases do not exist.

## By parts

The parts are those of [the design](../ENGINE.md#the-parts). A test is in the part after which it can pass whole, so one that goes over every device is late.

{table(["Part", *(k for k in KINDS), "All", "Ours passes"], [(f"{p}. {PARTS[p]}", *(parts[p][k] for k in KINDS), sum(parts[p].values()), done_part[p]) for p in PARTS])}

## Each program

"""
    for p in PARTS:
        rows = [(f"`{name or '-'}`", kind, str(len(targets)) if kind in ("qtest", "func") else "", n, good) for (q, kind, name), (n, good, targets) in sorted(programs.items()) if q == p]
        out += f"### {p}. {PARTS[p]}\n\n" + table(["Program", "Kind", "Architectures", "Cases", "Ours passes"], rows) + "\n\n"
    if LOST:
        out += "## Without cases\n\nThese said none when they were asked, so they are not in the total:\n\n" + "\n".join(f"- `{l}`" for l in LOST) + "\n"
    return out.rstrip() + "\n"


def cases(raw):
    """The names of all of them, for theirs.py: what kind, the program of tests, the case, and for which targets it is counted."""
    rows = collections.defaultdict(list)
    for kind, target, name, case in every(raw):
        rows[kind, name, case.removeprefix("/" + target) if kind == "qtest" else case].append(target)
    head = "# QEMU 10.0.16: the name of each test, as TESTS.md counts them. Written by packaging/engine/inventory.py: do not change it by hand.\n"
    return head + "".join("\t".join((*k, ",".join(sorted(t)))) + "\n" for k, t in sorted(rows.items()))


def main():
    with open(sys.argv[1], encoding="utf-8") as f:
        raw = json.load(f)
    passed, path = set(), f"{HERE}/PASSED.tsv"
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            passed = {tuple(l.rstrip("\n").split("\t")) for l in f if l.strip() and not l.startswith("#")}
    text = page(raw, passed)
    for name, words in (("TESTS.md", text), ("CASES.tsv", cases(raw))):
        if "--check" in sys.argv:
            with open(f"{HERE}/{name}", encoding="utf-8") as f:
                if f.read() != words:
                    sys.exit(f"{name} is not what the inventory says")
        else:
            with open(f"{HERE}/{name}", "w", encoding="utf-8", newline="\n") as f:
                f.write(words)
    print(re.search(r"\*\*.*\*\*", text)[0], len(LOST), "without cases")


if __name__ == "__main__":
    main()
