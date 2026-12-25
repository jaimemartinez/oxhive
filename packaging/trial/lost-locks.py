#!/usr/bin/env python3
"""What a machine of QEMU does when its NFS server was out of reach: with its locks kept, lost, or taken by somebody else.
    locks.py --bin FOLDER --trial remote-drives.py [--recover] CUT:WHO[:HOW] ...   WHO: alone other server   HOW: cont reopen relock"""
import argparse, ctypes, fcntl, importlib.util, json, os, pwd, re, shutil, signal, socket, struct, subprocess, sys, time
a = argparse.ArgumentParser(); a.add_argument("--bin", required=True); a.add_argument("--trial", required=True); a.add_argument("--lease", type=int, default=90)
a.add_argument("--recover", action="store_true"); a.add_argument("--no-leases", action="store_true"); a.add_argument("--idle", type=int, default=0, help="seconds between the reading of the note and the cut"); a.add_argument("--give-back", action="store_true", help="make the node give back its delegation of the disk once the machine has it open"); a.add_argument("--clients", action="store_true"); a.add_argument("cases", nargs="+"); X = a.parse_args()
spec = importlib.util.spec_from_file_location("t", X.trial); T = importlib.util.module_from_spec(spec); spec.loader.exec_module(T); T.A = X
W, sh = T.W, T.sh
os.chmod(W, 0o755); os.environ["PATH"] += ":/usr/sbin:/sbin"
# The guest writes a number in each block, in order and confirmed, and says it.
GUEST = r"""#!/busybox sh
/busybox mkdir -p /proc /sys /dev; /busybox mount -t proc none /proc; /busybox mount -t sysfs none /sys; /busybox mount -t devtmpfs none /dev
i=$(/busybox sed 's/.*first=\([0-9]*\).*/\1/' /proc/cmdline)
while :; do
  /busybox printf '%-4096d' $i > /b
  if /busybox dd if=/b of=/dev/vda bs=4096 seek=$((i * 17)) count=1 conv=notrunc,fsync 2>/dev/null; then echo "W $i"; else echo "ERROR $i"; fi
  i=$((i + 1))
  [ $i -lt 14000 ] || /busybox sleep 100000
done
"""
def initrd():
    r = f"{W}/root"; os.makedirs(r); shutil.copy(shutil.which("busybox"), f"{r}/busybox"); open(f"{r}/init", "w").write(GUEST); os.chmod(f"{r}/init", 0o755)
    sh("sh", "-c", f"cd {r} && find . | cpio -o -H newc --quiet > {W}/guest.img")
class Qemu:
    def __init__(s, n, disk, first=1):
        u = pwd.getpwnam(T.USER); s.n = n; s.k = len([l for l in T.logs if "qemu" in l]); s.out = f"{W}/serial{s.k}"; s.q = f"{n.run}/q{s.k}"; open(s.out, "w").close(); os.chown(s.out, u.pw_uid, u.pw_gid)
        kvm = f"--groups={os.stat('/dev/kvm').st_gid}" if os.path.exists("/dev/kvm") else "--clear-groups"
        os.chown(n.run, u.pw_uid, -1) if False else None
        s.q = f"{W}/q/{s.k}"; os.makedirs(f"{W}/q", exist_ok=True); os.chown(f"{W}/q", u.pw_uid, u.pw_gid)
        s.p = T.start(f"qemu{s.k}", "nsenter", f"--mount=/proc/{n.pid()}/ns/mnt", "setpriv", f"--reuid={u.pw_uid}", f"--regid={u.pw_gid}", kvm, "qemu-system-x86_64", "-accel", "kvm", "-m", "128", "-display", "none", "-nic", "none", "-kernel", f"{W}/vmlinuz", "-initrd", f"{W}/guest.img",
            "-append", f"console=ttyS0 quiet first={first}", "-serial", f"file:{s.out}", "-qmp", f"unix:{s.q},server=on,wait=off", "-drive", f"if=none,id=disk0,node-name=top,format=qcow2,discard=unmap,cache.direct=on,cache.no-flush=off,werror=stop,rerror=stop,file={disk}", "-device", "virtio-blk-pci,drive=disk0")
        for _ in range(100):
            if os.path.exists(s.q): break
            time.sleep(.1)
        time.sleep(1)
        if s.p.poll() is not None: raise RuntimeError(open(T.logs[-1]).read())
        s.s = socket.socket(socket.AF_UNIX); s.s.settimeout(30); s.s.connect(s.q); s.f = s.s.makefile("rw"); s.events = []; s.f.readline(); s.ask("qmp_capabilities")
    def ask(s, c, **k):
        s.f.write(json.dumps({"execute": c, "arguments": k}) + "\n"); s.f.flush()
        while True:
            r = json.loads(s.f.readline())
            if "event" in r: s.events.append((r["event"], r.get("data", {}).get("operation"), r.get("data", {}).get("reason")))
            else: return r.get("return", r.get("error"))
    def last(s): return max([int(x) for x in re.findall(r"^W (\d+)", open(s.out, errors="replace").read(), re.M)] or [0])
    def errors(s): return len(re.findall(r"ERROR", open(s.out, errors="replace").read()))
    def status(s): return s.ask("query-status")["status"], s.ask("query-block")[0].get("io-status")
    def pid(s): return next(int(p) for p in os.listdir("/proc") if p.isdigit() and s.mine(p))
    def mine(s, p):
        try: c = open(f"/proc/{p}/cmdline").read(); return c.startswith("qemu-system") and s.q in c
        except OSError: return False
