#!/usr/bin/env python3
"""A drive that resets: it forgets what was not flushed, gives an error once, and then works again. What the machine that was writing in
it does next, as a person would do it in the page.

    sudo packaging/trial/resets.py --throwaway --deb oxhive.deb --image system.img --kernel vmlinuz [--turns N] [--rehearse] KIND...

KIND is where that drive is: `local`, in the node itself, or under the server that gives it by `smb`, `nfs` or `iscsi`.

The machine writes one number after another, flushes each one, and only then writes down in another disk, that is sound, up to where they
were confirmed. When it starts it looks for all of them (separate-drives.py). In each turn the drive resets, the machine is paused, and it
is asked to go on. If that is refused, it is stopped by force and started. Either way, nothing that was confirmed to it may be missing: a
machine that goes on where it was has its flush repeated, but not what the drive forgot.

With `local` there is another node, and at the end the drive resets while the machine moves there with its disks: it has to stay paused
where it was, and be in one node only.

A version that lets the machine go on is the control. Under iSCSI and SMB it lost a confirmed write in the first turn. Under NFS it lost
nothing in 5 turns, although the drive forgot 2 writes in each one and the machine was paused, so a green there says nothing of what Oxhive
does. The likely reason, not proved: with direct access the client of NFS keeps each write in its server before it confirms it, so what
fails is a write that was never confirmed, and QEMU repeats it. Without direct access it was not tried."""
import argparse, importlib.util, os, shlex, shutil, sys, traceback

sys.dont_write_bytecode = True
from servers import HERE, Failed, pace, say

_s = importlib.util.spec_from_file_location("drives", f"{HERE}/separate-drives.py")
drives = importlib.util.module_from_spec(_s)
_s.loader.exec_module(drives)

MANY = 300
# Few places, so that it soon writes over what it had: then only a flush can fail, and not the file system that is below.
drives.GUEST = drives.GUEST.replace("#define MANY 30000", f"#define MANY {MANY}")

# What forgets here is not a power cut, and nothing has to be lost but what the machine wrote. Without a flush, all that was written
# would have to be held by the drive.
drives.noise = lambda *_: None

# A drive with a cache, given by NBD. With the signal USR1, the next flush finds that it was reset.
DRIVE = r"""import collections, os, signal, socket, struct, sys, threading, time
file, door = sys.argv[1:]
f = os.open(file, os.O_RDWR)
SIZE = os.lseek(f, 0, os.SEEK_END)
one, before, held = threading.RLock(), collections.deque(), 0
armed, until = False, 0
# As any drive, it writes out the oldest when its cache is full.
CACHE = 64 << 20

def hold(at, n):
    global held
    before.append((at, os.pread(f, n, at)))
    held += n
    while held > CACHE:
        held -= len(before.popleft()[1])

def arm(*_):
    global armed
    armed = True

def flush():
    global armed, until, held
    if armed:
        for at, old in reversed(before):
            os.pwrite(f, old, at)
        print("reset:", len(before), "writes forgotten", flush=True)
        # Whoever is in between may ask again at once by itself.
        armed, until, held = False, time.time() + 0.3, 0
        before.clear()
    if time.time() < until:
        return 5
    before.clear()
    held = 0
    return 0

def talk(c):
    def get(n):
        b = b""
        while len(b) < n:
            x = c.recv(min(n - len(b), 1 << 20))
            if not x:
                raise EOFError
            b += x
        return b
    try:
        # It takes flushes, and writes that are flushed at once.
        c.sendall(b"NBDMAGICIHAVEOPT" + struct.pack(">H", 1))
        get(4)
        while True:
            _, o, n = struct.unpack(">8sII", get(16))
            get(n)
            say = lambda t, d=b"": c.sendall(struct.pack(">QIII", 0x3e889045565a9, o, t, len(d)) + d)
            if o == 1:
                c.sendall(struct.pack(">QH", SIZE, 13) + bytes(124))
                break
            if o in (6, 7):
                say(3, struct.pack(">HQH", 0, SIZE, 13))
                say(1)
                if o == 7:
                    break
            else:
                say(0x80000001)
        while True:
            _, flags, kind, handle, at, n = struct.unpack(">IHHQQI", get(28))
            bad, out = 0, b""
            data = get(n) if kind == 1 else b""
            with one:
                if kind == 0:
                    out = os.pread(f, n, at)
                elif kind == 1:
                    hold(at, n)
                    os.pwrite(f, data, at)
                    if flags & 1:
                        bad = flush()
                elif kind == 2:
                    return
                elif kind == 3:
                    bad = flush()
                else:
                    bad = 22
            c.sendall(struct.pack(">IIQ", 0x67446698, bad, handle) + out)
    except (EOFError, OSError) as e:
        print("closed:", repr(e), flush=True)

signal.signal(signal.SIGUSR1, arm)
s = socket.socket(socket.AF_UNIX)
s.bind(door)
s.listen(8)
while True:
    threading.Thread(target=talk, args=(s.accept()[0],), daemon=True).start()
"""


