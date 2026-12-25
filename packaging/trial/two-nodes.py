#!/usr/bin/env python3
"""Two nodes of Oxhive with the same NFS drive, one of them cut off, and the questions of high availability meanwhile (this script gives its orders).
    two.py --bin FOLDER --trial remote-drives.py --vm PROGRAM"""
import argparse, http.client, importlib.util, json, os, pwd, re, shutil, subprocess, sys, threading, time
a = argparse.ArgumentParser(); a.add_argument("--bin", required=True); a.add_argument("--trial", required=True); a.add_argument("--vm", required=True); a.add_argument("--lease", type=int, default=90); a.add_argument("--cut", type=int, default=40); a.add_argument("--waits", default="5,300", help="seconds between the start and the cut"); a.add_argument("--runs", type=int, default=1); a.add_argument("--fresh", action="store_true", help="machines created and started at once, and never stopped, instead of started again"); a.add_argument("--no-outsider", action="store_true"); X = a.parse_args()
spec = importlib.util.spec_from_file_location("t", X.trial); T = importlib.util.module_from_spec(spec); spec.loader.exec_module(T); T.A = X
W, sh, check = T.W, T.sh, T.check
os.chmod(W, 0o755); os.environ["PATH"] += ":/usr/sbin:/sbin"
CODE = """
.code16
start: xor %ax,%ax; mov %ax,%ds; mov %ax,%ss; mov $0x7c00,%sp; sti
again: mov $dap,%si; mov $0x4300,%ax; mov $0x80,%dl; int $0x13; jc bad; incl lba
wait: mov $0x86,%ah; mov $3,%cx; xor %dx,%dx; int $0x15; jmp again
bad: hlt; jmp again
dap: .byte 16,0; .word 8; .word 0x8000,0
lba: .long 2048; .long 0
.org 510
.word 0xaa55
"""
def boot():
    open(f"{W}/b.s", "w").write(CODE); sh("as", "--32", "-o", f"{W}/b.o", f"{W}/b.s"); sh("ld", "-m", "elf_i386", "-Ttext", "0x7c00", "--oformat", "binary", "-e", "start", "-o", f"{W}/boot", f"{W}/b.o"); os.chmod(f"{W}/boot", 0o644)
