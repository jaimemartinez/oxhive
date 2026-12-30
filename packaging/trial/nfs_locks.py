#!/usr/bin/env python3
"""What becomes of the locks of an NFS drive when its server fails or a node does not reach it, asked of the kernels, of QEMU and of Oxhive.

    sudo packaging/trial/nfs_locks.py --image debian-13-generic-amd64.qcow2 --deb oxhive.deb [--only PART,...] [--rehearse]

`a` and `b` are the nodes, and `w` serves the drive. In `a` there are a program with locks in files of its own, a QEMU that Oxhive does not know,
and a machine of Oxhive. After each fault it is written down what `a` believes, what the server has, and what `b` can take.

    once       the server loses its power
    twice      it loses it again half a minute after it came back
    again      it restarts three times in order, with half a minute between them
    cuts       `a` does not reach it for a minute, three times
    long       `a` does not reach it for longer than the server waits
    asleep     `a` is stopped for as long
"""
import json, sys, time

sys.dont_write_bytecode = True
import servers as v
from servers import SHARES, Servers, Trial, say, small_machine, until

AT = "/var/lib/oxhive-shares/at/nas"
HOLD = r'''
import fcntl, json, os, socket, struct, threading, time
D, F, now = "%s/probe/", {}, time.time
def ofd(fd, kind): fcntl.fcntl(fd, 37, struct.pack("hhqqi4x", kind, 0, 0, 0, 0))
def take(fd, kind): (fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB) if kind == "flock" else ofd(fd, fcntl.F_WRLCK))
def free(fd, kind): (fcntl.flock(fd, fcntl.LOCK_UN) if kind == "flock" else ofd(fd, fcntl.F_UNLCK))
def attempt(f):
    began = now()
    try: r = f(); return f"ok {r if isinstance(r, int) else ''} in {now() - began:.1f} s"
    except OSError as e: return f"{e.strerror} in {now() - began:.1f} s"
for name in ("idle.flock", "idle.ofd", "busy.flock", "busy.ofd"):
    fd = os.open(D + name, os.O_RDWR | os.O_CREAT, 0o666)
    take(fd, name.split(".")[1]); F[name] = [fd, []]
def busy(name):
    n, last = 0, None
    while True:
        n += 1
        r = attempt(lambda: (os.pwrite(F[name][0], str(n).encode().ljust(4096), 0), os.fdatasync(F[name][0])))
        if (k := r.split(" in ")[0]) != last: F[name][1].append(f"{now():.0f}: {r}"); last = k
        time.sleep(0.2)
for name in ("busy.flock", "busy.ofd"): threading.Thread(target=busy, args=(name,), daemon=True).start()
def answer(order):
    out = {}
    for name, (fd, said) in F.items():
        kind = name.split(".")[1]
        if order == "ask":
            out[name] = {"write": attempt(lambda: (os.pwrite(fd, b"x", 8192), os.fsync(fd))), "read": attempt(lambda: (os.posix_fadvise(fd, 0, 0, 4), os.pread(fd, 1, 0))), "told": said[-6:]}
        if order == "again": out[name] = {"unlock": attempt(lambda: free(fd, kind)), "lock": attempt(lambda: take(fd, kind)), "write": attempt(lambda: (os.pwrite(fd, b"y", 8192), os.fsync(fd)))}
        if order == "new":
            new = os.open(D + name, os.O_RDWR); out[name] = {"lock": attempt(lambda: take(new, kind)), "write": attempt(lambda: (os.pwrite(new, b"z", 8192), os.fsync(new)))}
            F[name][0] = new; os.close(fd)
    return out
s = socket.socket(socket.AF_UNIX)
try: os.unlink("/run/hold/s")
except OSError: pass
s.bind("/run/hold/s"); s.listen()
while True:
    c, _ = s.accept(); c.sendall(json.dumps(answer(c.recv(99).decode())).encode()); c.close()
''' % AT
TRY = r'''
import fcntl, os, struct, sys
for name in ("idle.flock", "idle.ofd", "busy.flock", "busy.ofd"):
    fd = os.open("%s/probe/" + name, os.O_RDWR)
    try:
        if name.endswith("flock"): fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        else: fcntl.fcntl(fd, 37, struct.pack("hhqqi4x", 1, 0, 0, 0, 0))
        print(name, "TAKEN")
    except OSError as e: print(name, "refused:", e.strerror)
    os.close(fd)
''' % AT
ASK = "import socket,sys; s=socket.socket(1); s.settimeout(100); s.connect(sys.argv[1]); s.sendall(sys.argv[2].encode()); print(s.makefile().read())"
QMP = r'''
import json, socket, sys
s = socket.socket(1); s.settimeout(40); s.connect("/run/hold/qmp"); f = s.makefile("rw"); f.readline()
for c in [{"execute": "qmp_capabilities"}] + json.loads(sys.argv[1]):
    f.write(json.dumps(c) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "event" not in r: break
    if c["execute"] != "qmp_capabilities": print(c["execute"], json.dumps(r.get("return", r.get("error")))[:900])
'''
IMAGE, ID = f"{AT}/probe/own.qcow2", 100


