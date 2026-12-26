#!/usr/bin/env python3
"""Whether oxhive-shares connects real servers of NFS and SMB, and what happens when they go away.

    sudo packaging/trial/remote-drives.py --bin FOLDER [nfs] [smb] [iscsi] [nvme] [twins] [product]

FOLDER has the built programs. Everything is made apart, in networks and folders of its own with the prefix
`oxtrial`, and removed at the end; nothing is installed. The servers are those of the kernel (nfs, iscsi and
nvme, the last two only with their modules) and an smbd that
is started here with a configuration of its own (smb). `twins` begins two small machines with the kernel of
this one and the same host name, and looks at the locks of a machine that runs in one of them. `product` does the same through the API of oxhive-vm, with a
machine that has its disk there. Without parts, those whose programs are here. It ends with 0 if all went well."""
import glob, argparse, http.client, json, os, pwd, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time, uuid

P = "oxtrial"
SERVER, NODE, OTHER = "10.213.77.2", "10.213.77.1", "10.213.77.3"
USER = "daemon"
PASSWORD = "a, very=odd \"pass\" word"
W = tempfile.mkdtemp(prefix=f"{P}-", dir="/var/tmp")
failed, undo, logs = [], [], []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a, ok=True, **k):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **k)
    if ok and r.returncode:
        raise RuntimeError(f"{' '.join(a)}: {r.stdout}")
    return r.stdout


def inside(ns, *a, **k):
    return sh("ip", "netns", "exec", ns, *a, **k)


def start(name, *a, ns=None, **k):
    log = open(f"{W}/{name}.log", "ab")
    logs.append(log.name)
    p = subprocess.Popen([*(["ip", "netns", "exec", ns] if ns else []), *a], stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True, **k)
    undo.append(lambda: end(p))
    return p


def end(p, sig=signal.SIGTERM):
    if p.poll() is None:
        try:
            os.killpg(p.pid, sig)
            p.wait(8)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)


def network():
    """A bridge in the server's network, with a cable to this one and another to a second node."""
    srv, cli = f"{P}-srv", f"{P}-cli"
    for ns in (srv, cli):
        sh("ip", "netns", "add", ns)
        undo.append(lambda ns=ns: sh("ip", "netns", "del", ns, ok=False))
        inside(ns, "ip", "link", "set", "lo", "up")
    inside(srv, "ip", "link", "add", "name", "br0", "type", "bridge")
    inside(srv, "ip", "addr", "add", f"{SERVER}/24", "dev", "br0")
    inside(srv, "ip", "link", "set", "br0", "up")
    for here, there, ns, addr in (("oxtrial0", "port0", None, NODE), ("oxtrial1", "port1", cli, OTHER)):
        sh("ip", "link", "add", here, "type", "veth", "peer", "name", there)
        sh("ip", "link", "set", there, "netns", srv)
        inside(srv, "ip", "link", "set", there, "master", "br0", "up")
        if ns:
            sh("ip", "link", "set", here, "netns", ns)
        run = (lambda *a: inside(ns, *a)) if ns else sh
        run("ip", "addr", "add", f"{addr}/24", "dev", here)
        run("ip", "link", "set", here, "up")
    undo.append(lambda: sh("ip", "link", "del", "oxtrial0", ok=False))


def cut(on, port="port0"):
    inside(f"{P}-srv", "ip", "link", "set", port, "down" if on else "up")


class Helper:
    """One node: its own oxhive-shares."""

    def __init__(self, name, ns=None):
        self.name, self.ns, self.run, self.dir = name, ns, f"{W}/{name}/run", f"{W}/{name}/drives"
        os.makedirs(self.run)
        self.go()
        undo.append(self.clean)

    def go(self):
        # `ip netns exec` also gives its own view of the file systems, so the second one is looked at from inside.
        # With no more than what its service has.
        unit = open(f"{os.path.dirname(os.path.abspath(__file__))}/../systemd/oxhive-shares.service").read()
        caps = re.search(r"^CapabilityBoundingSet=(.*)$", unit, re.M)[1].split()
        self.p = start(self.name, "setpriv", "--no-new-privs", "--bounding-set", ",".join(["-all", *("+" + c.removeprefix("CAP_").lower() for c in caps)]), f"{A.bin}/oxhive-shares", "serve", "--user", USER, "--run-dir", self.run, "--dir", self.dir, ns=self.ns)
        for _ in range(200):
            try:
                if self.look():
                    return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError("oxhive-shares does not begin: " + open(logs[-1]).read())

    def ask(self, q, limit=70):
        """As the user that it serves."""
        code = "import socket,sys\ns=socket.socket(socket.AF_UNIX);s.settimeout(%d);s.connect(sys.argv[1]);s.sendall(sys.stdin.buffer.read())\nwhile b:=s.recv(65536): sys.stdout.buffer.write(b)" % limit
        u = pwd.getpwnam(USER)
        r = subprocess.run([sys.executable, "-c", code, f"{self.run}/vm.sock"], input=json.dumps(q).encode() + b"\n", stdout=subprocess.PIPE, stderr=subprocess.PIPE, user=u.pw_uid, group=u.pw_gid, extra_groups=[])
        if r.returncode:
            raise OSError(r.stderr.decode()[-300:])
        return json.loads(r.stdout)

    def look(self):
        return self.ask({"op": "look"}, 5)["Ok"]

    def state_of(self, name):
        return next((s for s in self.look()["shares"] if s["name"] == name), None)

    def connect(self, name, what, password=None):
        return self.ask({"op": "connect", "name": name, "what": what, "password": password})

    def leave(self, name, force=False):
        return self.ask({"op": "disconnect", "name": name, "force": force})

    def until(self, name, state, limit=30):
        t = time.time()
        while time.time() - t < limit:
            if (s := self.state_of(name)) and s["state"] == state:
                return True
            time.sleep(0.2)
        return False

    def as_user(self, code, limit=20):
        """Python in the view of that node, as its user. Nothing if it does not end."""
        u = pwd.getpwnam(USER)
        enter = ["nsenter", f"--mount=/proc/{self.pid()}/ns/mnt", "setpriv", f"--reuid={u.pw_uid}", f"--regid={u.pw_gid}", "--clear-groups"]
        try:
            r = subprocess.run([*enter, sys.executable, "-c", code], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=limit)
            return r.stdout.strip()
        except subprocess.TimeoutExpired:
            return None

    def pid(self):
        return next(int(p) for p in os.listdir("/proc") if p.isdigit() and self.is_it(p))

    def is_it(self, p):
        try:
            a = open(f"/proc/{p}/cmdline").read().split("\0")
            return a[0].endswith("oxhive-shares") and self.dir in a
        except OSError:
            return False

    def clean(self):
        for m in reversed([l.split(" ")[4] for l in open("/proc/self/mountinfo") if f" {self.dir}" in l]):
            sh("umount", "-f", "-l", m, ok=False)


def spy():
    """If something hangs, where."""
    time.sleep(25)
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if "oxhive-shares" in os.readlink(f"/proc/{p}/exe"):
                for t in os.listdir(f"/proc/{p}/task"):
                    print("    waiting", p, t, open(f"/proc/{p}/task/{t}/stack").read().split("\n")[:6], flush=True)
        except OSError:
            pass


