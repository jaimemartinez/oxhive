#!/usr/bin/env python3
"""A node whose ZFS cache has taken most of the memory. Linux counts that cache as memory in use, but ZFS gives it back
when somebody needs it, not at once and not all of it: whether the node looks short because of it, whether a machine
starts, another one grows and both get their memory, how long that takes and what the one beside them notices. If this
version asks machines for memory back, also whom it asks, and when, once the node really has none.

    sudo packaging/trial/zfs-cache.py --throwaway --image CLOUD.qcow2 --work DIR

With the package installed here. It needs KVM, root, zfsutils-linux, Node 22, Chrome, 14 GiB of memory and 30 GiB of disk, and takes about
20 minutes. Only for a computer that is thrown away after: it takes all its memory."""
import argparse, http.client, os, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
import installed as t
from installed import check, sh, wait
from load import GIB, Broke, Machine, Node, Taker, gib, meminfo, must, prepare, press

SECONDS = """import mmap, time
b = time.time(); m = mmap.mmap(-1, %d << 20); s = b'x' * 4096; w = 0
for at in range(0, len(m), 4096):
    t = time.time(); m[at:at + 4096] = s; w = max(w, time.time() - t)
print('%%.2f %%.2f' %% (time.time() - b, w))"""
HOLD = """import mmap, time
held, n = [], 0
while n < %d:
    m = mmap.mmap(-1, 64 << 20)
    for at in range(0, len(m), 4096): m[at] = 1
    held.append(m); n += 64
print('held', flush=True)
time.sleep(3600)"""

def cache(name="size"):
    return int(next(l for l in open("/proc/spl/kstat/zfs/arcstats") if l.split()[:1] == [name]).split()[2])


def has(m):
    return m.now()["mem"]["Has"] >> 10


def takes(m, mib):
    """Seconds until a program inside has that memory, and the worst wait for one page of it."""
    return tuple(float(v) for v in m.sh(f"python3 -c \"{SECONDS % mib}\"").split())


def stalled():
    """Seconds in which everything that wanted to work here waited for memory."""
    line = next(l for l in open("/proc/pressure/memory") if l.startswith("full"))
    return int(line.split("total=")[1]) / 1e6


class Beside(threading.Thread):
    """What a machine notices while another one takes memory: the longest that it does not answer, and the least it has."""
    def __init__(self, m):
        super().__init__(daemon=True)
        self.m, self.worst, self.least, self.free, self.ended = m, 0, has(m), meminfo("MemFree"), threading.Event()
        self.waited = stalled()

    def run(self):
        while not self.ended.wait(0.2):
            begun = time.time()
            try:
                self.least = min(self.least, has(self.m))
            except Exception:
                pass
            self.worst, self.free = max(self.worst, time.time() - begun), min(self.free, meminfo("MemFree"))

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *_):
        self.ended.set()
        self.join()
        self.waited = stalled() - self.waited


def killed():
    return int(sh("sh", "-c", "dmesg | grep -ci 'out of memory' || true"))


def did_not_suffer(b, had, returns):
    check(b.worst < 5 and killed() == 0, "the node does not run short meanwhile", f"the machine beside took {b.worst:.1f} s to answer at the most, everything waited for memory {b.waited:.1f} s in all, and at the least {gib(b.free)} were free")
    if returns:
        check(b.least >= had - 1, "and nothing is asked of that machine", f"{had} to {b.least} MiB")


def pool(work):
    """On a drive that Linux does not keep in its own cache: otherwise that one takes the memory, and ZFS gets none."""
    must("modprobe", "zfs")
    must("truncate", "-s", "18G", f"{work}/zfs.img")
    drive = must("losetup", "--direct-io=on", "--sector-size", "4096", "-f", "--show", f"{work}/zfs.img")
    if must("losetup", "-n", "-O", "DIO", drive) != "1":
        raise Broke("the drive of the pool goes through the cache of Linux")
    must("zpool", "create", "-O", "compression=off", "-O", "primarycache=all", "-O", "recordsize=1M", "trialpool", drive)


holders = []


def let_go():
    while holders:
        h = holders.pop()
        h.kill()
        h.wait()