def goes(q, wait=6):
    i = q.last(); time.sleep(wait); return q.last() > i
def resume(q, what):
    r = q.ask("cont"); g = goes(q); print(f"      {what}: {r}, then {q.status()}, writes: {g}", flush=True); return g
def reopen(q, n, disk):
    print("      new way in:", q.ask("blockdev-add", driver="file", **{"node-name": "fresh", "filename": disk, "cache": {"direct": True, "no-flush": False}, "discard": "unmap", "aio": "threads"}))
    print("      changed:", q.ask("blockdev-reopen", options=[{"driver": "qcow2", "node-name": "top", "file": "fresh", "discard": "unmap", "cache": {"direct": True, "no-flush": False}}]), flush=True)
    return resume(q, "resumed after opening it again")
def relock(q, disk):
    """Leaves and takes again the same locks, on what QEMU has open."""
    pid = q.pid(); libc = ctypes.CDLL(None, use_errno=True)
    fds = [int(f) for f in os.listdir(f"/proc/{pid}/fd") if os.readlink(f"/proc/{pid}/fd/{f}") == disk]
    pfd = os.pidfd_open(pid); ok = True
    for f in fds:
        held = [l.split() for l in open(f"/proc/{pid}/fdinfo/{f}") if l.startswith("lock:")]
        mine = libc.syscall(438, pfd, f, 0)
        if mine < 0: print("      no way to its file:", os.strerror(ctypes.get_errno())); return False
        flock = lambda t, a, n: struct.pack("hhqqi4x", t, 0, a, n, 0)
        print("      locks that the node believes:", [" ".join(h[4:]) for h in held])
        ranges = [(h[4], int(h[-2]), int(h[-1])) for h in held]
        try:
            fcntl.fcntl(mine, 37, flock(fcntl.F_UNLCK, 0, 0))
            for t, b, e in ranges: fcntl.fcntl(mine, 37, flock(fcntl.F_RDLCK if t == "READ" else fcntl.F_WRLCK, b, e - b + 1))
            print("      taken again:", len(ranges))
        except OSError as e: print("      NOT taken again:", e); ok = False
        os.close(mine)
    return ok and resume(q, "resumed after taking the locks again")
def clients(now, when):
    """What the server says of its clients and of what each one holds."""
    if not X.clients: return
    look = r"""cd /proc/fs/nfsd/clients 2>/dev/null || exit; for c in *; do echo "$c $(grep -aE '^(name|status|seconds)' $c/info | tr '\n' ' ')"; sed -E 's/^- [^{]*//; s/superblock: "[^"]*", //; s/^/   /' $c/states | cut -c1-170; done"""
    print(f"      -- clients {when}:"); print("        ", (sh("nsenter", f"--mount=/proc/{now['p'].pid}/ns/mnt", f"--net=/proc/{now['p'].pid}/ns/net", "sh", "-c", look) or "nothing").replace("\n", "\n         "), flush=True)
