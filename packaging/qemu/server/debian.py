#!/usr/bin/env python3
"""Changes the packaging of Debian in a source of QEMU for ours: another upstream version, fewer packages, and our corrections.

    debian.py TREE VERSION_OF_DEBIAN

TREE has the source of upstream with the folder debian/ of the package VERSION_OF_DEBIAN. Each change has to find exactly what it
changes: if Debian writes it in another way, a person looks at it again."""
import os, re, shutil, sys

HERE = os.path.dirname(os.path.abspath(__file__))
# What is built: what a node uses, qemu-system-arm for who wants it, and what comes out of the same build and would be left without its owner.
KEPT = {"qemu-block-extra", "qemu-system-common", "qemu-system-gui", "qemu-system-modules-spice", "qemu-system-modules-opengl",
        "qemu-system-arm", "qemu-system-x86", "qemu-utils", "qemu-guest-agent"}


def change(path, *pairs):
    """Each pair: what there is, what goes in its place and, if it is not once, how many times it is there."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    for old, new, *times in pairs:
        if text.count(old) != (times or [1])[0]:
            sys.exit(f"{path}: found {text.count(old)} times: {old!r}")
        text = text.replace(old, new)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


def upstream(version):
    return re.fullmatch(r"(?:\d+:)?(.+)-[^-]+", version)[1]


def corrections(debian):
    """Ours go after those of Debian, in the order of `series`."""
    of = f"{HERE}/patches"
    there = {n for n in os.listdir(of) if n.endswith(".patch")} if os.path.isdir(of) else set()
    names = []
    if os.path.exists(f"{of}/series"):
        with open(f"{of}/series", encoding="utf-8") as f:
            names = [l.strip() for l in f if l.strip() and l[0] != "#"]
    if set(names) != there or len(names) != len(there):
        sys.exit(f"the patches and their series do not agree: {sorted(set(names) ^ there)}")
    if not names:
        return
    os.makedirs(f"{debian}/patches/oxhive")
    with open(f"{debian}/patches/series", "a", encoding="utf-8") as f:
        for n in names:
            with open(f"{of}/{n}", encoding="utf-8") as p:
                if re.search(r"^\+\+\+ [^/\s]+/(pc-bios|roms)/", p.read(), re.M):
                    sys.exit(f"{n} changes the firmware, which is not built here")
            shutil.copy(f"{of}/{n}", f"{debian}/patches/oxhive/{n}")
            f.write(f"oxhive/{n}\n")


def main(tree, before):
    d = f"{tree}/debian"
    with open(f"{HERE}/changelog", encoding="utf-8") as f:
        ours = f.read()
    version = re.match(r"qemu \(([^)]+)\)", ours)[1]
    with open(f"{d}/changelog", encoding="utf-8") as f:
        old = f.read()
    if not old.startswith(f"qemu ({before})"):
        sys.exit(f"the packaging is not that of {before}")
    with open(f"{d}/changelog", "w", encoding="utf-8") as f:
        f.write(ours.rstrip("\n") + "\n\n" + old)

    with open(f"{d}/control-in", encoding="utf-8") as f:
        first, *all_ = f.read().split("\n\n")
    name = lambda s: (re.search(r"^(?::\w+:)?Package: (\S+)$", s, re.M) or [None, None])[1]
    kept = [s for s in all_ if name(s) in KEPT]
    if {name(s) for s in kept} != KEPT:
        sys.exit(f"packages that are missing: {KEPT - {name(s) for s in kept}}")
    with open(f"{d}/control-in", "w", encoding="utf-8") as f:
        f.write("\n\n".join([first, *(s.strip("\n") for s in kept)]) + "\n")
    team = "Debian QEMU Team <pkg-qemu-devel@lists.alioth.debian.org>\n"
    change(f"{d}/control-in",
           (f":debian:Maintainer: {team}", f":debian:Maintainer: Oxhive contributors <oxhive@localhost>\n:debian:XSBC-Original-Maintainer: {team}"),
           # The package with the firmware is that of Debian, which has the same source: build.sh compares it.
           ("qemu-system-data (>> ${source:Upstream-Version}~)", f"qemu-system-data (>> {before.split(':')[0]}:{upstream(before)}~)", 2))
    if os.path.exists(f"{d}/control"):
        os.remove(f"{d}/control")
    change(f"{d}/control.mk",
           (f"checked-version := {upstream(before)}\n", f"checked-version := {upstream(version)}\n"),
           ("system-packages := arm mips ppc riscv s390x sparc x86 misc\n", "system-packages := arm x86\n"))
    change(f"{d}/rules",
           ("enable-system = $(if $(filter qemu-system,${BUILD_PACKAGES}),y)\n", "enable-system = y\n"),
           ("\t\t--disable-user --disable-linux-user \\\n",
            "\t\t--disable-user --disable-linux-user \\\n\t\t--target-list=x86_64-softmmu,i386-softmmu,aarch64-softmmu,arm-softmmu \\\n"),
           # A package that is not made here, and debhelper takes no name that it does not know.
           ("\tdh_shlibdeps -a -Nqemu-user\n", "\tdh_shlibdeps -a\n"))
    # Only for the mainframes of IBM. It is made all the same, and Debian stops with what nobody takes.
    module = "usr/lib/${DEB_HOST_MULTIARCH}/qemu/hw-s390x-virtio-gpu-ccw.so\n"
    change(f"{d}/qemu-system-common.install", (module, ""))
    with open(f"{d}/not-installed", "a", encoding="utf-8") as f:
        f.write(module)
    corrections(d)


if __name__ == "__main__":
    main(*sys.argv[1:])