def timed(f):
    t = time.time()
    return f(), time.time() - t


def said(r):
    return r.get("Err", {}).get("message", "")


def common(kind, what, wrong, password, stop, go):
    """The same for each kind of server."""
    n = Helper(f"{kind}-a")
    for text, (w, p), part in wrong:
        r, t = timed(lambda: n.connect("bad", w, p))
        check(part in said(r) and t < 45, kind, "refuses", text, f"in {t:.1f} s:", said(r) or r)
    check(n.look()["shares"] == [], kind, "nothing is left of what failed")
    r, t = timed(lambda: n.connect("nas", what, password))
    if not check("Ok" in r, kind, f"connects in {t:.1f} s", r):
        return
    folder = r["Ok"]
    put = f"import os;d={folder!r}\nos.makedirs(d+'/x',exist_ok=True);f=open(d+'/x/id','w');f.write('one');f.flush();os.fsync(f.fileno());print(os.stat(d+'/x').st_uid)"
    check(n.as_user(put) == str(pwd.getpwnam(USER).pw_uid), kind, "its user writes there")
    mounts = next(l for l in open("/proc/self/mountinfo") if folder in l)
    check(all(o in mounts for o in ("nosuid", "nodev", "noexec")) and "soft" not in mounts.split(" - ")[1].split(","), kind, "is mounted with hard and without devices:", mounts.split(" - ")[1].strip())
    check("already connected" in said(n.connect("nas2", what, password)), kind, "is not connected twice")

    # Another node with its own network sees the same, and the locks of the first one.
    b = Helper(f"{kind}-b", f"{P}-cli")
    r2 = b.connect("other", what, password)
    if check("Ok" in r2, kind, "a second node connects it", r2):
        there = r2["Ok"]
        check(b.as_user(f"print(open({there!r}+'/x/id').read())") == "one", kind, "the second node sees the same files")
        lock = "import fcntl,struct,sys,time\nf=open(%r,'r+')\nl=struct.pack('hhqqi4x',fcntl.F_WRLCK,0,100,1,0)\ntry:\n fcntl.fcntl(f,37,l);print('taken',flush=True)\nexcept OSError: print('refused',flush=True)\ntime.sleep(%d)"
        t1 = threading.Thread(target=lambda: n.as_user(lock % (folder + "/x/id", 6)))
        t1.start()
        time.sleep(2)
        check(b.as_user(lock % (there + "/x/id", 0)) == "refused", kind, "the lock of one node is seen in the other")
        t1.join()
        check(b.as_user(lock % (there + "/x/id", 0)) == "taken", kind, "and it is free afterwards")
        check("Ok" in b.leave("other"), kind, "the second node leaves")
    end(b.p)

    # The service goes and comes back; the drive stays. If somebody takes it away, it comes back.
    end(n.p, signal.SIGKILL)
    check(os.path.exists(folder + "/x/id"), kind, "the drive goes on without the service")
    n.go()
    check(n.state_of("nas")["state"] == "connected", kind, "after its restart it is still connected")
    sh("umount", folder)
    check(n.until("nas", "connected"), kind, "what somebody unmounted is connected again")
    # As after a restart of the node: nothing mounted, and the server is not there yet.
    end(n.p)
    sh("umount", folder)
    cut(True)
    n.go()
    time.sleep(8)
    s, t = timed(lambda: n.state_of("nas"))
    check(s["state"] == "waiting" and s["problem"] and t < 2, kind, "without its server it says why:", s["problem"])
    check(n.as_user(f"import os\ntry: os.makedirs({folder!r}+'/y');print('written')\nexcept OSError: print('no')") == "no", kind, "nobody writes in the empty folder")
    cut(False)
    check(n.until("nas", "connected", 90), kind, "and connects it when the server comes back")

    # A cut in the middle of writing.
    write = f"import os,time\nf=open({folder!r}+'/x/long','wb')\nfor i in range(400):\n f.write(bytes([i%251])*65536);f.flush();os.fsync(f.fileno());time.sleep(0.01)\nprint('done')"
    out = []
    w = threading.Thread(target=lambda: out.append(n.as_user(write, 240)))
    w.start()
    time.sleep(0.4)
    cut(True)
    time.sleep(3)
    s, t = timed(n.look)
    check(t < 2, kind, f"during a cut it answers in {t:.2f} s")
    check(w.is_alive(), kind, "somebody is writing when the cut comes")
    r, t = timed(lambda: n.leave("nas"))
    s = n.state_of("nas")
    check("Err" in r and t < 20 and s and s["state"] == "connected", kind, f"it is not disconnected under who writes, and stays as it was, {t:.1f} s:", said(r), s)
    time.sleep(20)
    cut(False)
    w.join()
    good = n.as_user(f"d=open({folder!r}+'/x/long','rb').read();print(len(d)==400*65536 and all(d[i*65536:(i+1)*65536]==bytes([i%251])*65536 for i in range(400)))", 60)
    check(out == ["done"] and good == "True", kind, "what was being written during the cut arrived whole", out, good)

    # The server restarts.
    w = threading.Thread(target=lambda: out.append(n.as_user(write, 300)))
    w.start()
    time.sleep(0.4)
    stop()
    time.sleep(4)
    go()
    w.join()
    check(out[-1] == "done", kind, "it goes on after a restart of the server", out[-1])

    hold = threading.Thread(target=lambda: n.as_user(f"import time;f=open({folder!r}+'/x/id');time.sleep(4)"))
    hold.start()
    time.sleep(1)
    check(n.leave("nas").get("Err", {}).get("why") == "busy", kind, "is not disconnected with files open")
    hold.join()
    # Somebody opens, writes and closes without rest, and never asks for it to be written out.
    n.as_user(f"import os;os.makedirs({folder!r}+'/x/quick',exist_ok=True)")
    quick = f"import os,time\nn=0;t=time.time()\ntry:\n while time.time()-t<6:\n  with open({folder!r}+'/x/quick/%d'%n,'wb') as f: f.write(bytes([n%251])*20000)\n  n+=1\nexcept OSError: pass\nprint(n)"
    w = threading.Thread(target=lambda: out.append(n.as_user(quick, 60)))
    w.start()
    time.sleep(1)
    said_no, slow = 0, 0
    while True:
        r, t = timed(lambda: n.leave("nas"))
        slow = max(slow, t)
        if "Err" not in r:
            break
        said_no += 1
        if r["Err"]["why"] != "busy" or n.state_of("nas")["state"] != "connected":
            break
    w.join()
    check(r == {"Ok": None} and slow < 5, kind, f"with somebody who writes without rest it is refused {said_no} times for being in use, never later than {slow:.1f} s", r)
    n.connect("nas", what, password)
    whole = n.as_user(f"print(all(open({folder!r}+'/x/quick/%d'%i,'rb').read()==bytes([i%251])*20000 for i in range({out[-1]})))", 60)
    check(int(out[-1]) > 0 and whole == "True", kind, f"and when it leaves, the {out[-1]} files that were closed are whole", whole)

    # Left behind, while another service has a view of the files of its own where the drive is still mounted.
    view = start(f"{kind}-view", "unshare", "-m", "--propagation", "private", "sleep", "600")
    time.sleep(1)
    cut(True)
    threading.Thread(target=spy, daemon=True).start()
    r, t = timed(lambda: n.leave("nas"))
    print("    without force:", r, f"{t:.1f} s")
    if "Err" in r:
        r, t = timed(lambda: n.leave("nas", True))
        check("Ok" in r and t < 25, kind, f"a server that is gone can be left behind, {t:.1f} s", r)
        check(timed(n.look)[1] < 2, kind, "and the service goes on answering")
    check(n.look()["shares"] == [] and not os.path.exists(folder), kind, "nothing is left")
    cut(False)
    # The network itself needs some seconds after a cut.
    r, t = timed(lambda: next(r for i in range(30) if "Ok" in (r := n.connect("nas", what, password)) or i == 29 or time.sleep(1)))
    check("Ok" in r and n.as_user(f"print(open({folder!r}+'/x/id').read())") == "one", kind, f"the same drive is connected again in {t:.1f} s, with what was in it", r)
    time.sleep(6)
    check(sh("pgrep", "-fc", f"^{A.bin}/oxhive-shares once", ok=False).strip() == "0" and not any("oxhive-shares" in l and "<defunct>" in l for l in sh("ps", "axww").splitlines()), kind, "no process of before is left")
    check("Ok" in n.leave("nas"), kind, "and it is disconnected")
    end(view)
    if password:
        everything = "".join(open(l).read() for l in logs) + sh("ps", "axwwe") + open("/proc/self/mountinfo").read()
        check(password not in everything and "very=odd" not in everything, kind, "the password is in no log, command line or mount")
        kept = f"{n.dir}/private/shares.json"
        check(os.stat(kept).st_mode & 0o077 == 0 and os.stat(os.path.dirname(kept)).st_mode & 0o077 == 0, kind, "what is written down is only for root")
    return n