def case(n, far, serve, now, spec):
    cut, who, how = (spec.split(":") + ["cont"])[:3]; cut = int(cut); print(f"\n=== cut of {cut} s, {who}, {how}", flush=True)
    disk = n.folder + f"/{cut}-{who}-{how}.qcow2"
    n.as_user(f"import subprocess;print(subprocess.run(['qemu-img','create','-q','-f','qcow2',{disk!r},'1G'],capture_output=True))")
    q = Qemu(n, disk); time.sleep(4); seen = len(sh("dmesg").splitlines()); print("      before:", q.last(), q.status(), flush=True)
    if who.endswith("asks"):
        for m in (n, far, n, far): m.as_user(f"import os;p={m.folder + '/mark'!r};os.path.exists(p) or open(p,'w').write('m');open(p).read();os.makedirs(os.path.dirname(p) + '/own', exist_ok=True)")
    if who.endswith("replaces"): print("      the node reads a note that is no disk:", n.as_user(f"f={n.folder + '/note'!r};open(f,'w').write('a')"), [n.as_user(f"print(open({n.folder + '/note'!r}).read())") for _ in range(3)]); time.sleep(X.idle)
    if X.give_back: print("      given back:", n.as_user(f"import os;f={disk!r};os.link(f, f + '.x');open(f + '.y', 'x').close();os.rename(f + '.y', f + '.x');os.unlink(f + '.x');print('done')"))
    clients(now, "before")
    if who == "server": T.end(now["p"])
    # A relay in the way that ends: whoever tries is refused at once.
    refuse = lambda on: T.inside(f"{T.P}-srv", "sh", "-c", "nft add table inet oxt; nft 'add chain inet oxt i { type filter hook input priority 0; }'; nft add rule inet oxt i ip saddr " + T.NODE + " tcp dport 2049 reject with tcp reset; nft add rule inet oxt i ip saddr " + T.NODE + " drop" if on else "nft delete table inet oxt")
    off = refuse if who.startswith("reset") else T.cut
    off(True); t = time.time(); sh("sh", "-c", f"echo oxtrial-{spec} >/dev/kmsg")
    if who.endswith("look"):
        time.sleep(max(1, cut - 8)); theirs = far.folder + "/" + os.path.basename(disk)
        print("      the other node only looks:", (far.as_user(f"import subprocess;r=subprocess.run(['qemu-img','info',{theirs!r}],capture_output=True,text=True);print(r.stdout[:60]+r.stderr)", 60) or "it does not end").replace("\n", " | ")[:200])
    if who.endswith("read"):
        time.sleep(max(1, cut - 8)); theirs = far.folder + "/" + os.path.basename(disk)
        print("      the other node only reads, without locks:", far.as_user(f"print(len(open({theirs!r},'rb').read(262144)))", 60))
    ways = {"asks": "open(os.path.dirname(f) + '/mark').read();v = os.statvfs(os.path.dirname(f));d = os.path.dirname(f) + '/own';os.makedirs(d, exist_ok=True);open(d + '/.try', 'w').close();os.remove(d + '/.try')", "replaces": "open(f + '.new', 'w').write('b');os.rename(f + '.new', f)", "stat": "os.stat(f).st_size", "access": "os.access(f, os.W_OK)", "list": "[(e.name, e.stat().st_size) for e in os.scandir(os.path.dirname(f))][:1]", "opens": "os.close(os.open(f, os.O_RDWR))"}
    way = next((w for w in ways if who.endswith(w)), None)
    if way:
        time.sleep(max(1, cut - 8)); theirs = far.folder + "/" + os.path.basename(disk)
        print("      the other node:", way, far.as_user(f"import os;f={theirs!r};print({ways[way]})" if way not in ("replaces", "asks") else f"import os;f={theirs!r};{ways[way]}" if way == "asks" else f"import os;f={far.folder + '/note'!r};{ways[way]};print(open(f).read())", 60))
    if who == "memory":
        # What a server that is short of memory does. It is of the whole computer: only on one that is thrown away.
        assert os.environ.get("CI"), "not on a computer that others use"; time.sleep(max(1, cut - 8)); open("/proc/sys/vm/drop_caches", "w").write("2"); print("      the server forgets what it can")
    if who in ("other", "takes"):
        time.sleep(max(1, cut - 8))
        theirs = far.folder + "/" + os.path.basename(disk)
        r = far.as_user(f"import subprocess;r=subprocess.run(['qemu-io','-c','write -P 7 900M 4k',{theirs!r}],capture_output=True,text=True);print(r.stdout+r.stderr)", 60); print("      the other node writes in it:", (r or "it does not end").strip().replace("\n", " | ")[:300])
    while X.clients and cut - (time.time() - t) > 20: time.sleep(20); clients(now, f"{time.time() - t:.0f} s into the cut")
    time.sleep(max(0, cut - (time.time() - t))); at = q.last()
    if who == "server": serve()
    off(False); t = time.time()
    while time.time() - t < 150 and q.last() == at and q.status()[0] == "running": time.sleep(1)
    print(f"      {time.time() - t:.0f} s after: {q.status()}, last {at} -> {q.last()}, errors seen by the guest: {q.errors()}, events {q.events}", flush=True)
    clients(now, "after")
    good = goes(q)
    if not good and q.status()[0] != "running":
        good = resume(q, "resume 1") or resume(q, "resume 2")
        if not good and how == "reopen": good = reopen(q, n, disk)
        if not good and how == "relock": good = relock(q, disk) or resume(q, "once more")
    print("      kernel:", [re.sub(r"^\[ *[\d.]+\] ", "", l) for l in sh("dmesg").rsplit(f"oxtrial-{spec}", 1)[-1].splitlines() if "NFS" in l or "nfs" in l][-6:])
    last = q.last(); T.end(q.p, signal.SIGKILL); time.sleep(1)
    code = f"""import subprocess
r=subprocess.run(['qemu-img','check',{disk!r}],capture_output=True,text=True);print((r.stdout+r.stderr).splitlines()[-3:])
"""
    raw = f"{W}/raw"; n.as_user(f"import subprocess;print(subprocess.run(['qemu-img','convert','-U','-O','raw',{disk!r},'{W}/q/raw'],capture_output=True,text=True))", 120)
    lost = []
    with open(f"{W}/q/raw", "rb") as f:
        for i in range(1, last + 1):
            f.seek(i * 17 * 4096)
            if f.read(12).split(b" ")[0] != str(i).encode(): lost.append(i)
    print("      disk:", n.as_user(code, 60)); T.check(good, spec, "goes on" if good else "DOES NOT GO ON"); T.check(not lost, spec, f"of {last} confirmed writes, lost:", len(lost), lost[:5]); os.remove(f"{W}/q/raw")