def user(x, command, limit=60):
    return x.run("cd / && runuser -u oxhive -- " + command, limit)[1].strip()


def hold():
    """The program and the QEMU of `a`, from the beginning."""
    a.sh("systemctl stop hold own 2>/dev/null; systemctl reset-failed hold own 2>/dev/null; mkdir -p /run/hold && chown oxhive /run/hold")
    a.sh("cat >/run/hold/hold.py", input=HOLD)
    a.sh("cat >/run/hold/qmp.py", input=QMP)
    b.sh("cat >/run/try.py", input=TRY)
    a.sh("systemd-run -q --unit=hold -p User=oxhive python3 /run/hold/hold.py")
    file = json.dumps({"driver": "qcow2", "node-name": "disk", "file": {"driver": "file", "node-name": "file", "filename": IMAGE, "cache": {"direct": True}}, "cache": {"direct": True}})
    user(a, f"test -e {IMAGE} || runuser -u oxhive -- true")
    if a.run(f"test -e {IMAGE}")[0]:
        user(a, f"qemu-img create -q -f qcow2 {IMAGE} 1G")
        a.sh("base64 -d >/tmp/own && chmod 644 /tmp/own", input=v.base64.b64encode(v.sector(T.work)))
        say(user(a, f"qemu-io -f qcow2 -c 'write -s /tmp/own 0 512' {IMAGE}"))
    a.sh(f"systemd-run -q --unit=own -p User=oxhive qemu-system-x86_64 -M q35 -accel tcg -m 64 -nodefaults -display none -blockdev {v.shlex.quote(file)} -device virtio-blk-pci,drive=disk,werror=stop,rerror=stop -qmp unix:/run/hold/qmp,server=on,wait=off")
    v.rest(8, 8)


def qmp(*commands):
    return user(a, f"timeout 60 python3 /run/hold/qmp.py {v.shlex.quote(json.dumps(list(commands)))}", 80)


def order(what):
    text = user(a, f"timeout 150 python3 -c {v.shlex.quote(ASK)} /run/hold/s {what}", 160)
    try:
        for n, r in json.loads(text).items():
            say(f"  {what} in a, {n}: {r}")
    except ValueError:
        say(f"  {what} in a:", text)


def take():
    say("  b tries:", user(b, "timeout 100 python3 /run/try.py", 110).replace("\n", "; "))
    for f in (IMAGE, disk()):
        said = user(b, f"timeout 60 qemu-img info {f} 2>&1 | grep -i 'lock\\|virtual size\\|rror' | head -n 2", 70)
        say(f"  b opens {f.rsplit('/', 1)[1]}:", said.replace("\n", "; "))


def disk():
    (d,) = a.must("GET", f"/vms/{ID}")["disks"]
    return f"{AT}/oxhive-disks/{d['place']['file']}"