def fill_cache(total, need):
    """Until Linux says that there is less left than the `need` of what comes next, although the cache could give it.
    Says how much ZFS has, and what Linux says that is left."""
    let_go()
    with open("/proc/sys/vm/drop_caches", "w") as f:
        # Only that of the files of Linux.
        f.write("1")
    most, at = int(meminfo("MemAvailable") + cache() - total * 0.05), "/trialpool/data"
    must("sh", "-c", f"echo {most} > /sys/module/zfs/parameters/zfs_arc_max")
    if not os.path.exists(at):
        # Nothing that can be made smaller, more than fits, and out of memory before it is read.
        must("dd", "if=/dev/urandom", f"of={at}", "bs=1M", f"count={(most >> 20) + 512}", "conv=fsync")
        must("zpool", "export", "trialpool")
        must("zpool", "import", "-d", "/dev", "trialpool")
    for _ in range(12):
        must("dd", f"if={at}", "of=/dev/null", "bs=1M")
        if meminfo("MemAvailable") < need * 0.7:
            break
    more = int(meminfo("MemAvailable") - need * 0.8) >> 20
    if more > 0:
        # ZFS stops by itself before it has everything: a program has the rest.
        holders.append(subprocess.Popen([sys.executable, "-c", HOLD % more], stdout=subprocess.PIPE, text=True))
        holders[-1].stdout.readline()
        time.sleep(5)
    big, left = cache(), meminfo("MemAvailable")
    spare = big - cache("c_min")
    if left >= need or left + spare < need * 1.3:
        raise Broke(f"there is nothing to see with this cache: {gib(need)} are going to be asked for, Linux says that {gib(left)} are available, and ZFS could give back {gib(spare)} of its {gib(big)}")
    return big, left


def ready_again(m):
    """It answered before. If it does not now, what is on its disk says why."""
    begun = time.time()
    try:
        m.ready()
    except SystemExit as e:
        m.node.tried("POST", f"/vms/{m.id}/power/stop")
        for disk in sh("sh", "-c", f"find /var/lib/oxhive -path '*{m.id}*' -name '*.qcow2'").splitlines():
            print(sh("sh", "-c", f"""qemu-img convert -O raw '{disk}' /var/tmp/seen.raw && l=$(losetup -rfP --show /var/tmp/seen.raw) && udevadm settle && mkdir -p /var/tmp/seen
                mount -o ro,noload ${{l}}p1 /var/tmp/seen && journalctl -D /var/tmp/seen/var/log/journal -b --no-pager | tail -120
                echo 'Empty files in /etc:'; find /var/tmp/seen/etc -type f -size 0 -mmin -60; umount /var/tmp/seen; losetup -d $l; rm /var/tmp/seen.raw"""))
        check(False, "a machine that answered before does not after it is started with the cache full:", str(e)[:200])
        raise SystemExit("there is nothing else to look at")
    print(f"   it answered {time.time() - begun:.0f} s after it was started")