def drive_that_resets(server):
    """Its second drive, behind a cache of its own."""
    if server.run("modinfo nbd")[0]:
        drives.extra_modules(server)
    server.packages("qemu-utils")
    server.sh("cat >/usr/local/sbin/resets", input=DRIVE)
    server.sh(f"systemd-run -q --unit resets python3 -u /usr/local/sbin/resets {TWO} /run/resets.sock; modprobe nbd nbds_max=4; "
              "for i in $(seq 50); do [ -S /run/resets.sock ] && break; sleep 0.1; done; qemu-nbd -c /dev/nbd0 -f raw 'nbd+unix:///?socket=/run/resets.sock'; "
              "for i in $(seq 50); do [ $(blockdev --getsize64 /dev/nbd0) -gt 0 ] && break; sleep 0.1; done; blockdev --getsize64 /dev/nbd0; cat /sys/block/nbd0/queue/write_cache")


# Asks the kernel itself: its password has a comma and quotes, which `mount` would take for its own.
MOUNT = r"""import ctypes, os, sys
kind, source, options = sys.argv[1:]
at = "/run/of-trial"
os.makedirs(at, exist_ok=True)
c = ctypes.CDLL(None, use_errno=True)
if c.mount(source.encode(), at.encode(), kind.encode(), 0, options.encode()):
    sys.exit("not mounted: " + os.strerror(ctypes.get_errno()))
try:
    f = os.open(at + "/.probe", os.O_WRONLY | os.O_CREAT, 0o600)
    os.write(f, bytes(4096))
    os.fsync(f)
    os.close(f)
    os.unlink(at + "/.probe")
finally:
    c.umount2(at.encode(), 0)
"""


def drive_works(nas):
    """Nothing, or why the drive of the trial itself is not well."""
    code, text = nas.run("systemctl is-active resets && dd if=/dev/zero of=/srv/d/.probe bs=64k count=16 conv=fsync 2>&1 && echo 3 >/proc/sys/vm/drop_caches && ls -la /srv/d && rm /srv/d/.probe", 60)
    return f"its drive does not work: {text.strip()[-300:]}" if code != 0 else ""


def node_reaches(nas, node, kind):
    """Nothing, or why the node cannot use what the server gives without Oxhive. Of iSCSI, only whether it is there: Oxhive has to find it empty."""
    if kind == "iscsi":
        code, text = node.run(f"timeout 5 bash -c '</dev/tcp/{nas.ip}/3260' 2>&1", 30)
    else:
        how = {"nfs": ("nfs4", f"{nas.ip}:/srv/d/m", f"addr={nas.ip},clientaddr={node.ip},proto=tcp"),
               "smb": ("cifs", f"//{nas.ip}/machines", f"ip={nas.ip},user=keeper,pass={drives.PASSWORD.replace(',', ',,')},vers=3.1.1")}[kind]
        code, text = node.run(f"modprobe {how[0].rstrip('4')}; timeout 40 python3 - {shlex.join(how)} 2>&1 || {{ dmesg | tail -n 4; exit 1; }}", 60, input=MOUNT)
    return f"from {node}: {text.strip()[-300:]}" if code != 0 else ""