def nfs_server():
    share = f"{W}/export"
    u = pwd.getpwnam(USER)
    for d in ("good", "root"):
        os.makedirs(f"{share}/{d}")
    os.chown(f"{share}/good", u.pw_uid, u.pw_gid)
    script = f"""set -e
mount --make-rprivate /
mkdir -p {W}/nfs-state && mount -t tmpfs none {W}/nfs-state && mkdir -p {W}/nfs-state/v4recovery {W}/nfs-state/sm
mount --bind {W}/nfs-state /var/lib/nfs
mkdir -p /var/lib/nfs/rpc_pipefs && touch /var/lib/nfs/etab /var/lib/nfs/rmtab
mount -t nfsd nfsd /proc/fs/nfsd
echo {A.lease} > /proc/fs/nfsd/nfsv4leasetime; echo 10 > /proc/fs/nfsd/nfsv4gracetime
for d in good root; do exportfs -o rw,no_subtree_check,root_squash,insecure,fsid=$((++n)) 10.213.77.0/24:{share}/$d; done
rpc.nfsd -N 3 4
trap 'rpc.nfsd 0; exportfs -au; exit' TERM
rpc.mountd -F -N 3 &
echo ready
wait
"""
    return share, script


def nfs():
    share, script = nfs_server()
    now = {}

    def go():
        now["p"] = start("nfs-server", "unshare", "-m", "bash", "-c", script, ns=f"{P}-srv")
        listens(2049)

    go()
    what = lambda path, server=SERVER: {"kind": "nfs", "server": server, "path": path}
    n = common("nfs", what(f"{share}/good"), [("a folder that is not shared", (what("/none"), None), "does not share"), ("a server that is not there", (what("/x", "10.213.77.9"), None), "cannot be reached"),
        ("a name that does not exist", (what("/x", "oxtrial.invalid"), None), "does not exist"), ("a password", (what("/x"), "x"), "no password")], None, lambda: end(now["p"]), go)
    return n


def smb():
    share = f"{W}/smb"
    os.makedirs(f"{share}/files")
    os.makedirs(f"{W}/samba")
    account = pwd.getpwnam(USER)
    os.chown(f"{share}/files", account.pw_uid, account.pw_gid)
    conf = f"{W}/samba/smb.conf"
    open(conf, "w").write(f"""[global]
server role = standalone server
private dir = {W}/samba
state directory = {W}/samba
cache directory = {W}/samba
lock directory = {W}/samba
pid directory = {W}/samba
ncalrpc dir = {W}/samba/rpc
passdb backend = tdbsam:{W}/samba/passdb.tdb
log file = {W}/samba/log
smb ports = 445
bind interfaces only = yes
interfaces = {SERVER}/24
server min protocol = SMB3
disable netbios = yes
load printers = no
[machines]
path = {share}/files
read only = no
valid users = {USER}
""")
    sh("smbpasswd", "-c", conf, "-s", "-a", USER, input=f"{PASSWORD}\n{PASSWORD}\n")
    now = {}

    def go():
        now["p"] = start("smbd", "smbd", "-F", "--no-process-group", "-s", conf, ns=f"{P}-srv")
        listens(445)

    go()
    what = lambda name="machines", user=USER: {"kind": "smb", "server": SERVER, "share": name, "user": user}
    common("smb", what(), [("a wrong password", (what(), "wrong"), "does not accept"), ("a user that is not there", (what(user="nobody-here"), "x"), "does not accept"), ("a folder that is not shared", (what("none"), PASSWORD), "shared folder"),
        ("no password", (what(), None), "password")], PASSWORD, lambda: end(now["p"]), go)


class Api:
    def __init__(self, port):
        self.port, self.cookie = port, ""

    def call(self, method, path, body=None, limit=60):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=limit)
        c.request(method, f"/api{path}", json.dumps(body) if body is not None else None, {"x-oxhive": "1", "content-type": "application/json", "cookie": self.cookie})
        r = c.getresponse()
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        text = r.read()
        return r.status, json.loads(text) if text and b"json" in (r.getheader("content-type") or "").encode() else text

    def done(self, method, path, body=None, limit=120):
        status, r = self.call(method, path, body)
        if status != 202:
            return f"{status}: {r}"
        t = time.time()
        while time.time() - t < limit:
            _, k = self.call("GET", f"/tasks/{r['task']}")
            if k["state"] != "running":
                return k["message"] if k["state"] == "error" else ""
            time.sleep(0.2)
        return "it does not end"


def write(path, text):
    with open(path, "w") as f:
        f.write(text)


def listens(port, limit=60):
    """Waits for a server, also on a computer with much to do."""
    t = time.time()
    while f":{port} " not in inside(f"{P}-srv", "ss", "-ltn"):
        if time.time() - t > limit:
            raise RuntimeError(f"nothing answers on port {port} of the server")
        time.sleep(0.2)


def in_net(ns, f):
    """In a process of its own: the sockets of the servers of the kernel are of the network of whoever asks for them."""
    pid = os.fork()
    if not pid:
        try:
            fd = os.open(f"/run/netns/{ns}", os.O_RDONLY)
            os.setns(fd, os.CLONE_NEWNET)
            f()
            os._exit(0)
        except BaseException as e:
            print("    in the server:", e, flush=True)
            os._exit(1)
    if os.waitpid(pid, 0)[1]:
        raise RuntimeError("the server of the kernel did not begin")


