#!/usr/bin/env python3
"""A machine of our engine that goes from one computer to another one with its disks in a third, and what breaks in between: the way between both, and the way to the disks.

    sudo packaging/engine/nodes.py --image debian-13-generic-amd64.qcow2 --engine PROGRAM --guest GUEST [--only nfs4,nfs3,iscsi] [--cuts 0,0.2,1]      GUEST is moves.c, compiled

`a` and `b` are the computers and `w` has the disks: three virtual machines with Debian 13 and their own kernel each (packaging/trial/servers.py), inside one physical computer. A lock between them goes through the network and the server, as it would between two of
metal. The guest writes the same in a raw disk and in a qcow2 one, and says what is safe in them; at the end each block is looked for in both. For each way to the disks:

    moves     it goes and comes back, with nothing cut
    cuts      the way between `a` and `b` is cut after the machine is told to go, sooner or later: it never runs in both, and if it runs in none it is told to go on in one, and the other one cannot
    away      the same, but it is the server of the disks that goes away for a moment
    restart   the server loses its power while the machine runs (NFS)
    lost      the computer of the machine does not reach the server for longer than it waits, and another machine takes the disks: the first one must not go on, nor write in them (NFS)"""
import argparse, json, os, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, f"{HERE}/../trial")
import servers as v
from servers import Servers, check, say, until

TARGET = "iqn.2024-01.com.example:engine"
RUN = "/run/engine"
KERNEL, START = "/root/guest/vmlinuz", "/root/guest/disk-m"
numbers = iter(range(1, 10000))


class Machine:
    """One process of the engine in one of the computers. It is one guest as long as it has the same `epoch`."""

    def __init__(self, at, disks, epoch, comes=False):
        self.at, self.epoch, self.name, self.port = at, epoch, f"m{next(numbers)}", None
        raw, qcow2 = disks
        args = ["/usr/local/bin/engine", "-accel", "kvm", "-cpu", "host", "-nodefaults", "-display", "none", "-machine", "q35", "-smp", "2", "-m", "256", "-kernel", KERNEL, "-initrd", START,
                "-append", f"'console=ttyS0 panic=-1 calm=2000 epoch={epoch}'", "-drive", f"file={raw},format=raw,if=virtio", "-drive", f"file={qcow2},format=qcow2,if=virtio",
                "-serial", f"file:{RUN}/{self.name}.txt", "-qmp", f"unix:{RUN}/{self.name}.qmp,server=on,wait=off"]
        if comes:
            self.port = 4000 + int(self.name[1:])
            args += ["-incoming", f"tcp:{at.ip}:{self.port}"]
        at.sh(f"mkdir -p {RUN}; systemd-run -q --collect --unit={self.name} -p StandardError=file:{RUN}/{self.name}.err {' '.join(args)}")

    def __repr__(self):
        return f"{self.name} in {self.at}"

    def ready(self, limit=60):
        until(f"{self} answers", lambda: self.status(), limit)
        return self

    def lives(self):
        return self.at.run(f"systemctl is-active -q {self.name}", 15)[0] == 0

    def why(self):
        return self.at.run(f"tail -c 1500 {RUN}/{self.name}.err", 15)[1].strip()

    def ask(self, *orders):
        """What it answers to each one, or nothing if it does not answer."""
        code, text = self.at.run(f"python3 /root/ask.py {RUN}/{self.name}.qmp {v.shlex.quote(json.dumps([o if isinstance(o, list) else [o] for o in orders]))}", 30)
        return json.loads(text.splitlines()[-1]) if code == 0 else None

    def status(self):
        got = self.ask("query-status")
        return got and got[0].get("status")

    def said(self):
        return self.at.sh(f"cat {RUN}/{self.name}.txt", 30)

    def turns(self):
        return [int(t) for t in v.re.findall(r"=turn (\d+) .*? clock \S+\r?\n", self.said() + "\n")]

    def bad(self):
        return v.re.findall(r"=bad .*", self.said())

    def goes_on(self, limit=90):
        """Its guest says more turns than now."""
        had = len(self.turns())
        return until(f"the guest of {self} goes on", lambda: len(self.turns()) >= had + 3, limit, 1)

    def end(self):
        self.at.run(f"systemctl kill -s KILL {self.name}; systemctl stop {self.name}", 60)