def served(nas, node, kind, what, limit):
    """Whether there is a server at all. Without one nothing of Oxhive is tried."""
    why = [""]
    def look():
        why[0] = drive_works(nas) or node_reaches(nas, node, kind)
        return not why[0]
    good, t = drives.within(look, limit, 3)
    say(what, f"what {nas} gives {'can' if good else 'cannot'} be used from {node} without Oxhive, after {t:.0f} s", why[0])
    return good


def resets(kind):
    what, local = f"resets {kind}:", kind == "local"
    with drives.servers(["b", "c"] if local else ["nas", "b"], "b" if local else "nas", kept=True) as s:
        b, at = s["b"], s["b" if local else "nas"]
        drive_that_resets(at)
        if local:
            drives.ready_node(b)
            b.sh("mkfs.ext4 -q /dev/nbd0; mkdir -p /srv/d /etc/systemd/system/oxhive.service.d; mount /dev/nbd0 /srv/d; mkdir /srv/d/m; chown oxhive: /srv/d/m")
            b.sh("cat >/etc/systemd/system/oxhive.service.d/override.conf; systemctl daemon-reload; systemctl restart oxhive", input="[Service]\nReadWritePaths=-/srv/d/m\n")
            if not drives.within(lambda: b.api("GET", "/vms")[0] == 200, 120)[0]:
                raise Failed("the page does not come back")
            if r := drives.done(b, "POST", "/storage", {"name": "nas", "path": "/srv/d/m"}):
                raise Failed(f"the drive is not a location: {r}")
        else:
            # The file system of a server with a journal does not go on after such an error, and this is about one that does.
            at.sh("sed -i 's/has_journal,//' /etc/mke2fs.conf")
            drives.ONE = "/dev/nbd0"
            try:
                drives.raise_nas(at, kind, "plain")
            except Failed as e:
                drives.broken(what, "the server could not be prepared:", e)
                return
            drives.ready_node(b, kind)
            served(at, b, kind, what, 120)
            if why := drive_works(at):
                drives.broken(what, why)
                return
            try:
                drives.connect(b, at, kind)
            except Failed as e:
                if served(at, b, kind, what, 20):
                    check(False, what, "it does not connect to a server that can be used without it:", e)
                else:
                    drives.broken(what, "neither Oxhive nor the node alone can use the server:", e)
                return
        drives.make(b, "nas")
        if not check(drives.within(lambda: drives.numbers(b)["kept"] > MANY * 1.2, 400)[0], what, "a machine has written in all its places", drives.numbers(b)):
            return
        paused = 0
        for turn in range(A.turns):
            drives.goes_on(b)
            at.sh("systemctl kill -s USR1 --kill-whom=main resets")
            stopped, _ = drives.within(lambda: drives.machine(b)["status"] == "paused", 30, 0.5)
            m, n = drives.machine(b), drives.numbers(b)
            if at.run("systemctl is-active resets")[0]:
                drives.broken(what, f"{turn}: the drive of the trial has ended by itself:", at.sh("journalctl -u resets -o cat --no-pager | tail -n 5"))
                return
            say(what, f"{turn}:", at.sh("journalctl -u resets -o cat --no-pager | grep reset: | tail -n 1").strip(), "| the machine is", m["status"], m.get("problem"), n)
            if stopped:
                paused += 1
                r = drives.done(b, "POST", "/vms/100/power/resume")
                say(what, f"{turn}: asked to go on: {r or 'it is resumed'}")
                if r:
                    check("force" in r, what, f"{turn}: it is refused saying what to do")
                    check(drives.machine(b)["status"] == "paused", what, f"{turn}: and it stays paused")
                    r = drives.done(b, "POST", "/vms/100/backups")
                    check(r, what, f"{turn}: nor is a backup made of it as it is:", r or "it was made")
                else:
                    say(what, f"{turn}: it goes on: {bool(drives.goes_on(b, 30))}")
            drives.kill(b)
            code, text = b.run(f"runuser -u oxhive -- qemu-img check -f qcow2 $(find {drives.place(b)['path']} -name '*.qcow2' -size +0 | head -n 1)", 200)
            check(code in (0, 3), what, f"{turn}: the disk of the machine has no faults: {code}", text.strip()[-300:])
            # What a server or a node still shows is not what its drive has.
            for x in (at, b):
                x.sh("echo 3 >/proc/sys/vm/drop_caches")
            if not drives.whole(b, what, f"{turn}:"):
                say(at.sh("dmesg | tail -n 8"), b.sh("dmesg | tail -n 8"))
                return
        if not paused:
            drives.broken(what, "the machine never noticed that the drive had reset")
        if local:
            moving(s, what)