print("kernel", os.uname().release, "|", sh("qemu-system-x86_64", "--version").splitlines()[0], "| lease", X.lease)
LEASES = "/proc/sys/fs/leases-enable"; leases = open(LEASES).read()
try:
    if X.no_leases: open(LEASES, "w").write("0"); print("the server gives no delegations")
    initrd(); shutil.copy(f"/boot/vmlinuz-{os.uname().release}", f"{W}/vmlinuz"); os.chmod(f"{W}/vmlinuz", 0o644); T.network()
    if X.recover:
        sh("modprobe", "nfs"); open("/sys/module/nfs/parameters/recover_lost_locks", "w").write("1")
    share, script = T.nfs_server(); now = {}
    def serve(): now["p"] = T.start("nfs-server", "unshare", "-m", "bash", "-c", script, ns=f"{T.P}-srv"); T.listens(2049)
    serve(); what = {"kind": "nfs", "server": T.SERVER, "path": f"{share}/good"}
    n = T.Helper("node"); n.folder = n.connect("nas", what)["Ok"]; far = T.Helper("far", f"{T.P}-cli"); far.folder = far.connect("nas", what)["Ok"]
    print([l.split(" - ")[1].strip() for l in open("/proc/self/mountinfo") if n.dir in l])
    for c in X.cases:
        try: case(n, far, serve, now, c)
        except Exception as e:
            import traceback; traceback.print_exc(); T.check(False, c, "was cut short:", e); T.cut(False)
finally:
    if X.no_leases: open(LEASES, "w").write(leases)
    for f in reversed(T.undo):
        try: f()
        except Exception as e: print("cleaning:", e)
    if not any(T.P in l for l in open("/proc/self/mountinfo")): shutil.rmtree(W, ignore_errors=True)
print("END", len(T.failed))