def tree_gone(*steps):
    for how, path in steps:
        try:
            if os.path.lexists(path):
                how(path)
        except OSError as e:
            print("    cleaning:", path, e)


def iscsi_target(files):
    base, tgt = "/sys/kernel/config/target", "iqn.2024-01.com.example:oxtrial"
    for m in ("target_core_mod", "target_core_file", "iscsi_target_mod", "iscsi_tcp"):
        sh("modprobe", m)
    os.makedirs(f"{base}/iscsi", exist_ok=True)
    tpg = f"{base}/iscsi/{tgt}/tpgt_1"

    def clean():
        steps = [(lambda p: write(p, "0"), f"{tpg}/enable"), (os.rmdir, f"{tpg}/np/{SERVER}:3260")]
        for i in range(len(files)):
            steps += [(os.unlink, f"{tpg}/lun/lun_{i}/oxtrial"), (os.rmdir, f"{tpg}/lun/lun_{i}")]
        steps += [(os.rmdir, tpg), (os.rmdir, f"{base}/iscsi/{tgt}")]
        for i in range(len(files)):
            steps += [(os.rmdir, f"{base}/core/fileio_{770 + i}/oxtrial{i}"), (os.rmdir, f"{base}/core/fileio_{770 + i}")]
        tree_gone(*steps)
    undo.append(clean)

    os.makedirs(f"{tpg}/acls", exist_ok=True)
    for i, (path, size) in enumerate(files):
        d = f"{base}/core/fileio_{770 + i}/oxtrial{i}"
        os.makedirs(d)
        write(f"{d}/control", f"fd_dev_name={path},fd_dev_size={size}")
        write(f"{d}/enable", "1")
        write(f"{d}/wwn/vpd_unit_serial", f"oxtrial{i}")
        os.makedirs(f"{tpg}/lun/lun_{i}")
        os.symlink(d, f"{tpg}/lun/lun_{i}/oxtrial")
    for k, v in (("authentication", "1"), ("generate_node_acls", "1"), ("demo_mode_write_protect", "0"), ("cache_dynamic_acls", "1")):
        write(f"{tpg}/attrib/{k}", v)
    write(f"{tpg}/auth/userid", "trial")
    write(f"{tpg}/auth/password", CHAP)
    in_net(f"{P}-srv", lambda: os.makedirs(f"{tpg}/np/{SERVER}:3260"))
    write(f"{tpg}/enable", "1")
    return lambda i, user="trial": {"kind": "iscsi", "server": SERVER, "target": tgt, "lun": i, "user": user}


def nvme_target(files):
    base, nqn = "/sys/kernel/config/nvmet", "nqn.2024-01.com.example:oxtrial"
    for m in ("nvmet", "nvmet_tcp", "nvme_tcp"):
        sh("modprobe", m)
    sub, port = f"{base}/subsystems/{nqn}", f"{base}/ports/7701"
    undo.append(lambda: tree_gone((os.unlink, f"{port}/subsystems/{nqn}"), (os.rmdir, port), *[(os.rmdir, f"{sub}/namespaces/{i + 1}") for i in range(len(files))], (os.rmdir, sub)))
    # If it is cut short, nothing stays trying for ever.
    undo.append(lambda: [write(f"/sys/class/nvme/{c}/delete_controller", "1") for c in (os.listdir("/sys/class/nvme") if os.path.isdir("/sys/class/nvme") else []) if open(f"/sys/class/nvme/{c}/subsysnqn").read().strip() == nqn])
    os.makedirs(sub)
    write(f"{sub}/attr_allow_any_host", "1")
    for i, (path, _) in enumerate(files):
        os.makedirs(f"{sub}/namespaces/{i + 1}")
        write(f"{sub}/namespaces/{i + 1}/device_path", path)
        write(f"{sub}/namespaces/{i + 1}/enable", "1")
    os.makedirs(port)
    for k, v in (("addr_trtype", "tcp"), ("addr_adrfam", "ipv4"), ("addr_traddr", SERVER), ("addr_trsvcid", "4420")):
        write(f"{port}/{k}", v)
    in_net(f"{P}-srv", lambda: os.symlink(sub, f"{port}/subsystems/{nqn}"))
    return lambda i, user=None: {"kind": "nvme", "server": SERVER, "nqn": nqn, "space": i + 1}


CHAP = "oxtrial-secret-1"


def crc32c(c, data):
    for b in data:
        c ^= b
        for _ in range(8):
            c = c >> 1 ^ (0x82f63b78 if c & 1 else 0)
    return c