def moving(s, what):
    """The drive resets while the machine moves to another node."""
    b, c = s["b"], s["c"]
    drives.ready_node(c)
    c.put(A.iso, "/var/lib/oxhive/iso/numbers.iso")
    c.sh("chown oxhive: /var/lib/oxhive/iso/numbers.iso")
    s.pair(b, c)
    drives.goes_on(b)
    code, t = b.api("POST", "/vms/100/migrate", {"node": c.must("GET", "/nodes")["fingerprint"], "disks": "copy", "limit_mib": 2})
    if code != 202:
        raise Failed(f"it does not move: {code} {t}")
    task = lambda: b.api("GET", f"/tasks/{t['task']}")[1]
    # Its disks and its memory take longer than this at that speed.
    drives.within(lambda: drives.machine(b).get("migration") or task().get("state") != "running", 60, 0.2)
    drives.time.sleep(3)
    if task().get("state") != "running":
        drives.broken(what, "the move ended before the drive could reset:", task())
        return
    b.sh("systemctl kill -s USR1 --kill-whom=main resets")
    ended, _ = drives.within(lambda: task().get("state") in ("ok", "error"), 600)
    end, m, there = task(), drives.machine(b), drives.machine(c)
    say(what, "the move:", end.get("state"), end.get("message"), "| here", m["status"], m.get("problem"), "| there", there["status"])
    if not check(ended and end["state"] == "error" and "drive" in (end.get("message") or ""), what, "a move whose drive resets is given up, and says why"):
        return
    check(m["status"] == "paused" and m.get("problem"), what, "the machine stays paused where it was, and says why")
    check(there["status"] == "unknown", what, "and it is not in the other node")
    r = drives.done(b, "POST", "/vms/100/power/resume")
    check("force" in r, what, "nor is it resumed after the move:", r or "it is")
    for x in (b, c):
        x.sh("echo 3 >/proc/sys/vm/drop_caches")
    drives.whole(b, what, "after the move:")


check, TWO = drives.check, drives.TWO

if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--throwaway", action="store_true", required=True)
    a.add_argument("--deb", required=True)
    a.add_argument("--image", required=True)
    a.add_argument("--kernel", required=True, help="of the small machine")
    a.add_argument("--work", default="/var/tmp/resets")
    a.add_argument("--turns", type=int, default=pace(5, 2))
    a.add_argument("--rehearse", action="store_true", help="all the steps, with fewer turns")
    a.add_argument("kinds", nargs="+", choices=["local", "smb", "nfs", "iscsi"])
    A = drives.A = a.parse_args()
    A.keeps, (A.deb, A.image, A.kernel, A.work) = 0.5, map(os.path.abspath, (A.deb, A.image, A.kernel, A.work))
    shutil.rmtree(A.work, ignore_errors=True)
    os.makedirs(A.work)
    A.iso = drives.numbers_iso(A.work)
    for k in A.kinds:
        print(f"\n=== {k}", flush=True)
        try:
            resets(k)
        except (Exception, SystemExit) as e:
            traceback.print_exc()
            check(False, k, "was cut short:", e)
    say(f"END: {len(drives.failed)} failed, {len(drives.broke)} proved nothing")
    sys.exit(1 if drives.failed else 2 if drives.broke else 0)
