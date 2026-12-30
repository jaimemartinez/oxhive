#!/usr/bin/env python3
"""Whether the installer gives back the drive that it used, with real file systems, in a view of the file systems that is only of
this trial.

    sudo packaging/iso/test_mounts.py

Needs root, udev, e2fsprogs and util-linux, and takes some seconds."""
import os, signal, subprocess, sys, tempfile, time

sys.dont_write_bytecode = True
import install

failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def service():
    """One with its own view of the file systems, as udevd has: what is mounted later reaches it."""
    p = subprocess.Popen(["unshare", "-m", "--propagation", "slave", "sleep", "600"])
    ours = os.readlink("/proc/self/ns/mnt")
    while os.readlink(f"/proc/{p.pid}/ns/mnt") == ours or open(f"/proc/{p.pid}/comm").read() != "sleep\n":
        time.sleep(0.05)
    return p


def stays(target, stubborn=False, file=None):
    """A process of whoever left it: started inside, or with a file open there."""
    ready, tell = os.pipe()
    if pid := os.fork():
        os.read(ready, 1)
        return pid
    if stubborn:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
    if file:
        keep = open(file)
    else:
        os.chroot(target)
        os.chdir("/")
    os.write(tell, b".")
    time.sleep(600)
    os._exit(0)


def gone(pid):
    try:
        return os.waitpid(pid, os.WNOHANG)[0] == pid
    except ChildProcessError:
        return True


def fill(system, data, target):
    install.run("mount", system, target)
    for m in ("dev", "proc", "sys", "run", "data"):
        os.makedirs(f"{target}/{m}", exist_ok=True)
    install.run("mount", data, f"{target}/data")
    install.lend(target)


def again(system, target):
    """Reads it as the installer does at the end."""
    try:
        install.run("mount", "-o", "ro", system, target)
    except install.Stop as e:
        return str(e)
    install.run("umount", target)


def partitions():
    """What a drive has is known by what its partitions have, and that one of them is in use too."""
    with tempfile.NamedTemporaryFile() as f:
        f.truncate(64 << 20)
        subprocess.run(["sfdisk", "-q", f.name], input="label: gpt\nsize=20M\nsize=20M\n", text=True, check=True)
        loop, at = sh("losetup", "-Pf", "--show", f.name), tempfile.mkdtemp()
        try:
            install.run("udevadm", "settle")
            install.run("mkfs.ext4", "-qF", "-L", "photos", f"{loop}p1")
            install.run("udevadm", "trigger", "--settle", f"{loop}p1")
            install.run("mount", f"{loop}p1", at)
            node, = install.devices(loop)
            d = install.judge(node, set(), False)
            said = " ".join(map(str, d.holds))
            check([c["path"] for c in node.get("children", [])] == [f"{loop}p1", f"{loop}p2"], "a drive comes with its partitions", node)
            check("photos" in said and "a partition of" in said and at in said and "empty partition table" not in said, "what is in them is told", said)
            check("in use" in str(d.refused), "and that one is in use", d.refused)
            check("started from it" in str(install.judge(node, {f"{loop}p1"}, False).refused), "the installer knows the drive that it started from by its partition")
        finally:
            subprocess.run(["umount", at], stderr=subprocess.DEVNULL)
            subprocess.run(["losetup", "-d", loop])
            os.rmdir(at)


def main():
    # lsblk asks it for what each partition has, and without it nobody answers.
    if check(os.path.exists("/run/udev/control"), "udev runs, to know what the partitions have"):
        partitions()
    # Nothing of this reaches the services of the computer.
    os.unshare(os.CLONE_NEWNS)
    sh("mount", "--make-rprivate", "/")
    sh("mount", "--make-rshared", "/")
    work = tempfile.mkdtemp(prefix="oxhive-mounts-")
    install.LOG = f"{work}/log"
    target, loops, others = f"{work}/target", [], []
    os.mkdir(target)
    try:
        for n in ("system", "data"):
            with open(f"{work}/{n}", "wb") as f:
                f.truncate(64 << 20)
            sh("mkfs.ext4", "-qF", f"{work}/{n}")
            loops.append(sh("losetup", "--find", "--show", f"{work}/{n}"))
        system, data = loops

        # As it was before, to know that this trial sees the fault.
        others.append(service())
        fill(system, data, target)
        install.run("umount", f"{target}/data")
        for m in ("dev", "proc", "sys", "run"):
            install.run("umount", "-Rl", f"{target}/{m}")
        install.run("umount", target)
        who, said = install.holding(system), again(system, target)
        check(said and "busy" in said, "without a view of its own the drive stays in use", said)
        check(who == [f"sleep ({others[0].pid})"], "and it is known who has it", who)
        others[0].kill()
        others[0].wait()
        end = time.time() + 10
        while install.holding(system) and time.time() < end:
            time.sleep(0.1)

        others.append(service())
        # It stays where the services are, to start one from there.
        outside = subprocess.Popen(["sleep", "600"])
        others.append(outside)
        install.apart()
        fill(system, data, target)
        # And one that starts in the middle, from where the services start.
        others.append(subprocess.Popen(["nsenter", "-m", "-t", str(outside.pid), "unshare", "-m", "sleep", "600"]))
        time.sleep(0.5)
        easy, hard = stays(target), stays(target, stubborn=True)
        check(set(install.within(target)) >= {easy, hard}, "what was started inside is seen")
        try:
            install.leave(target, loops)
            check(True, "the installer takes all of it away")
        except install.Stop as e:
            check(False, "the installer takes all of it away", e)
        check(gone(easy) and gone(hard), "and ends what was left running")
        check(all(p.poll() is None for p in others[1:]), "but nothing of the others")
        check(not any(install.holding(d) for d in loops), "nobody has the drive")
        said = again(system, target)
        check(said is None, "and it can be read again", said or "")

        fill(system, data, target)
        with open(f"{target}/data/file", "w") as f:
            f.write("x")
        pid = stays(target, file=f"{target}/data/file")
        try:
            install.leave(target, loops)
            check(False, "a file that is open is not passed over")
        except install.Stop as e:
            check(f"({pid})" in str(e) and "not of the drive" in str(e), "it says who has it, and does not blame the drive:", e)
        check(not gone(pid), "and does not end who did not start inside")
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        install.leave(target, loops)
        check(again(system, target) is None, "without it, it can be read again")
    finally:
        for p in others:
            if p.poll() is None:
                p.kill()
                p.wait()
        subprocess.run(["umount", "-R", target], stderr=subprocess.DEVNULL)
        for l in loops:
            subprocess.run(["losetup", "-d", l])
        subprocess.run(["rm", "-rf", "--one-file-system", work])
    print(f"{len(failed)} FAIL")
    sys.exit(bool(failed))


if __name__ == "__main__":
    if os.geteuid():
        sys.exit(__doc__)
    main()
