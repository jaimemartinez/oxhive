"""Drives that fail when they are told to, made out of files. Only for a computer that is thrown away afterwards, with sudo without a
password, e2fsprogs and dmsetup. For the trials next to this one."""
import os, re, shutil, subprocess, sys, tempfile, time

if os.environ.get("CI") != "true":
    sys.exit("Only for a computer that is thrown away afterwards: it makes drives that fail")

ROOT = tempfile.mkdtemp(prefix="oxhive-failing-")
BLOCK = 4096
BEGAN, failures, drives = time.time(), [], []


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(" ".join(f"{what}: {detail}".split())[:600] if detail else what)


def run(*cmd, **more):
    r = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(map(str, cmd))}: {r.returncode}\n{r.stdout[-2000:]}")
    return r.stdout.strip()


def sudo(*cmd, **more):
    return run("sudo", "-n", *cmd, **more)


def until(what, f, limit=60):
    began = time.time()
    while time.time() - began < limit:
        if f():
            return time.time() - began
        time.sleep(0.05)
    raise SystemExit(f"never: {what}")


def drop():
    """The system forgets all that it can, files included."""
    sudo("sh", "-c", "echo 3 >/proc/sys/vm/drop_caches")


class Drive:
    """ext4 in a file, with a layer in between. `bad`: the blocks that were free when `spoil` was called, and those of the files that
    it was given, give errors, so that the file system itself goes on, as with a drive that has some bad sectors. `slow`: each request waits, in ms."""

    def __init__(self, name, mib, slow=0):
        self.name, self.image, self.at, self.blocks = f"oxhive-trial-{os.getpid()}-{name}", f"{ROOT}/{name}.img", f"{ROOT}/{name}", (mib << 20) // BLOCK
        with open(self.image, "wb") as f:
            f.truncate(mib << 20)
        run("mkfs.ext4", "-q", "-m", "0", "-b", str(BLOCK), "-E", f"lazy_itable_init=0,lazy_journal_init=0,root_owner={os.getuid()}:{os.getgid()}", self.image)
        self.loop = sudo("losetup", "-f", "--show", self.image)
        drives.append(self)
        size = self.blocks * BLOCK // 512
        self.tables = {"good": f"0 {size} delay {self.loop} 0 {slow}" if slow else f"0 {size} linear {self.loop} 0"}
        sudo("dmsetup", "create", self.name, input=self.tables["good"] + "\n")
        os.makedirs(self.at)
        # Without the drive nothing can be written in its place.
        sudo("chattr", "+i", self.at)
        self.mount()

    def mount(self):
        sudo("mount", f"/dev/mapper/{self.name}", self.at)

    def spoil(self, *files):
        bad = []
        for f in files:
            run("sync", f)
            for first, last in re.findall(r"^ *\d+: +\d+\.\. +\d+: +(\d+)\.\. +(\d+):", run("/usr/sbin/filefrag", "-v", f"-b{BLOCK}", f), re.M):
                bad.append((int(first), int(last)))
        sudo("umount", self.at)
        per, at, table = BLOCK // 512, 0, []
        text = sudo("/usr/sbin/dumpe2fs", f"/dev/mapper/{self.name}")
        free = [tuple(map(int, (r.split("-") * 2)[:2])) for l in re.findall(r"^  Free blocks: (.*)$", text, re.M) for r in l.split(", ") if r]
        for first, last in sorted(free + bad):
            if first > at:
                table.append(f"{at * per} {(first - at) * per} linear {self.loop} {at * per}")
            table.append(f"{first * per} {(last + 1 - first) * per} error")
            at = last + 1
        if at < self.blocks:
            table.append(f"{at * per} {(self.blocks - at) * per} linear {self.loop} {at * per}")
        self.tables["bad"] = "\n".join(table)
        self.mount()

    def turn(self, how):
        """What was sent before gets where it was going, and nothing is written out because of this."""
        sudo("dmsetup", "load", self.name, input=self.tables[how] + "\n")
        sudo("dmsetup", "suspend", "--nolockfs", "--noflush", self.name)
        sudo("dmsetup", "resume", self.name)

    def cut(self):
        """What there would be after a power cut now, mounted by itself. To be given back with `forget`."""
        copy = f"{ROOT}/{time.time_ns()}"
        os.makedirs(f"{copy}/at")
        sudo("dmsetup", "suspend", "--nolockfs", "--noflush", self.name)
        try:
            shutil.copyfile(self.image, f"{copy}/image")
        finally:
            sudo("dmsetup", "resume", self.name)
        sudo("mount", "-o", "loop", f"{copy}/image", f"{copy}/at")
        return f"{copy}/at"


def forget(at):
    sudo("umount", at)
    shutil.rmtree(os.path.dirname(at))


def damage(disk):
    """What a drive that lost a table leaves: the one that says which places of a qcow2 disk are in use, empty."""
    with open(disk, "r+b") as f:
        number = lambda at: (f.seek(at), int.from_bytes(f.read(8), "big"))[1]
        f.seek(number(number(48)))
        f.write(bytes(512))


def case(f, *a):
    say(f"---- {f.__name__} {' '.join(str(x) for x in a if isinstance(x, (str, int)))} ----")
    try:
        f(*a)
    except (SystemExit, Exception) as e:
        check(f"{f.__name__}, to the end", False, repr(e))


def end():
    if failures:
        print("==== what the kernel said\n" + subprocess.run("sudo -n dmesg | tail -40", shell=True, text=True, stdout=subprocess.PIPE).stdout)
    for d in drives:
        # A program that was started here and goes on without Oxhive, as the one that brings a disk, may hold it.
        for _ in range(5):
            if not os.path.ismount(d.at) or subprocess.run(["sudo", "-n", "umount", d.at], stderr=subprocess.DEVNULL).returncode == 0:
                break
            subprocess.run(["sudo", "-n", "fuser", "-k", "-M", "-m", d.at], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(1)
        for cmd in (["umount", d.at], ["dmsetup", "remove", d.name], ["losetup", "-d", d.loop], ["chattr", "-i", d.at]):
            subprocess.run(["sudo", "-n", *cmd], stderr=subprocess.DEVNULL)
    shutil.rmtree(ROOT, ignore_errors=True)
    if not failures:
        sys.exit(say("Everything good"))
    # The last lines, below the logs: why it failed, one line for each.
    print("==== why it failed\n" + "\n".join(f"FAILED: {f}" for f in failures), flush=True)
    sys.exit(1)