# What the kernel answers to whoever had a lock in a file and did not reach its server: to the descriptor that has it, and to one that is opened then.
HOLDS = r"""
import fcntl, mmap, os, struct, sys, threading, time
DIR = sys.argv[1]
page = mmap.mmap(-1, 4096); page[:] = b"p" * 4096
def attempt(f):
    began = time.time()
    try: f(); said = "ok"
    except OSError as e: said = os.strerror(e.errno)
    return f"{said} in {time.time() - began:.1f} s"
def lock(fd): fcntl.fcntl(fd, 37, struct.pack("hhqqi4x", fcntl.F_WRLCK, 0, 0, 0, 0))
files = {}
for name, how in (("straight", os.O_DIRECT), ("kept", 0)):
    fd = os.open(f"{DIR}/{name}", os.O_RDWR | os.O_CREAT | how, 0o666); lock(fd); os.pwritev(fd, [page], 0); os.pwritev(fd, [page], 4096); os.fsync(fd); files[name] = fd
print("holds", flush=True); sys.stdin.readline()
# Begun while the server is away.
begun = {n: [] for n in files}
threads = [threading.Thread(target=lambda n=n, fd=fd: begun[n].append(attempt(lambda: (os.pwritev(fd, [page], 4096), os.fsync(fd))))) for n, fd in files.items()]
[t.start() for t in threads]
print("begun", flush=True); sys.stdin.readline()
[t.join(100) for t in threads]
for n, fd in files.items():
    read = lambda fd: os.preadv(fd, [page], 0)
    print(n, "a write that had begun:", begun[n], flush=True)
    print(n, "read, no lock asked:", attempt(lambda: read(fd)), flush=True)
    how = fcntl.fcntl(fd, fcntl.F_GETFL)
    print(n, "read past the memory of the system by the same one:", attempt(lambda: (fcntl.fcntl(fd, fcntl.F_SETFL, how | os.O_DIRECT), read(fd))), flush=True)
    fcntl.fcntl(fd, fcntl.F_SETFL, how)
    print(n, "a flush alone:", attempt(lambda: os.fsync(fd)), flush=True)
    for turn in range(2): print(n, "write:", attempt(lambda: os.pwritev(fd, [page], 0)), "and flush:", attempt(lambda: os.fsync(fd)), flush=True)
    for name, how in (("straight", os.O_DIRECT), ("kept", 0)):
        new = os.open(f"{DIR}/{n}", os.O_RDWR | how)
        print(n, f"one opened now ({name}) reads:", attempt(lambda: read(new)), "is given a lock:", attempt(lambda: lock(new)), flush=True)
        os.close(new)
    print(n, "the first one is given the lock again:", attempt(lambda: lock(fd)), "and writes:", attempt(lambda: os.pwritev(fd, [page], 0)), flush=True)
"""