class Page:
    """The settings of a machine in a real browser (zfs-cache.mjs)."""
    def __init__(self, m, work):
        here = os.path.dirname(os.path.abspath(__file__))
        env = {**os.environ, "PASSWORD": t.password(), "SHOTS": work}
        self.p = subprocess.Popen(["node", f"{here}/zfs-cache.mjs", str(m.id)], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not self.until("READY"):
            raise Broke("the page of the machine could not be opened")

    def until(self, what):
        failed = False
        for line in self.p.stdout:
            if line.strip() == what:
                return not failed
            failed |= "FAILED" in line
            print("   page:", line.rstrip())
        return False

    def does(self, what):
        try:
            print(what, file=self.p.stdin, flush=True)
        except BrokenPipeError:
            return False
        return self.until(f"DONE {what}")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.p.stdin.close()
        try:
            self.p.wait(30)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()


def main(a):
    os.makedirs(a.work, exist_ok=True)
    image, node = prepare(a.image, a.work), Node()
    pool(a.work)
    node.login()
    total = meminfo("MemTotal")
    # An earlier version neither guarantees memory nor asks for it back.
    returns = "memory_returns" in node.get("/node")
    plain, sure = Machine(node, image, 9301, 2, 3072), Machine(node, image, 9302, 2, 3072)
    for m in (plain, sure):
        m.start()
        m.ready()
    # What the same costs with memory to spare.
    before = takes(sure, 2000)
    # As a person does. Cut a moment after its first start, it may not have written its files yet.
    node.do("POST", f"/vms/{sure.id}/power/shutdown")
    if not wait(lambda: sure.view()["status"] == "stopped", 120):
        raise Broke("a system does not shut down when it is asked")
    if returns:
        plain.gives()
        sure.gets(memory_guaranteed=3072)
    time.sleep(10)

    had = has(plain)
    big, left = fill_cache(total, 3 * GIB)
    print(f"   the cache of ZFS has {gib(big)} of {gib(total)}, and Linux says that {gib(left)} are available")
    least = had
    for _ in range(24 if returns else 2):
        time.sleep(5)
        least = min(least, has(plain))
    if cache() < big * 0.8:
        raise Broke(f"the cache of ZFS did not stay: {gib(big)} to {gib(cache())}")
    if returns:
        check(least >= had - 1, "nobody is asked for memory, because the cache can be given back", f"{had} to {least} MiB")
    used = node.get("/node")["memory_used"]
    check(used < total - left - big * 0.7, "the page does not count it as used", f"{gib(used)}, and with it there would be {gib(total - left)}")

    with Beside(plain) as b:
        why = node.tried("POST", f"/vms/{sure.id}/power/start")
        if why is None:
            ready_again(sure)
            now = takes(sure, 2000)
    if check(why is None, "a machine of 3 GiB starts", why):
        check(now[0] < max(before[0] * 5, 10), "and gets them", f"2000 MiB in {now[0]} s, and the worst page in {now[1]} s; without the cache, {before[0]} and {before[1]}")
        print(f"   the cache of ZFS went from {gib(big)} to {gib(cache())}")
        did_not_suffer(b, had, returns)

    if why is None:
        # Its settings are open before: the browser takes memory too.
        with Page(plain, a.work) as page:
            big, _ = fill_cache(total, GIB * 3 // 2)
            # What Oxhive only accepts if there is memory: that one grows while it runs.
            with Beside(sure) as b:
                begun = has(sure)
                grows = page.does("now")
                if grows:
                    more = wait(lambda: has(plain) >= had + 1400, 60)
                    now = takes(plain, 3400)
            v = plain.view()
            if check(grows and v["settings"]["memory_mib"] == 4608, "one that runs grows by 1.5 GiB from its settings, which say that it is now", v["settings"]["memory_mib"], v.get("next")):
                check(more, "and its system sees them", f"{had} to {has(plain)} MiB")
                # More than it has room for while it runs.
                waits, v = page.does("later"), plain.view()
                check(waits and (v.get("next") or {}).get("memory_mib") == 14336 and v["settings"]["memory_mib"] == 4608, "14 GiB wait for its next start, and its settings say it and why", v["settings"]["memory_mib"], v.get("next"))
        if grows:
            print(f"   3400 MiB in {now[0]} s, and the worst page in {now[1]} s. The cache of ZFS went from {gib(big)} to {gib(cache())}")
            did_not_suffer(b, begun, returns)

    let_go()
    if returns:
        short(node, plain, sure, total)
    check(killed() == 0, "nothing was ended for lack of memory")
    for m in (plain, sure):
        check(m.view()["status"] == "running", m.id, "it goes on")
        node.tried("POST", f"/vms/{m.id}/power/stop")
        node.do("DELETE", f"/vms/{m.id}")


def spare():
    """What ZFS could give back, as Oxhive counts it: neither what is being used nor its minimum."""
    unused = sum(cache(f"{l}_evictable_{k}") for l in ("mru", "mfu") for k in ("data", "metadata"))
    return max(0, min(cache() - cache("c_min"), unused))


def can_be_had():
    return meminfo("MemAvailable") + spare()


def short(node, plain, sure, total):
    """Something else takes what is left, and the cache first. Oxhive asks when less than a tenth of the memory can be had."""
    had, sure_had = has(plain), has(sure)
    zfs = lambda: f", and {gib(spare())} that ZFS could give back of its {gib(cache())} (minimum {gib(cache('c_min'))})"
    with Taker() as other:
        with Beside(sure) as b:
            p = press(other, total, can_be_had, lambda: [has(plain)], lambda now: now[0] <= had - 200, zfs)
        print(f"   the machine beside took {b.worst:.1f} s to answer at the most, everything waited for memory {b.waited:.1f} s in all, and at the least {gib(b.free)} were free")
        check(not p.early, "nobody is asked while the cache can give enough", p.when)
        check(p.given, "then it is asked of the one without a guarantee", f"{had} to {p.now[0]} MiB, {p.after}", *([] if p.given else [plain.view()["share"]]))
        if sure.view()["status"] == "running":
            check(has(sure) >= sure_had - 1, "and not of the one that has it guaranteed", f"{sure_had} to {has(sure)} MiB")
    begun = time.time()
    if p.given:
        check(wait(lambda: has(plain) >= had - 1, 180), "it has it back when there is enough", f"after {time.time() - begun:.0f} s")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--work", required=True)
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    broke = None
    try:
        main(a)
    except (Broke, SystemExit, OSError, http.client.HTTPException, StopIteration, KeyError, ValueError, TypeError) as e:
        broke = f"{type(e).__name__}: {e}"
        traceback.print_exc()
    let_go()
    if t.failed or broke:
        print(sh("journalctl", "--no-pager", "-n", "150", "-u", "oxhive.service").replace(t.password() or "\0", "(hidden)"))
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60; free -m; dmesg | tail -30"))
        print(sh("sh", "-c", "cat /proc/spl/kstat/zfs/arcstats; losetup -l"))
    for f in t.failed:
        print("FAIL", *f)
    if broke:
        print("BROKE", broke)
    print(f"{len(t.failed)} failed, {int(broke is not None)} broke")
    sys.exit(1 if t.failed else 2 if broke else 0)