def told(what):
    say(f"-- {what}")
    say("  the server:\n" + w.sh("""cd /proc/fs/nfsd/clients; for c in */; do grep -h 'clientid\\|^status\\|name\\|since last' $c/info | tr '\\n' ' '; echo; sed 's/superblock: //' $c/states | cut -c1-230; done"""))
    say("  locks in a:", a.sh("cat /proc/locks | wc -l; dmesg | grep -i 'nfs\\|lock' | tail -n 8"))
    order("ask")
    say("  own QEMU:", qmp({"execute": "query-status"}))
    say("  machine of Oxhive:", a.must("GET", f"/vms/{ID}")["status"], "|", a.must("GET", f"/vms/{ID}").get("problem"))
    take()
    # Oxhive looks again by itself every so often.
    for x in (a, b):
        l = next(l for l in x.must("GET", "/storage") if l.get("name") == "nas")
        say(f"  Oxhive in {x} says:", {k: l[k] for k in ("problem", "warnings", "no_locks") if l.get(k)})


def after(what):
    until("the drive answers in both", lambda: all(x.run(f"timeout 10 ls {AT}/probe", 15)[0] == 0 for x in (a, b)), 300, 1)
    v.rest(130, 130)
    told(what)
    order("again")
    take()
    order("new")
    take()
    stop, go = {"execute": "stop"}, {"execute": "cont"}
    active = lambda on: {"execute": "blockdev-set-active", "arguments": {"active": on}}
    say("  own QEMU, off and on:", qmp(stop, active(False), active(True), {"execute": "query-status"}))
    take()
    say("  own QEMU goes on:", qmp(go))
    v.rest(5, 5)
    say("  own QEMU:", qmp({"execute": "query-status"}, {"execute": "query-blockstats"}))
    opened = lambda read: {"execute": "blockdev-reopen", "arguments": {"options": [{"driver": "file", "node-name": "file", "filename": IMAGE, "cache": {"direct": True}, "read-only": read}]}}
    say("  own QEMU, opened again:", qmp(stop, opened(False), go, {"execute": "query-status"}))
    v.rest(5, 5)
    say("  own QEMU:", qmp({"execute": "query-status"}))
    take()
    hold()
    if a.must("GET", f"/vms/{ID}")["status"] != "running":
        say("  the machine of Oxhive is started again")
        a.must("POST", f"/vms/{ID}/power/stop")
        say(a.api("POST", f"/vms/{ID}/power/start"))
        v.rest(10, 10)
    told("from the beginning")


def once():
    told("before")
    w.cut_power()
    w.start()
    after("the power of the server, once")


def twice():
    w.cut_power()
    w.start()
    v.rest(30, 30)
    w.cut_power()
    w.start()
    after("the power of the server, twice")


def again():
    for _ in range(3):
        w.restart()
        v.rest(30, 30)
    after("the server restarted three times")


def cuts():
    for _ in range(3):
        s.cut_between(a, w)
        v.rest(60, 60)
        s.mend_between(a, w)
        v.rest(20, 20)
    after("three cuts of a minute")


def long():
    s.cut_between(a, w)
    v.rest(100, 100)
    take()
    v.rest(60, 60)
    s.mend_between(a, w)
    after("a long cut")


def asleep():
    a.freeze()
    v.rest(100, 100)
    say("  b tries:", user(b, "timeout 100 python3 /run/try.py", 110).replace("\n", "; "))
    v.rest(60, 60)
    a.thaw()
    after("a stop of `a`")


T = Trial(__doc__, [once, twice, again, cuts, long, asleep], minutes=60)
with T, Servers(["a", "b", "w"], image=T.image, work=T.work, memory={"w": 1024, None: 3072}) as s:
    a, b, w = s
    s.install(T.deb, on=[a, b])
    w.packages("nfs-kernel-server")
    s.pair(a, b)
    s.nfs(w, on=[a, b])
    w.sh(f"mkdir -m 777 {SHARES}/nas/probe")
    say(a.sh("uname -r; qemu-system-x86_64 --version | head -n 1; cat /sys/module/nfs/parameters/recover_lost_locks; grep nas /proc/mounts"))
    small_machine(a, ID, "one")
    hold()
    T.run()
T.end()