def probe(kind, x, y):
    """In `x`, before its way to the server is cut. It gives what is to be called then, when somebody else has taken the locks, and after it is mended."""
    folder = f"/mnt/{kind}"
    x.sh("cat >/root/holds.py", input=HOLDS)
    p = subprocess.Popen([*x._ssh(), f"python3 -u /root/holds.py {folder}"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    say("     the probe:", p.stdout.readline().strip())

    def next_():
        p.stdin.write("\n")
        p.stdin.flush()

    def cut():
        next_()
        say("     the probe:", p.stdout.readline().strip())

    def take():
        code = "import fcntl, os, struct, sys\nfor n in ('straight', 'kept'):\n f = open(sys.argv[1] + '/' + n, 'r+b')\n try: fcntl.fcntl(f, 37, struct.pack('hhqqi4x', fcntl.F_WRLCK, 0, 0, 0, 0)); print(n, 'taken')\n except OSError as e: print(n, e)\n"
        say("     the other computer:", y.run(f"python3 - {folder}", 120, code)[1].split("\n"))

    def mended():
        next_()
        p.stdin.close()
        for l in p.stdout:
            say("     MEASURE", kind, l.strip())
    return cut, take, mended


def prepares():
    """The kernel of Debian and the start of the guest, the same for both."""
    for x in (a, b):
        x.packages("nfs-common", "open-iscsi", "qemu-utils", "cpio", "xz-utils")
        x.put(options.engine, "/usr/local/bin/engine")
        x.put(f"{HERE}/ask.py", "/root/ask.py")
        x.put(f"{HERE}/moves.py", "/root/moves.py")
        x.sh("mkdir -p /root/guest; ls -l /dev/kvm; uname -r")
    a.put(options.guest, "/root/moves-guest")
    a.sh("""mkdir -p /kernels /root/made && cd /kernels && n=$(apt-cache depends linux-image-cloud-amd64 | sed -n 's/^ *Depends: \\(linux-image-[^: ]*\\).*/\\1/p' | head -1) && apt-get -qq download "$n" && cd /root &&
python3 -B -c 'import moves; print(moves.system("/root/made", "/root/moves-guest")[0])' | tail -1 | xargs -I {} cp {} /root/guest/vmlinuz && cp /root/made/disk-m /root/guest/""", 300)
    here = f"{options.work}/guest"
    a.get("/root/guest", here)
    for f in os.listdir(here):
        b.put(f"{here}/{f}", f"/root/guest/{f}")
    w.packages("nfs-kernel-server")
    w.sh(f"""mkdir -p /srv/x && echo '/srv/x {v.NET}.0/24(rw,sync,no_subtree_check,no_root_squash)' >>/etc/exports && systemctl restart nfs-server && exportfs -ra
modprobe -a target_core_mod target_core_file iscsi_target_mod; mount | grep -q configfs || mount -t configfs none /sys/kernel/config; B=/sys/kernel/config/target; mkdir -p $B/iscsi; T=$B/iscsi/{TARGET}/tpgt_1; mkdir -p $T
for n in 0 1; do truncate -s $((64 + 32 * n))M /srv/lun$n; D=$B/core/fileio_$n/lun$n; mkdir -p $D $T/lun/lun_$n; echo "fd_dev_name=/srv/lun$n,fd_dev_size=$(stat -c %s /srv/lun$n)" >$D/control; echo engine$n >$D/wwn/vpd_unit_serial; echo 1 >$D/enable; ln -s $D $T/lun/lun_$n/lun; done
echo 0 >$T/attrib/authentication; echo 1 >$T/attrib/generate_node_acls; echo 0 >$T/attrib/demo_mode_write_protect; mkdir -p $T/np/0.0.0.0:3260; echo 1 >$T/enable""")


def disks_of(kind):
    """Both computers see them by the same names."""
    if kind == "iscsi":
        for x in (a, b):
            x.sh(f"iscsiadm -m discovery -t sendtargets -p {w.ip} >/dev/null && iscsiadm -m node -T {TARGET} -p {w.ip}:3260 --login >/dev/null")
        disks = [f"/dev/disk/by-path/ip-{w.ip}:3260-iscsi-{TARGET}-lun-{n}" for n in (0, 1)]
        until("the drives of iSCSI", lambda: all(x.run(f"test -b {d}")[0] == 0 for x in (a, b) for d in disks), 60)
        a.sh(f"qemu-img create -q -f qcow2 {disks[1]} 64M && sync")
        return disks
    how = {"nfs4": "-t nfs4 -o vers=4.2", "nfs3": "-t nfs -o vers=3"}[kind]
    for x in (a, b):
        x.sh(f"mkdir -p /mnt/{kind} && mount {how} {w.ip}:/srv/x /mnt/{kind} && grep /mnt/{kind} /proc/mounts", 120)
    a.sh(f"cd /mnt/{kind} && truncate -s 64M raw-{kind} && qemu-img create -q -f qcow2 qcow2-{kind} 64M && sync")
    # A server that has just started gives no locks for some time.
    a.sh(f"flock /mnt/{kind}/raw-{kind} true", 180)
    return [f"/mnt/{kind}/raw-{kind}", f"/mnt/{kind}/qcow2-{kind}"]


def looked(at, disks, said, epoch):
    """The disks after their guest has ended, compared with what it had said."""
    safe, done = map(int, v.re.findall(r"=disks 2 safe (\d+) done (\d+)", said)[-1])
    look = f"import moves\nwrong = moves.looked({disks[0]!r}, {disks[1]!r}, '/root/out', {safe}, {done}, {epoch})\nprint(len(wrong), *wrong[:20], sep=chr(10))\n"
    code, text = at.run("cat >/root/look.py && python3 -B /root/look.py", 180, look)
    good = code == 0 and text.split()[0] == "0"
    check(good and safe > 0, f"{safe} writes of the guest were safe, and all are in both disks", "" if good else text[-2500:])


def go(here, there, wait, cut):
    """Has it move, with `cut` done so many seconds after it is told to let go. What the source and the other one are then."""
    there.at.slow_wire(delay_ms=30)
    uri = f"tcp:{there.at.ip}:{there.port}"
    p = subprocess.Popen([*here.at._ssh(), f"python3 -u /root/ask.py {RUN}/{here.name}.qmp go {uri}"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if (l := p.stdout.readline().strip()) != "ready":
        raise v.Failed(f"{here}: {l} {p.stdout.read()}")
    p.stdin.write("\n")
    p.stdin.flush()
    if cut:
        time.sleep(wait)
        cut()
    p.stdin.close()


def moves(kind, disks, here, epoch):
    for n in range(4):
        there = Machine(b if here.at is a else a, disks, epoch, True).ready()
        go(here, there, 0, None)
        until(f"{there} runs", lambda: there.status() == "running", 60, 0.2)
        m = here.ask("query-migrate")[0]
        check(m["status"] == "completed" and here.status() == "postmigrate", kind, f"move {n + 1}: stopped {m.get('downtime')} ms, {m['ram']['transferred'] >> 20} MiB, with 30 ms more each way")
        there.at.slow_wire()
        there.goes_on()
        here.end()
        here = there
    check(not here.bad(), kind, "after the moves nothing is wrong in the guest", here.bad()[:5])
    return here


def one_of_both(kind, here, there, what, mend, prefer):
    """After a cut: it runs in one at most, and it can be had to go on in one and no more."""
    seen, end = [], time.time() + 150
    while time.time() < end:
        now = [here.status(), there.status() if there.lives() else "gone"]
        if not seen or seen[-1] != now:
            seen.append(now)
            say(f"     {here}: {now[0]}, {there}: {now[1]}")
        if now[0] == "running" and now[1] == "running":
            break
        # Both have made up their mind.
        if None not in now and now[0] not in ("finish-migrate",) and now[1] != "inmigrate":
            break
        time.sleep(2)
    check(now != ["running", "running"], kind, what, "it does not run in both", now)
    mend()
    for x in (a, b):
        x.slow_wire()
    time.sleep(5)
    now = [until(f"{here} answers", here.status, 90), there.status() if there.lives() else "gone"]
    told = (here.ask("query-migrate") or [{}])[0]
    say(f"     mended: {now}, the move is {told.get('status')}: {told.get('error-desc')}; the other says: {there.why()[-600:]}")
    runs = [m for m, s in zip((here, there), now) if s == "running"]
    check(len(runs) < 2, kind, what, "nor after it is mended")
    if not runs:
        both = [m for m in ((here, there) if prefer else (there, here)) if m.lives()]
        for m in both:
            got = m.ask("cont", "query-status")
            say(f"     cont in {m}: {got}")
            if got and got[1].get("status") == "running":
                runs.append(m)
            if kind == "iscsi" and runs:
                # Nothing keeps the other one out there, and whoever said it knows: it was told.
                text = str(told.get("error-desc")) + there.why()
                check("in one computer only" in text, kind, what, "it is said that it must go on in one computer only")
                break
        check(len(runs) == 1, kind, what, "told to go on in both, it does in one", len(runs))
    if not runs:
        raise v.Failed(f"it goes on in none: {here.why()} / {there.why()}")
    stays = runs[0]
    stays.goes_on()
    (there if stays is here else here).end()
    check(not stays.bad(), kind, what, f"nothing is wrong in the guest, that goes on in {stays.at}", "as before" if stays is here else "the new one", stays.bad()[:5])
    return stays


def cuts(kind, disks, here, epoch):
    for n, wait in enumerate(options.cuts):
        there = Machine(b if here.at is a else a, disks, epoch, True).ready()
        go(here, there, wait, lambda: s.cut_between(a, b))
        here = one_of_both(kind, here, there, f"cut after {wait} s:", lambda: s.mend_between(a, b), n % 2)
    return here


def away(kind, disks, here, epoch):
    for n, wait in enumerate(options.cuts):
        there = Machine(b if here.at is a else a, disks, epoch, True).ready()

        def cut():
            w.cut_wire()
            v.threading.Timer(20, w.mend_wire).start()
        go(here, there, wait, cut)
        time.sleep(21)
        here = one_of_both(kind, here, there, f"the disks away for 20 s after {wait} s:", lambda: None, n % 2)
    return here


def restart(kind, disks, here, epoch):
    if kind == "iscsi":
        return here
    w.cut_power()
    time.sleep(5)
    w.start()
    here.goes_on(240)
    # What it wrote before has to be there, and the lock is still its own.
    other = Machine(b if here.at is a else a, disks, epoch + 1)
    until("the other one is refused", lambda: not other.lives(), 120, 1)
    check("lock" in other.why(), kind, "after the server came back the other computer cannot have the disks", other.why()[-300:])
    check(not here.bad(), kind, "the guest saw nothing of the server that lost its power", here.bad()[:5])
    return here


def lost(kind, disks, here, epoch):
    """`here` must not write after somebody else has the disks."""
    if kind == "iscsi":
        return here
    x, y = here.at, b if here.at is a else a
    say("    ", x.run("cat /sys/module/nfs/parameters/recover_lost_locks; grep nfs /proc/mounts")[1].split("\n"))
    cut, take, mended = probe(kind, x, y)
    s.cut_between(x, w)
    cut()
    began, other = time.time(), None
    while time.time() - began < 200:
        m = Machine(y, disks, epoch + 1)
        time.sleep(4)
        if m.lives() and m.status() == "running":
            other = m
            break
        m.end()
        time.sleep(5)
    say(f"     {kind}: the other computer " + (f"has the disks after {time.time() - began:.0f} s" if other else "never has them in 200 s"))
    if other:
        other.goes_on(120)
        until("it writes in the disks", lambda: "=disks 2 safe" in other.said() and int(v.re.findall(r"safe (\d+)", other.said())[-1]) > 200, 60)
    take()
    s.mend_between(x, w)
    mended()
    if not other:
        here.goes_on(240)
        check(not here.bad(), kind, "it goes on when it reaches the server again", here.bad()[:5])
        return here
    end = time.time() + 120
    while time.time() < end and here.status() in ("running", None):
        time.sleep(2)
    check(here.status() != "running", kind, "whoever lost its lock stops", here.status(), here.bad()[:5], here.why()[-500:])
    got = here.ask("cont", "query-status")
    time.sleep(5)
    check(here.status() != "running", kind, "and does not go on when it is asked", got, here.status())
    other.goes_on()
    check(not other.bad(), kind, "the one that has them sees nothing of the other one", other.bad()[:5])
    here.end()
    return other


def main():
    prepares()
    epoch = 1
    for kind in options.only:
        say("==", kind)
        try:
            disks = disks_of(kind)
            here = Machine(a, disks, epoch).ready()
            until("the guest writes in its disks", lambda: "=disks 2 safe" in here.said(), 120, 1)
            here.goes_on()
        except Exception:
            v.broke.append(kind)
            say("BROKE", kind, traceback.format_exc())
            continue
        for part in (moves, cuts, away, restart, lost):
            say("==", kind, part.__name__)
            try:
                here = part(kind, disks, here, epoch)
                epoch = here.epoch
            except Exception:
                v.broke.append((kind, part.__name__))
                say("BROKE", kind, part.__name__, traceback.format_exc())
                for x in (a, b):
                    say(x, x.run(f"systemctl list-units --no-pager 'm*.service'; for f in {RUN}/*.err; do echo == $f; tail -c 600 $f; done; dmesg | tail -n 15", 60)[1][-5000:])
                    # The next part begins with a guest of its own.
                    x.slow_wire()
                    x.run("systemctl kill -s KILL 'm*.service'", 30)
                s.cut.clear(), s.pairs.clear(), s.wires()
                try:
                    if not w.on:
                        w.start()
                    epoch += 2
                    here = until("another machine", lambda: again(disks, epoch), 240, 5)
                except Exception:
                    say("BROKE", kind, "for good", traceback.format_exc())
                    break
        else:
            said, at = here.said(), here.at
            here.end()
            said = at.sh(f"cat {RUN}/{here.name}.txt") or said
            looked(at, disks, said, here.epoch)
        epoch += 2


def again(disks, epoch):
    m = Machine(a, disks, epoch).ready(20)
    until("the guest writes in its disks", lambda: "=disks 2 safe" in m.said(), 120, 1)
    return m


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("image", "engine", "guest"):
        p.add_argument(f"--{name}", required=True)
    p.add_argument("--work", default="/var/tmp/engine-nodes")
    p.add_argument("--only", type=lambda t: t.split(","), default=["nfs4", "nfs3", "iscsi"])
    p.add_argument("--cuts", type=lambda t: [float(n) for n in t.split(",")], default=[0, 0.1, 0.3, 0.8, 2, 4])
    options = p.parse_args()
    with Servers(["a", "b", "w"], image=options.image, work=options.work, memory={"w": 2048, None: 3072}) as s:
        a, b, w = s
        main()
    say(f"{len(v.failed)} failed, {len(v.broke)} broke")
    for one in v.failed + v.broke:
        say("FAIL", str(one)[:700])
    sys.exit(1 if v.failed or v.broke else 0)