def blocks(kind, target, password):
    size = 256 << 20
    files = []
    for i in range(2):
        files.append((f"{W}/{kind}{i}.img", size))
        with open(files[i][0], "wb") as f:
            f.truncate(size)
    # Somebody's data in the second one.
    sh("mkfs.ext4", "-q", "-F", "-L", "photos", files[1][0])
    what = target(files)
    n = Helper(f"{kind}-a")
    look = lambda i, p=password: n.ask({"op": "examine", "what": what(i), "password": p}, 100)
    connect = lambda name, i, **k: n.ask({"op": "connect", "name": name, "what": what(i), "password": password, **k}, 900)
    r, t = timed(lambda: look(0))
    if not check(r.get("Ok", {}).get("holds") == {"state": "nothing"} and r["Ok"]["bytes"] == size, kind, f"sees that a drive is empty, {t:.1f} s", r):
        return
    empty = r["Ok"]["seal"]
    if password:
        r = look(0, "wrong-password-1")
        check("does not accept" in said(r), kind, "refuses a wrong password:", said(r) or r)
    r = look(1)["Ok"]
    check(r["holds"]["state"] == "other" and "photos" in r["holds"]["what"], kind, "says what is in the other one:", r["holds"])
    r = connect("photos", 1)
    check("not prepared" in said(r), kind, "does not take it without a yes:", said(r) or r)
    r = connect("photos", 1, erase=empty)
    check("changed" in said(r), kind, "a yes for another drive erases nothing:", said(r) or r)
    check("photos" in sh("blkid", "-p", files[1][0]), kind, "the data of the other one is still there")
    r, t = timed(lambda: connect("san", 0, erase=empty))
    if not check("Ok" in r, kind, f"prepares and connects the empty one, {t:.1f} s", r):
        return
    folder = r["Ok"]
    write_it = f"import os\nf=open({folder!r}+'/long','wb')\nfor i in range(200):\n f.write(bytes([i%251])*65536);f.flush();os.fsync(f.fileno())\nprint('done')"
    verify = f"d=open({folder!r}+'/long','rb').read();print(len(d)==200*65536 and all(d[i*65536:(i+1)*65536]==bytes([i%251])*65536 for i in range(200)))"
    check(n.as_user(write_it, 100) == "done", kind, "its user writes there")
    check("in use" in said(connect("san", 0, erase=empty)), kind, "is not erased while it is connected")
    out = []
    w = threading.Thread(target=lambda: out.append(n.as_user(write_it, 240)))
    w.start()
    time.sleep(0.3)
    cut(True)
    s, t = timed(n.look)
    check(t < 2, kind, f"during a cut it answers in {t:.2f} s")
    time.sleep(35)
    cut(False)
    w.join()
    good = n.as_user(verify, 60)
    check(out == ["done"] and good == "True", kind, "what was being written during a cut of 35 s arrived whole", out, good)
    # The node loses its power: nothing is unmounted, and the mark of who had it stays.
    copy = f"{W}/{kind}-as-it-was.img"
    sh("sync", "-f", folder)
    shutil.copyfile(files[0][0], copy)
    # It does what QEMU does with a disk: the file always open, past the cache, and each write confirmed.
    disk = f"{folder}/disk"
    n.as_user(f"open({disk!r},'wb').write(bytes(4096*4096))")
    code = f"import os,mmap\nf=os.open({disk!r},os.O_RDWR|os.O_DIRECT)\nm=mmap.mmap(-1,4096)\nfor i in range(10**9):\n m[:8]=i.to_bytes(8,'little');os.pwrite(f,m,i%4096*4096);os.fsync(f);open({W + '/count'!r},'w').write(str(i))"
    machine = ["python3", "-c", code]

    def count():
        # Whoever writes it empties it first.
        while not (text := open(f"{W}/count").read()):
            time.sleep(0.01)
        return int(text)

    def goes_on():
        i = count()
        time.sleep(1)
        return count() > i + 5
    m = subprocess.Popen(["nsenter", f"--mount=/proc/{n.pid()}/ns/mnt", *machine], start_new_session=True)
    time.sleep(1)
    r, t = timed(lambda: n.leave("san"))
    check("files open" in said(r) and goes_on(), kind, f"is not disconnected with a disk open there, which goes on being written, {t:.1f} s:", said(r) or r)
    end(m)
    # Somebody else sees it in a view of its own, and there are things without writing.
    lost = lambda: sh("dmesg").count("shut down requested")
    before = lost()
    view = subprocess.Popen(["nsenter", f"--mount=/proc/{n.pid()}/ns/mnt", "unshare", "-m", "--propagation", "private", *machine], start_new_session=True)
    time.sleep(1)
    loose = lambda name: n.as_user(f"import os,hashlib\nb=os.urandom(1<<20)*40\nopen({folder!r}+'/{name}','wb').write(b)\nprint(hashlib.sha256(b).hexdigest())", 60)
    sums = lambda name: n.as_user(f"import hashlib\nprint(hashlib.sha256(open({folder!r}+'/{name}','rb').read()).hexdigest())", 60)
    one = loose("one")
    r, t = timed(lambda: n.leave("san"))
    check("python3 (process" in said(r) and goes_on(), kind, f"is not taken away while another program has a disk open there in a view of its own, says which one it is, and that one goes on writing, {t:.1f} s:", said(r) or r)
    check(os.path.exists(f"/proc/{n.pid()}/root{folder}/one") and sums("one") == one, kind, "and it goes on connected with everything")
    two = loose("two")
    last = count()
    end(view, signal.SIGKILL)
    r, t = timed(lambda: n.leave("san"))
    check("Ok" in r, kind, f"disconnects when that program ends, {t:.1f} s", r)
    r = connect("san", 0)
    check("Ok" in r and sums("one") == one and sums("two") == two, kind, "connected again, what was written without waiting for the drive is whole", r)
    at = n.as_user(f"print(int.from_bytes(open({disk!r},'rb').read()[{last % 4096 * 4096}:][:8],'little'))")
    check(int(at) >= last, kind, "and the disk has the last thing that was confirmed to it", at, last)
    check(lost() == before, kind, "its file system was always closed before its drive went away")
    check("Ok" in n.leave("san"), kind, "disconnects")
    shutil.copyfile(copy, files[0][0])
    name = os.uname().nodename.encode()[:63]
    with open(files[0][0], "r+b") as f:
        # As if it was another node that had it.
        f.seek(1024 + 0x168)
        block = int.from_bytes(f.read(8), "little")
        f.seek(1024 + 0x18)
        at = block << (10 + int.from_bytes(f.read(4), "little"))
        f.seek(at + 16)
        check(f.read(64).split(b"\0")[0] == name, kind, "the drive says which node has it")
        f.seek(at + 16)
        f.write(b"node-b".ljust(64, b"\0"))
        # The kernel checks the sum of that block, which begins from the one of the name of the file system.
        f.seek(1024 + 0x68)
        seed = crc32c(0xffffffff, f.read(16))
        f.seek(1024 + 0x60)
        if int.from_bytes(f.read(4), "little") & 0x2000:
            f.seek(1024 + 0x270)
            seed = int.from_bytes(f.read(4), "little")
        f.seek(at)
        sum_ = crc32c(seed, f.read(1020))
        f.write(sum_.to_bytes(4, "little"))
    r = look(0)
    check(r.get("Ok", {}).get("holds", {}).get("node") == "node-b", kind, "says that another node has it:", r)
    r = connect("san", 0)
    check("node-b" in said(r), kind, "does not take it:", said(r) or r)
    print(f"      {kind} the kernel will look for up to {look(0)['Ok']['holds']['wait']} s", flush=True)
    out = []
    w = threading.Thread(target=lambda: out.append(connect("san", 0, take=True)))
    w.start()
    time.sleep(6)
    s = n.state_of("san") or {}
    check("up to" in (s.get("problem") or ""), kind, "says meanwhile why it takes long:", s.get("problem"))
    r, t = timed(lambda: (n.leave("san"), w.join(30)))
    check(out and "cancelled" in said(out[0]) and n.state_of("san") is None and t < 10, kind, f"and it can be cancelled, {t:.1f} s", out)
    r, t = timed(lambda: connect("san", 0, take=True))
    check("Ok" in r and n.as_user(verify, 60) == "True", kind, f"takes it once somebody says that the other one is off, {t:.1f} s", r)
    # The other drive of the same target, which comes by the same connection.
    r = connect("san2", 1, erase=look(1)["Ok"]["seal"])
    check("Ok" in r, kind, "connects a second drive of the same target", r)
    other = f"import os\nf=open({r.get('Ok', '')!r}+'/x','wb');f.write(b'x'*65536);f.flush();os.fsync(f.fileno());print('done')"
    check("Ok" in n.leave("san") and n.as_user(other) == "done", kind, "disconnects the first one and the second one goes on")
    check("Ok" in connect("san", 0) and n.as_user(verify, 60) == "True", kind, "connects the first one again")
    check("Ok" in n.leave("san2") and n.as_user(verify, 60) == "True", kind, "disconnects the second one and the first one goes on")
    # The service begins again with nothing connected.
    end(n.p)
    sh("umount", folder)
    n.go()
    check(n.until("san", "connected", 90), kind, "connects it again by itself")
    # The kernel takes its device away with the file system mounted, and that mount never works again.
    source = lambda: n.as_user(f"print([l.split()[0] for l in open('/proc/mounts') if l.split()[1]=={folder!r}][-1:])").strip("[]'")
    was = source()
    if kind == "nvme":
        at = "/sys/kernel/config/nvmet/subsystems/nqn.2024-01.com.example:oxtrial/namespaces/1"
        for k, v in (("enable", "0"), ("device_uuid", str(uuid.uuid4())), ("enable", "1")):
            write(f"{at}/{k}", v)
    else:
        write(f"/sys/class/block/{os.path.basename(was)}/device/delete", "1")
    t, r = time.time(), False
    while time.time() - t < 150 and not (r := os.path.basename(source()) in os.listdir("/sys/class/block") and n.as_user(verify, 60) == "True"):
        time.sleep(1)
    check(r, kind, f"a drive whose device was taken away is connected again by itself and whole, {time.time() - t:.0f} s, before {was} and now {source()}", n.state_of("san"))
    # With something that was not asked to be written out, which has to wait and not be lost.
    n.as_user(f"open({folder!r}+'/waits','wb').write(b'7'*300000)")
    cut(True)
    time.sleep(12)
    r, t = timed(lambda: n.leave("san"))
    check("Err" in r and n.state_of("san")["state"] == "connected", kind, f"without force it is not left, {t:.1f} s:", said(r))
    cut(False)
    whole = n.as_user(f"import os;f=open({folder!r}+'/waits','rb');os.fsync(f.fileno());print(f.read()==b'7'*300000)", 90)
    time.sleep(3)
    check(whole == "True" and n.state_of("san")["state"] == "connected", kind, "it goes on when the server comes back, with what was waiting whole", whole)
    def again(t):
        """Tries until it is connected, and says each new reason and what the kernel is waiting for."""
        said_, last = "", 0
        while "Ok" not in (r := connect("san", 0)) and time.time() - t < 400:
            if said(r) != said_:
                said_ = said(r)
                print(f"      {kind} after {time.time() - t:.0f} s: {said_}", flush=True)
            if time.time() - last > 60:
                last = time.time()
                print("      ", [(p, open(p).read().strip()) for p in glob.glob("/sys/class/nvme/*/state")], os.listdir("/sys/fs/ext4"))
                for p in glob.glob("/proc/[0-9]*/stat"):
                    try:
                        if open(p).read().rsplit(")", 1)[1].split()[0] == "D":
                            print("      waiting", open(p).read().split(")")[0], open(p[:-4] + "stack").read().split("\n")[:9], flush=True)
                    except OSError:
                        pass
            time.sleep(3)
        return r

    # At once, before the kernel has noticed, and later.
    for wait in (0, 12):
        cut(True)
        time.sleep(wait)
        r, t = timed(lambda: n.leave("san", True))
        check("Ok" in r and t < 40, kind, f"a server that is gone can be left behind after {wait} s, {t:.1f} s", r)
        if wait:
            break
        cut(False)
        t = time.time()
        r = again(t)
        check("Ok" in r, kind, f"and connected again, {time.time() - t:.0f} s", r)
    cut(False)
    t = time.time()
    r = again(t)
    check("Ok" in r and n.as_user(verify, 60) == "True", kind, f"and connected again when it comes back, {time.time() - t:.0f} s", r)
    check("Ok" in n.leave("san"), kind, "disconnects at the end")
    if password:
        everything = "".join(open(l, errors="replace").read() for l in logs) + sh("ps", "axwwe")
        check(password not in everything, kind, "the password is in no log or command line")


