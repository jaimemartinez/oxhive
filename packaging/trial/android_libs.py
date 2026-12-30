#!/usr/bin/env python3
"""The libraries of Android that Digitalis is linked with, taken from the same LineageOS that Oxhive gives, and not from the builds of Google.

    android_libs.py DIGITALIS_PREBUILTS X86_64.zip ARM64.zip WORK

DIGITALIS_PREBUILTS is its source: which libraries they are, and how they are taken out, is said there. They are left in WORK/framework-libs and WORK/guest-libs."""
import os, re, shutil, stat, subprocess, sys, zipfile


def sh(*cmd):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return r.stdout.decode(errors="replace")


def system(raw):
    """Where the volume of the system begins: each one of `super` begins in a whole MiB."""
    first, last = map(int, re.search(r"^\s*2\s+(\d+)\s+(\d+)", sh("sgdisk", "-p", raw), re.M).groups())
    with open(raw, "rb") as f:
        for at in range(first * 512, last * 512, 1 << 20):
            f.seek(at + 1080)
            if f.read(2) == b"\x53\xef" and "Inode:" in sh("debugfs", "-R", "stat /system/build.prop", f"{raw}?offset={at}"):
                return f"{raw}?offset={at}"
    raise SystemExit("there is no system in it")


def archive(image, work):
    """As the authors of Android give theirs, which is what their own program reads."""
    os.makedirs(work)
    with zipfile.ZipFile(image) as z:
        name = next(n for n in z.namelist() if n.endswith("/vda.qcow2"))
        with z.open(name) as a, open(f"{work}/vda.qcow2", "wb") as b:
            shutil.copyfileobj(a, b, 1 << 20)
    print(sh("qemu-img", "convert", "-O", "raw", f"{work}/vda.qcow2", f"{work}/vda.img"), end="")
    os.remove(f"{work}/vda.qcow2")
    volume = system(f"{work}/vda.img")
    for d in ("lib64", "apex"):
        sh("debugfs", "-R", f"rdump /system/{d} {work}", volume)
    os.remove(f"{work}/vda.img")
    with zipfile.ZipFile(f"{work}/files.zip", "w") as z:
        for d in ("lib64", "apex"):
            for n in sorted(os.listdir(f"{work}/{d}")):
                f = f"{work}/{d}/{n}"
                if os.path.islink(f):
                    i = zipfile.ZipInfo(f"SYSTEM/{d}/{n}")
                    i.external_attr = (stat.S_IFLNK | 0o777) << 16
                    z.writestr(i, os.readlink(f))
                elif os.path.isfile(f):
                    z.write(f, f"SYSTEM/{d}/{n}")
        print(f"{image}: {len(z.namelist())} files, {volume}")
    return f"{work}/files.zip"


if __name__ == "__main__":
    source, x86, arm, work = sys.argv[1:]
    sys.path.insert(0, f"{source}/scripts")
    import fetch_aosp_libs as of
    for image, libs, machine, to in ((x86, of.FRAMEWORK_LIBS, of.EM_X86_64, "framework-libs"), (arm, of.GUEST_LIBS_FROM_IMAGE, of.EM_AARCH64, "guest-libs")):
        temporary = f"{work}/of-{to}"
        of.extract_libraries(archive(image, temporary), libs, machine, f"{work}/{to}")
        shutil.rmtree(temporary)