class Node(T.Api):
    def __init__(s, name, ns):
        super().__init__(18931); s.name, s.ns, s.h = name, ns, T.Helper(name, ns); s.data = f"{W}/{name}-data"; os.makedirs(s.data); u = pwd.getpwnam(T.USER); os.chown(s.data, u.pw_uid, u.pw_gid)
        kvm = f"--groups={os.stat('/dev/kvm').st_gid}" if os.path.exists("/dev/kvm") else "--clear-groups"; pid = s.h.pid(); s.net = f"/proc/{pid}/ns/net"
        s.p = T.start(f"vm-{name}", "nsenter", f"--mount=/proc/{pid}/ns/mnt", f"--net={s.net}", "setpriv", f"--reuid={u.pw_uid}", f"--regid={u.pw_gid}", kvm, X.vm, "--data", s.data, "serve", "--listen", "127.0.0.1:18931", "--shares", f"{s.h.run}/vm.sock"); log = T.logs[-1]
        for _ in range(300):
            if "Password: " in open(log).read(): break
            time.sleep(.1)
        time.sleep(1); password = next(l.split("Password: ")[1].strip() for l in open(log) if "Password: " in l)
        assert s.call("POST", "/login", {"user": "admin", "password": password, "code": ""})[0] == 200
        r = s.done("POST", "/shares", {"name": "nas", "kind": "nfs", "server": T.SERVER, "folder": SHARE, "safe_writes": "yes"}); assert r == "", r
    def inside(s, f):
        out = []
        def go():
            with open(s.net) as n: os.setns(n.fileno(), os.CLONE_NEWNET)
            try: out.append(f())
            except Exception as e: out.append(e)
        t = threading.Thread(target=go); t.start(); t.join()
        if isinstance(out[0], Exception): raise out[0]
        return out[0]
    def call(s, *a, **k): return s.inside(lambda: T.Api.call(s, *a, **k))
    def ha(s, method, path, body=None):
        def f():
            c = http.client.HTTPConnection("127.0.0.1", 18931, timeout=60); c.request(method, "/ha/machines" + path, json.dumps(body) if body is not None else None, {"content-type": "application/json", "authorization": "Bearer " + TOKEN(s)}); r = c.getresponse(); return r.status, json.loads(r.read() or b"null")
        return s.inside(f)
    def machine(s, id): return s.call("GET", f"/vms/{id}")[1]
    def listed(s, id): return next(m for m in s.ha("GET", "")[1]["machines"] if m["id"] == id)
    def make(s, id, name):
        r = s.done("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 20, "location": "nas"}]}); assert r == "", r
        # Looked for on the server itself, by names only: a node that lists the folder of another makes the server take its delegations back.
        found = [os.path.relpath(p, SHARE) for p in sh("find", SHARE + "/oxhive-disks", "-name", f"{name}-0-*.qcow2").split()]; assert len(found) == 1, found
        new = [f"{s.h.dir}/at/nas/{found[0]}"]
        print("     ", s.name, id, s.h.as_user(f"import subprocess;r=subprocess.run(['qemu-io','-f','qcow2','-c','write -s {W}/boot 0 512',{new[0]!r}],capture_output=True,text=True);print((r.stdout+r.stderr).strip()[:90])")); r = s.done("POST", f"/vms/{id}/power/start"); assert r == "", r
def clients(when):
    """What the server says that each node holds."""
    pid = next(p for p in os.listdir("/proc") if p.isdigit() and "rpc.mountd" in open(f"/proc/{p}/cmdline").read().split("\0")[0] and sh("ip", "netns", "identify", p, ok=False).strip() == f"{T.P}-srv")
    look = r"""cd /proc/fs/nfsd/clients; for c in *; do echo "$c $(grep -aE '^(status|seconds|address)' $c/info | tr '\n' ' ')"; sed -E 's/^- [^{]*//; s/superblock: "[^"]*", //; s/^/   /' $c/states | grep -v 'type: layout' | cut -c1-150; done"""
    print(f"      -- the server, {when}:\n        ", sh("nsenter", f"--mount=/proc/{pid}/ns/mnt", f"--net=/proc/{pid}/ns/net", "sh", "-c", look, ok=False).strip().replace("\n", "\n         "))
    print("      -- disks:", sh("sh", "-c", f"cd {SHARE}/oxhive-disks && find . -type f -name '*qcow2*' | xargs -r stat -c '%n inode %i names %h'", ok=False).strip().replace("\n", " | "))
    print("      -- shared copy:", sh("sh", "-c", f"cd {SHARE}/oxhive-machines && find . -name '*.json' | xargs -r stat -c '%n inode %i written %y'", ok=False).strip(), flush=True)
def TOKEN(s): return open(next(p for p in (f"{s.data}/ha/api.token", f"{s.data}/api.token") if os.path.exists(p))).read().strip()
def token(s):
    os.makedirs(f"{s.data}/ha", exist_ok=True); open(f"{s.data}/ha/api.token", "w").write(os.urandom(16).hex()); sh("chown", "-R", T.USER, f"{s.data}/ha")
def state(n, id): m = n.machine(id); return m["status"], (m["problem"] or "")[:90]
stop = threading.Event()
IDS = [100, 200]
def ha_life(a, b):
    """What oxhive-ha does: the deadline goes on where it runs, and the other node is asked."""
    seen, last = "", 0
    while not stop.is_set():
        try:
            STILL.acquire(); epoch, id = EPOCH[0], IDS[0]; identity = a.listed(id)["identity"]; now = a.ha("GET", "")[1]["now"]; r = a.ha("POST", f"/{id}/extend", {"identity": identity, "epoch": epoch, "until": now + 600_000})
            if r[0] != 200: print("      extend:", r)
            seen = a.listed(id).get("seen", "")
        except Exception as e: print("      extend:", e)
        finally: STILL.release()
        if time.time() - last > ASK:
            last = time.time()
            try: r = b.ha("POST", f"/{id}/can-start", {"identity": identity, "epoch": epoch, "seen": seen}); ANSWERS.append((round(time.time() - T0), r[1].get("yes"), r[1].get("why", "")[:80], f"{time.time() - last:.1f} s"))
            except Exception as e: ANSWERS.append((round(time.time() - T0), "fails", str(e)[:80]))
        stop.wait(2)
ASK, ANSWERS, T0, T1 = 30, [], time.time(), 9e9
def outsider(n):
    """A backup, or a person: the sizes and the first bytes of all, from another computer."""
    return n.h.as_user(f"""
import glob, os, time
t, out = time.time(), []
for f in glob.glob({n.h.dir + "/at/nas/oxhive-disks/*/*.qcow2"!r}):
    try: out.append(os.stat(f).st_size and len(open(f, "rb").read(512)))
    except OSError as e: out.append(str(e))
print(out, f"{{time.time() - t:.1f}} s")""")
EPOCH, STILL = [1], threading.Lock()
def again(n, id):
    if id == IDS[0]:
        # Only high availability starts what it protects: stopped, and started with the next epoch.
        with STILL:
            i = n.listed(id)["identity"]; r = [n.ha("POST", f"/{id}/stop", {"identity": i, "epoch": EPOCH[0]})[0]]; end = time.time() + 60
            while state(n, id)[0] != "stopped" and time.time() < end: time.sleep(.5)
            EPOCH[0] += 1; r.append(n.ha("POST", f"/{id}/start", {"identity": i, "epoch": EPOCH[0], "until": n.ha("GET", "")[1]["now"] + 600_000})); end = time.time() + 60
            while state(n, id)[0] != "running" and time.time() < end: time.sleep(.2)
            return r
    if state(n, id)[0] != "stopped": n.done("POST", f"/vms/{id}/power/stop")
    r = n.done("POST", f"/vms/{id}/power/start"); return r
def fresh(a, b, run):
    """Two new machines, that nobody has stopped since they were created."""
    with STILL:
        old = a.listed(IDS[0]); a.ha("POST", f"/{IDS[0]}/stop", {"identity": old["identity"], "epoch": EPOCH[0]}); b.done("POST", f"/vms/{IDS[1]}/power/stop")
        IDS[:] = [100 + run, 200 + run]; EPOCH[0] = 1; a.make(IDS[0], f"one{run}"); b.make(IDS[1], f"two{run}")
def trial(who, wait, a, b, run):
    P, U = IDS; n, other, port = (a, b, "port1") if who == "a" else (b, a, "port0"); what = f"{'the owner of the protected machine' if who == 'a' else 'the node that asks'} is cut off {wait} s after {'being created and started' if X.fresh else 'the start'}, run {run}"
    print(f"\n=== {what}", flush=True)
    if not X.fresh: print("      started:", repr(again(a, P)), repr(again(b, U)))
    if not X.fresh or who == "a": time.sleep(wait)
    ANSWERS.clear(); seen = len(sh("dmesg").splitlines())
    ran = {id: state(m, id)[0] == "running" for m, id in ((a, P), (b, U))}
    print("      before:", "protected on a:", state(a, P), "| not protected on b:", state(b, U), "| seen:", a.listed(P).get("seen")); clients("before")
    T.cut(True, port); t = time.time(); print(f"      cut from {t - T0:.0f} to {t - T0 + X.cut:.0f} s"); time.sleep(min(X.lease + 5, X.cut - 12))
    if who == "b":
        v = a.machine(P)["settings"]; v["name"] = f"new{int(time.time())}"; print("      settings of the protected one changed:", repr(a.done("PUT", f"/vms/{P}", v)))
    if not X.no_outsider: threading.Thread(target=lambda: print("      the outsider:", outsider(other)), daemon=True).start()
    time.sleep(max(0, X.cut - 2 - (time.time() - t))); clients("at the end of the cut"); time.sleep(2); T.cut(False, port); time.sleep(max(25, X.lease / 3))
    print("      questions:", ANSWERS); print("      kernel:", [re.sub(r"^\[ *[\d.]+\] ", "", l) for l in sh("dmesg").splitlines()[seen:] if "lost" in l]); clients("after")
    for m, id, whose in ((a, P, "protected"), (b, U, "not protected")):
        x = state(m, id)
        if not ran[id]: print("      it did not run before this cut:", whose); continue
        check(x[0] == "running", f"{what} | {'the cut one' if m is n else 'the other'}, {whose}:", x)
        if x[0] != "running":
            print("      resume:", m.done("POST", f"/vms/{id}/power/resume")); time.sleep(5); print("      after resuming:", state(m, id), m.machine(id).get("problem_stays"))
try:
    X.vm = shutil.copy(X.vm, f"{W}/oxhive-vm"); os.chmod(X.vm, 0o755)
    boot(); T.network(); share, script = T.nfs_server(); SHARE = f"{share}/good"; T.start("nfs-server", "unshare", "-m", "bash", "-c", script, ns=f"{T.P}-srv"); T.listens(2049)
    a = Node("far", f"{T.P}-cli"); b = Node("node", None); token(a); token(b)
    a.make(100, "one0"); b.make(200, "two0"); T1 = time.time(); threading.Thread(target=ha_life, args=(a, b), daemon=True).start()
    for wait in map(int, X.waits.split(",")):
        for run in range(1, X.runs + 1):
            if X.fresh: fresh(a, b, run + wait % 97)
            for who in "ab": trial(who, wait, a, b, run)
finally:
    stop.set(); time.sleep(3)
    for p in sh("sh", "-c", f"pgrep -f '{W}/' || true").split():
        try:
            if int(p) != os.getpid() and "qemu" in open(f"/proc/{p}/cmdline").read(): os.kill(int(p), 9)
        except OSError: pass
    for f in reversed(T.undo):
        try: f()
        except Exception as e: print("cleaning:", e)
    if not any(T.P in l for l in open("/proc/self/mountinfo")): shutil.rmtree(W, ignore_errors=True)
print("END", len(T.failed))