def iscsi():
    was = sh("systemctl", "is-active", "iscsid.service", "iscsid.socket", ok=False).split()
    # So that no other thing of this computer changes.
    undo.append(lambda: [sh("systemctl", "stop", u, ok=False) for u, s in zip(("iscsid.service", "iscsid.socket"), was) if s != "active"])
    def target(files):
        what = iscsi_target(files)
        name = what(0)["target"]
        # If it is cut short, no session stays trying for ever.
        def close():
            cut(False)
            t = time.time()
            while name in sh("iscsiadm", "-m", "session", ok=False) and time.time() - t < 90:
                time.sleep(3)
                sh("iscsiadm", "-m", "node", "-T", name, "--logout", ok=False)
            sh("iscsiadm", "-m", "node", "-T", name, "-o", "delete", ok=False)
        undo.append(close)
        return what
    blocks("iscsi", target, CHAP)


def nvme():
    blocks("nvme", nvme_target, None)


AGENT = """import json,socket,subprocess
s=socket.create_server(('',7000))
while True:
 c,_=s.accept()
 try:
  q=json.loads(c.makefile().readline())
  try: o=subprocess.run(['bash','-c',q['do']],input=q['in'].encode(),stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=q['limit']).stdout
  except subprocess.TimeoutExpired: o=b'(it did not end)'
  c.sendall(o)
 except Exception as e: print(e,flush=True)
 c.close()
"""
INIT = """#!/busybox sh
/busybox mkdir -p /proc /sys /dev /new
/busybox mount -t proc none /proc; /busybox mount -t sysfs none /sys; /busybox mount -t devtmpfs none /dev
for m in $(/busybox cat /order); do /busybox insmod /$m; done
/busybox mount -t 9p -o ro,trans=virtio,version=9p2000.L,msize=262144,cache=loose root /new || /busybox poweroff -f
for d in run tmp var/tmp; do /busybox mount -t tmpfs none /new/$d; done
/busybox cp /agent.py /new/run/
/busybox hostname debian
/busybox ip link set lo up; /busybox ip link set eth0 up; /busybox ip addr add $(/busybox sed 's/.*oxtrial=\\([^ ]*\\).*/\\1/' /proc/cmdline) dev eth0
for d in proc sys dev; do /busybox mount --move /$d /new/$d; done
exec /busybox switch_root /new /usr/bin/env PATH=/usr/sbin:/usr/bin:/sbin:/bin /usr/bin/python3 /run/agent.py
"""


class Twin:
    """A node with a kernel of its own, that sees the files of this one without being able to change them."""

    def __init__(self, n, image):
        self.at, tap = f"10.213.77.{10 + n}", f"tap{n}"
        srv = f"{P}-srv"
        inside(srv, "ip", "tuntap", "add", tap, "mode", "tap")
        inside(srv, "ip", "link", "set", tap, "master", "br0", "up")
        self.p = start(f"twin{n}", "qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-m", "512", "-nodefaults", "-display", "none", "-serial", "stdio", "-no-reboot",
            "-uuid", f"00000000-0000-4000-8000-00000000000{n}", "-kernel", f"/boot/vmlinuz-{os.uname().release}", "-initrd", image, "-append", f"console=ttyS0 quiet panic=-1 oxtrial={self.at}/24",
            "-netdev", f"tap,id=n,ifname={tap},script=no,downscript=no", "-device", f"virtio-net-pci,netdev=n,romfile=,mac=52:54:00:77:00:0{n}",
            "-virtfs", "local,path=/,mount_tag=root,security_model=none,readonly=on,multidevs=remap", ns=srv)
        undo.append(lambda: inside(srv, "ip", "link", "del", tap, ok=False))
        for _ in range(120):
            try:
                if self.do("hostname") == "debian":
                    return
            except OSError:
                time.sleep(0.5)
        raise RuntimeError("the small machine does not begin: " + open(f"{W}/twin{n}.log", errors="replace").read()[-1500:])

    def do(self, command, data="", limit=60):
        with socket.create_connection((self.at, 7000), 2) as s:
            s.settimeout(limit + 5)
            s.sendall(json.dumps({"do": command, "in": data, "limit": limit}).encode() + b"\n")
            out = b""
            while b := s.recv(65536):
                out += b
        return out.decode(errors="replace").strip()

    def serve(self):
        self.do(f"(setsid {A.bin}/oxhive-shares serve --user {USER} --run-dir /run/shares --dir /run/drives >/run/shares.log 2>&1 </dev/null &); for i in $(seq 50); do [ -S /run/shares/vm.sock ] && break; sleep 0.1; done")

    def ask(self, q):
        code = "import socket,sys;s=socket.socket(socket.AF_UNIX);s.connect('/run/shares/vm.sock');s.sendall(sys.stdin.buffer.read());sys.stdout.write(s.makefile().read())"
        out = self.do(f"setpriv --reuid={USER} --regid={USER} --clear-groups python3 -c \"{code}\"", json.dumps(q) + "\n")
        try:
            return json.loads(out)
        except ValueError:
            return {"Err": {"message": out + self.do("cat /run/shares.log")}}

    def machine(self, disk):
        """QEMU with that disk, as Oxhive would have it. It answers what it said if it ended soon."""
        return self.do(f"cd /; setsid setpriv --reuid={USER} --regid={USER} --clear-groups qemu-system-x86_64 -accel tcg -m 32 -nodefaults -display none -drive file={disk},format=raw,if=ide,cache=none </dev/null >/run/machine.log 2>&1 & sleep 4; kill -0 $! 2>/dev/null && echo runs || cat /run/machine.log")


def small_image():
    """What a small machine needs to see the files of this one."""
    root, order = f"{W}/small", []
    os.makedirs(root)
    shutil.copy(shutil.which("busybox"), f"{root}/busybox")
    for m in ("9p", "9pnet_virtio"):
        for l in sh("modprobe", "--show-depends", m).splitlines():
            if l.startswith("insmod "):
                path = l.split()[1]
                name = os.path.basename(path).split(".")[0] + ".ko"
                if name not in order:
                    order.append(name)
                    with open(f"{root}/{name}", "wb") as f:
                        subprocess.run([*({"zst": ["zstd", "-dc"], "xz": ["xz", "-dc"]}.get(path.rsplit(".", 1)[1], ["cat"])), path], stdout=f, check=True)
    for name, text in (("order", "\n".join(order)), ("agent.py", AGENT), ("init", INIT)):
        with open(f"{root}/{name}", "w") as f:
            f.write(text)
    os.chmod(f"{root}/init", 0o755)
    sh("sh", "-c", f"cd {root} && find . | cpio -o -H newc --quiet > {W}/small.img")
    return f"{W}/small.img"


def twins():
    """Two kernels with the same host name, as those of a cloned image, and a machine that runs in the first one."""
    share, script = nfs_server()
    server = start("nfs-server", "unshare", "-m", "bash", "-c", script, ns=f"{P}-srv")
    listens(2049)
    image, u = small_image(), pwd.getpwnam(USER)
    # It writes in its second sector, for ever, a number that grows. If it cannot, it stops.
    sector = bytes.fromhex("31c08ed88ed0bc007c66ff06007ebe007db80043b280cd1372feebed").ljust(256, b"\0") + bytes.fromhex("10000100007e00000100000000000000")
    disk = ""

    def number():
        with open(disk, "rb") as f:
            os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
            f.seek(512)
            return int.from_bytes(f.read(4), "little")

    def grows(wait=4):
        before = number()
        time.sleep(wait)
        return number() - before

    # What the system mounts by itself (fstab) and is then added as a folder, and what is connected from the page.
    rounds = (("fstab, same host name:", False, ("debian", "debian")), ("fstab, each with its host name:", False, ("one", "two")), ("connected from the page, same host name:", True, ("debian", "debian")), ("connected from the page, again:", True, ("debian", "debian")))
    # With a long lease only its time is of interest.
    for how, page, names in rounds if A.lease <= 10 else rounds[2:3]:
        # The server keeps for a while the locks of the machines that were cut off in the round before.
        part = how.replace(" ", "-").strip(":").replace(",", "")
        disk = f"{share}/good/{part}"
        with open(disk, "wb") as f:
            f.write(sector.ljust(510, b"\0") + b"\x55\xaa")
            f.truncate(16 << 20)
        os.chown(disk, u.pw_uid, u.pw_gid)
        pair = [Twin(n + 1, image) for n in (0, 1)]
        a, b = pair
        for t, name in zip(pair, names):
            t.do(f"hostname {name}")
            if page:
                t.serve()

        def connect(t):
            if page:
                r = t.ask({"op": "connect", "name": "nas", "what": {"kind": "nfs", "server": SERVER, "path": f"{share}/good"}, "password": None})
                return r["Ok"] if "Ok" in r else check(False, how, "connects", r)
            out = t.do(f"mkdir -p /run/nas && mount -t nfs4 -o hard {SERVER}:{share}/good /run/nas && echo mounted")
            return "/run/nas" if out == "mounted" else check(False, how, "mounts", out)

        there = connect(a)
        if there:
            r = a.machine(f"{there}/{part}")
            check(r == "runs" and grows() > 0, how, "a machine runs in the first one and writes", r[-160:])
            connect(b)
            mounted = grows()
            time.sleep(20)
            waited = grows()
            ids = [t.do("hostname; cat /sys/fs/nfs/net/nfs_client/identifier").split() for t in pair]
            r = b.machine(f"{there}/{part}")
            lives = grows()
            time.sleep(20)
            later = grows()
            print("     ", how, *ids, "| written in 4 s after the second one mounts it:", mounted, "and 20 s later:", waited, "| the second QEMU says:", r[-160:], "| written after that:", lives, "and 20 s later:", later, flush=True)
            if not page and names[0] == names[1]:
                # Why the page warns. If this ever changes, the warning is not needed.
                check(ids[0] == ids[1] and r == "runs", how, "nothing stops the second one, as expected")
            else:
                check(ids[0] != ids[1], how, "the server can tell them apart")
                check("lock" in r, how, "the second one cannot open the disk")
                check(min(mounted, waited, lives, later) > 0, how, "the machine of the first one goes on writing all the time")
                # Without a goodbye, as when the current goes.
                os.killpg(a.p.pid, signal.SIGKILL)
                t = time.time()
                while (r := b.machine(f"{there}/{part}")) != "runs" and time.time() - t < 2 * A.lease + 90:
                    pass
                check(r == "runs" and grows() > 0, how, f"with the first one dead, the second one starts it after {time.time() - t:.0f} s (the lease here is {A.lease} s)", r[-160:])
        for t in pair:
            end(t.p, signal.SIGKILL)
        for n in (1, 2):
            inside(f"{P}-srv", "ip", "link", "del", f"tap{n}", ok=False)
    end(server)


def product():
    """Through the API, with a machine whose disk is on the network drive."""
    share, script = nfs_server()
    server = start("nfs-server", "unshare", "-m", "bash", "-c", script, ns=f"{P}-srv")
    listens(2049)
    n = Helper("node")
    u = pwd.getpwnam(USER)
    data = f"{W}/data"
    os.makedirs(data)
    os.chown(data, u.pw_uid, u.pw_gid)
    groups = f"--groups={os.stat('/dev/kvm').st_gid}" if os.path.exists("/dev/kvm") else "--clear-groups"

    def go():
        p = start("oxhive-vm", "setpriv", f"--reuid={u.pw_uid}", f"--regid={u.pw_gid}", groups, f"{A.bin}/oxhive-vm", "--data", data, "serve", "--listen", "127.0.0.1:18931", "--shares", f"{n.run}/vm.sock")
        for _ in range(200):
            try:
                socket.create_connection(("127.0.0.1", 18931), 1).close()
                return p
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("oxhive-vm does not begin: " + open(f"{W}/oxhive-vm.log").read())

    vm = go()
    password = next(l.split("Password: ")[1].strip() for l in open(f"{W}/oxhive-vm.log") if "Password: " in l)
    a = Api(18931)
    check(a.call("POST", "/login", {"user": "admin", "password": password, "code": ""})[0] == 200, "product signs in")
    nas = {"name": "nas", "kind": "nfs", "server": SERVER, "folder": f"{share}/root", "safe_writes": "yes"}
    r = a.done("POST", "/shares", nas)
    check(f"user number {u.pw_uid}" in r, "product says who has to be able to write:", r)
    check(a.call("GET", "/shares")[1]["shares"] == [], "product leaves nothing connected after that")
    r = a.done("POST", "/shares", {**nas, "folder": f"{share}/good"})
    check(r == "", "product connects it", r)
    place = lambda: next((l for l in a.call("GET", "/storage")[1] if l["name"] == "nas"), {})
    check(place().get("ready") and place()["kind"] == "nfs4" and place()["safe_writes"] == "yes" and place()["share"]["server"] == SERVER, "product has it as a location", place())
    check(a.call("PUT", "/storage/nas/safe-writes", {"answer": "unknown"})[0] == 204 and any("Nobody has said" in w for w in place()["warnings"]), "product warns while nobody has said that the export is sync")
    settings = {"name": "one", "cores": 1, "memory_mib": 128, "network": {"mode": "none"}}
    check(a.done("POST", "/vms", {"id": 100, "settings": settings, "disks": [{"size_gib": 1, "location": "nas"}]}) == "", "product makes a machine there")
    r = a.done("POST", "/vms/100/power/start")
    check(r == "", "product starts it", r)
    r = a.done("DELETE", "/shares/nas")
    check("move them" in r, "product does not disconnect it with disks there:", r)
    cut(True)
    time.sleep(2)
    slow = max(timed(lambda p=p: a.call("GET", p))[1] for p in ("/vms", "/node", "/shares", "/tasks", "/vms") for _ in range(3))
    check(slow < 2, f"product answers during a cut, the slowest in {slow:.2f} s")
    s, t = timed(place)
    check(s.get("problem") and t < 20, f"product says that it does not answer, in {t:.1f} s:", s.get("problem"))
    end(vm)
    vm, t = timed(go)
    check(t < 15, f"product begins again during the cut in {t:.1f} s")
    cut(False)
    a.call("POST", "/login", {"user": "admin", "password": password, "code": ""})
    t = time.time()
    while not place().get("ready") and time.time() - t < 90:
        time.sleep(1)
    check(place().get("ready"), f"product has it back {time.time() - t:.0f} s after the cut")
    check(a.call("GET", "/vms/100")[1]["status"] == "running", "product: the machine went on")
    a.done("POST", "/vms/100/power/stop")
    time.sleep(2)
    r = a.done("DELETE", "/vms/100")
    check(r == "", "product deletes the machine", r)
    r = a.done("DELETE", "/shares/nas")
    check(r == "" and a.call("GET", "/shares")[1]["shares"] == [] and not place(), "product disconnects it", r)
    end(vm)
    end(server)


NEEDS = {"nfs": ["rpc.nfsd", "rpc.mountd", "exportfs"], "smb": ["smbd", "smbpasswd"], "iscsi": ["iscsiadm", "iscsid", "mkfs.ext4", "blkid"], "nvme": ["mkfs.ext4", "blkid"], "twins": ["rpc.nfsd", "rpc.mountd", "exportfs", "qemu-system-x86_64", "busybox", "cpio", "zstd", "mount.nfs"], "product": ["rpc.nfsd", "rpc.mountd", "exportfs", "qemu-system-x86_64"]}
MODULES = {"nfs": ["nfs", "nfsv4", "nfsd"], "smb": ["cifs"], "iscsi": ["iscsi_tcp", "target_core_mod", "target_core_file", "iscsi_target_mod", "ext4"], "nvme": ["nvme_tcp", "nvmet_tcp", "ext4"], "twins": ["nfs", "nfsv4", "nfsd"], "product": ["nfs", "nfsv4", "nfsd"]}
if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--bin", required=True)
    a.add_argument("--lease", type=int, default=10, help="seconds that the NFS server keeps the locks of who is gone. Servers use 90")
    a.add_argument("parts", nargs="*", choices=[[], *NEEDS])
    A = a.parse_args()
    if os.geteuid():
        sys.exit("it needs root")
    os.chmod(W, 0o755)
    os.environ["PATH"] += ":/usr/sbin:/sbin"
    lacks = {p: [t for t in ts if not shutil.which(t)] for p, ts in NEEDS.items()}
    for p, ms in MODULES.items():
        if m := [m for m in ms if subprocess.run(["modprobe", "-n", "-q", m]).returncode]:
            lacks[p].append(f"in the kernel {os.uname().release}, the modules {' '.join(m)} (some systems have them in linux-modules-extra)")
    parts = A.parts or [p for p in NEEDS if not lacks[p]]
    for p, l in lacks.items():
        if l:
            print(f"{p} cannot be tried on this computer, because it lacks: {', '.join(l)}", flush=True)
            if p in A.parts:
                failed.append((p, "was not tried"))
                parts.remove(p)
    print("packages: nfs-kernel-server samba open-iscsi e2fsprogs qemu-system-x86 busybox cpio zstd", flush=True)
    if not parts:
        sys.exit("NOT TRIED: nothing of what was asked for can be tried here")
    try:
        network()
        for p in parts:
            try:
                {"nfs": nfs, "smb": smb, "iscsi": iscsi, "nvme": nvme, "twins": twins, "product": product}[p]()
            except Exception as e:
                import traceback
                traceback.print_exc()
                check(False, p, "was cut short:", e)
            cut(False)
    finally:
        for f in reversed(undo):
            try:
                f()
            except Exception as e:
                print("cleaning:", e)
        if failed:
            for l in dict.fromkeys(logs):
                print(f"--- {l}\n" + open(l, errors="replace").read()[-3000:])
        if any(P in l for l in open("/proc/self/mountinfo")):
            check(False, "something is still mounted")
        else:
            shutil.rmtree(W, ignore_errors=True)
    print("FAILED:" if failed else "All well", len(failed) or "")
    sys.exit(bool(failed))
