#!/usr/bin/env python3
"""Backups in the folder of a real network drive, with two nodes that use it at once.

    sudo CI=true packaging/trial/backup-drives.py --bin FOLDER (nfs4 | nfs3 | smb) [--before]

FOLDER has the built programs: oxhive-vm, oxhive-backup, oxhive-box and oxhive-shares. The servers of NFS and SMB are
those of this system, and their configuration is changed: only for a computer that is thrown away afterwards, and it
refuses to run without CI=true. NFS 4 and SMB are connected by oxhive-shares, as from the page, each node in a network
of its own. NFS 3 is not offered there, so it is mounted by hand. With --before the programs are those that could not
lock over NFS 4, and it goes well if the first backup fails for that.
packages: nfs-kernel-server nfs-common samba runc dmsetup e2fsprogs qemu-system-x86 qemu-utils"""
import argparse, base64, importlib.util, os, pwd, re, shutil, subprocess, sys, threading, time, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("drives", f"{HERE}/remote-drives.py")
R = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(R)
check, sh, start, end, W = R.check, R.sh, R.start, R.end, R.W
ME, NET = pwd.getpwnam(R.USER), "10.213.94"
SERVER = f"{NET}.1"
AS_ME = ["setpriv", f"--reuid={ME.pw_uid}", f"--regid={ME.pw_gid}"]
BEGAN = time.time()


def say(*a):
    print(f"[{time.time() - BEGAN:5.0f}]", *a, flush=True)


def until(what, f, limit=60):
    began = time.time()
    while time.time() - began < limit:
        if r := f():
            return r
        time.sleep(0.3)
    raise RuntimeError(f"never: {what}")


# ---- The network and the servers ----

def network():
    """This computer is the server, and each node is in a network of its own."""
    sh("ip", "link", "add", "name", "oxtrialb", "type", "bridge")
    R.undo.append(lambda: sh("ip", "link", "del", "oxtrialb", ok=False))
    sh("ip", "addr", "add", f"{SERVER}/24", "dev", "oxtrialb")
    sh("ip", "link", "set", "oxtrialb", "up")
    for n, name in enumerate(("a", "b"), 2):
        ns = f"{R.P}-{name}"
        sh("ip", "netns", "add", ns)
        R.undo.append(lambda ns=ns: sh("ip", "netns", "del", ns, ok=False))
        sh("ip", "link", "add", f"oxtrialb{name}", "type", "veth", "peer", "name", "eth0", "netns", ns)
        sh("ip", "link", "set", f"oxtrialb{name}", "master", "oxtrialb", "up")
        for a in (("link", "set", "lo", "up"), ("addr", "add", f"{NET}.{n}/24", "dev", "eth0"), ("link", "set", "eth0", "up")):
            sh("ip", "-n", ns, *a)


def folder(path):
    os.makedirs(path)
    os.chown(path, ME.pw_uid, ME.pw_gid)
    return path


def nfs_server():
    ran = sh("systemctl", "is-active", "nfs-server", ok=False).strip() == "active"
    for d in ("/etc/nfs.conf.d", "/etc/exports.d"):
        os.makedirs(d, exist_ok=True)
    R.undo.append(lambda: (sh("rm", "-f", "/etc/nfs.conf.d/oxtrial.conf", "/etc/exports.d/oxtrial.exports"), sh("exportfs", "-ra"), sh("systemctl", "restart" if ran else "stop", "nfs-server")))
    R.write("/etc/nfs.conf.d/oxtrial.conf", "[nfsd]\nlease-time=10\ngrace-time=10\nthreads=8\nvers3=y\nvers4=y\n")
    share = folder(f"{W}/export")
    R.write("/etc/exports.d/oxtrial.exports", f"{share} {NET}.0/24(rw,sync,no_subtree_check,root_squash,insecure,fsid=78)\n")
    sh("systemctl", "restart", "nfs-server")
    return share, lambda: sh("systemctl", "restart", "nfs-server")


def smb_server():
    share, state, now = folder(f"{W}/smb"), f"{W}/samba", {}
    os.makedirs(state)
    folders = "\n".join(f"{k} = {state}" for k in ("private dir", "state directory", "cache directory", "lock directory", "pid directory"))
    R.write(f"{state}/smb.conf", f"[global]\nserver role = standalone server\n{folders}\nncalrpc dir = {state}/rpc\npassdb backend = tdbsam:{state}/passdb.tdb\nlog file = {state}/log\nsmb ports = 445\nbind interfaces only = yes\ninterfaces = {SERVER}/24\n"
            f"server min protocol = SMB3\ndisable netbios = yes\nload printers = no\n[backups]\npath = {share}\nread only = no\nvalid users = {R.USER}\n")
    sh("systemctl", "stop", "smbd", ok=False)
    sh("smbpasswd", "-c", f"{state}/smb.conf", "-s", "-a", R.USER, input=f"{R.PASSWORD}\n{R.PASSWORD}\n")

    def go():
        now["p"] = start("smbd", "smbd", "-F", "--no-process-group", "-s", f"{state}/smb.conf")
        until("smbd answers", lambda: ":445 " in sh("ss", "-ltn"))

    def again():
        end(now["p"])
        time.sleep(2)
        go()

    go()
    return "backups", again


# ---- A node ----

class Node:
    def __init__(self, n, kind, what):
        self.n, self.name = n, "ab"[n]
        self.data, self.run, self.port = folder(f"{W}/data-{self.name}"), f"{W}/run-{self.name}", 18940 + n
        if kind == "nfs3":
            self.enter, self.drive = [], f"{W}/nfs3-{self.name}"
            os.makedirs(self.drive)
            # Each one is a client by itself, with its locks and its memory of the files.
            sh("mount", "-t", "nfs", "-o", "vers=3,hard,nosharecache", f"{SERVER}:{what}", self.drive)
            R.undo.append(lambda: sh("umount", "-f", "-l", self.drive, ok=False))
        else:
            helper = R.Helper(f"drives-{self.name}", f"{R.P}-{self.name}")
            ask = {"kind": "smb", "server": SERVER, "share": what, "user": R.USER} if kind == "smb" else {"kind": "nfs", "server": SERVER, "path": what}
            r = helper.connect("nas", ask, R.PASSWORD if kind == "smb" else None)
            if "Ok" not in r:
                raise RuntimeError(f"oxhive-shares does not connect it: {r}")
            self.enter, self.drive = ["nsenter", f"--mount=/proc/{helper.pid()}/ns/mnt"], r["Ok"]
        self.repo = f"{self.drive}/oxhive"
        mounts = sh(*self.enter, "cat", "/proc/self/mountinfo")
        say(self.name, "has it as", next(l for l in mounts.splitlines() if self.drive in l).split(" - ")[1])
        self.vm_of(kvm=f"--groups={os.stat('/dev/kvm').st_gid}" if os.path.exists("/dev/kvm") else "--clear-groups")

    def vm_of(self, kvm):
        box = [f"{A.bin}/oxhive-box", "--data", f"{W}/box-{self.name}", "--run-dir", self.run, "--vm-user", str(ME.pw_uid), "--prefix", f"ox{self.name}", "--network", f"10.{218 + self.n}.0.0", "--first-user", str(2_300_000_000 + self.n * 200_000_000), "--reserve-mib", "200"]
        os.makedirs(f"{W}/box-{self.name}", 0o711)
        os.makedirs(self.run, 0o755)
        if A.containers:
            R.undo.append(lambda: sh(*box, "stop-all", ok=False))
            start(f"box-{self.name}", *box, "serve")
        self.vm = start(f"vm-{self.name}", *self.enter, *AS_ME, kvm, f"{A.bin}/oxhive-vm", "--data", self.data, "serve", "--listen", f"127.0.0.1:{self.port}", "--boxes", f"{self.run}/vm.sock", "--backup-dir", self.repo)
        log = lambda: open(f"{W}/vm-{self.name}.log").read()
        password = until("the password of the first user", lambda: re.search(r"Password: (\S+)", log()), 30)[1]
        self.api = R.Api(self.port)

        def signed_in():
            try:
                return self.api.call("POST", "/login", {"user": "admin", "password": password, "code": ""})[0] == 200
            except OSError:
                return False

        until("it answers", signed_in, 30)
        if A.containers:
            until("the containers answer", lambda: self.get("/containers")["state"] == "ok", 30)

    def get(self, path):
        status, r = self.api.call("GET", path)
        if status != 200:
            raise RuntimeError(f"{self.name}: GET {path}: {status} {r}")
        return r

    def good(self, method, path, body=None, limit=300):
        if error := self.api.done(method, path, body, limit):
            raise RuntimeError(f"{self.name}: {method} {path}: {error}")

    def as_me(self, *cmd, ok=True):
        return sh(*self.enter, *AS_ME, "--clear-groups", *cmd, ok=ok)

    def tool(self, *cmd, ok=True):
        """The program that works on a repository without Oxhive."""
        return self.as_me(f"{A.bin}/oxhive-backup", "--repo", self.repo, *cmd, ok=ok).strip()

    def backups(self, of=None):
        """Of one, or all, from new to old."""
        v = self.get("/backups")
        if v.get("error") or v.get("unreadable"):
            raise RuntimeError(f"{self.name} cannot read the backups: {v.get('error') or v['unreadable']}")
        return [b for b in v["items"] if of in (None, b["vm"])]

    # A machine without a system: what counts is its disk.
    def machine(self, id):
        self.good("POST", "/vms", {"id": id, "settings": {"name": f"machine-{id}", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})

    def disk(self, id):
        return f"{self.data}/vms/{id}/disk-0.qcow2"

    def change(self, id, at, mib=12):
        piece = f"{W}/piece-{self.name}"
        with open(piece, "wb") as f:
            f.write(os.urandom(mib << 20))
        os.chmod(piece, 0o644)
        sh(*AS_ME, "--clear-groups", "qemu-io", "-f", "qcow2", "-c", f"write -s {piece} {at}M {mib}M", self.disk(id))

    def container(self, name):
        self.good("POST", "/containers/images", {"reference": "alpine:3.21"})
        image = next(i["digest"] for i in self.get("/containers/images") if "alpine" in i["name"])
        order = "[ -f /mark ] || head -c 9000000 /dev/urandom >/mark; sync; echo mark=$(sha256sum </mark | cut -c1-64); while :; do head -c 3000000 /dev/urandom >/more; sleep 1; done"
        self.good("POST", "/containers", {"image": image, "settings": {"name": name, "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": [], "command": ["/bin/sh", "-c", order]}})
        id = self.box(name)["id"]
        self.good("POST", f"/containers/{id}/power/start")
        return id, self.mark(id)

    def box(self, name):
        return next(c for c in self.get("/containers")["data"] if c["settings"]["name"] == name)

    def mark(self, id):
        def seen():
            text = base64.b64decode(self.get(f"/containers/{id}/logs")["data"]).decode(errors="replace")
            return re.search(r"mark=(\w{64})", text)
        return until("the container says what it has", seen)[1]

    def hold(self, how, seconds):
        """Has the lock of the repository, as another program would. Ends by itself."""
        code = f"import fcntl,time\nf=open({self.repo + '/lock'!r},'r+')\nfcntl.flock(f,fcntl.{how})\nprint('held',flush=True)\ntime.sleep({seconds})"
        p = subprocess.Popen([*self.enter, *AS_ME, "--clear-groups", sys.executable, "-c", code], stdout=subprocess.PIPE, text=True)
        R.undo.append(p.kill)
        if p.stdout.readline().strip() != "held":
            raise RuntimeError(f"{self.name} cannot have the lock with {how}")
        return p

    def uses(self):
        """The program has the repository in use, and does nothing: it waits for the one that it copies to. Returns how to let it go on."""
        to = folder(f"{W}/copy-{self.name}")
        self.as_me(f"{A.bin}/oxhive-backup", "--repo", to, "init", "--unencrypted")
        self.as_me(f"{A.bin}/oxhive-backup", "--repo", to, "clean")
        code = f"import fcntl,time\nf=open({to + '/lock'!r},'r+')\nfcntl.flock(f,fcntl.LOCK_EX)\nprint('held',flush=True)\ntime.sleep(600)"
        other = subprocess.Popen([*AS_ME, "--clear-groups", sys.executable, "-c", code], stdout=subprocess.PIPE, text=True)
        R.undo.append(other.kill)
        if other.stdout.readline().strip() != "held":
            raise RuntimeError("the lock of the copy cannot be had")
        p = subprocess.Popen([*self.enter, *AS_ME, "--clear-groups", f"{A.bin}/oxhive-backup", "--repo", self.repo, "sync", "--to", to, "--newest", "1"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        R.undo.append(p.kill)
        until("the program uses the repository", lambda: any(n.startswith("use-") for n in self.as_me("ls", f"{self.repo}/locks").split()))
        time.sleep(1)
        if p.poll() is not None:
            raise RuntimeError(f"the program does not wait: {p.stdout.read()}")

        def go_on():
            other.kill()
            other.wait()
            said = p.communicate(timeout=120)[0]
            return p.returncode == 0 and "copied" in said, said
        return go_on


# ---- What is tried ----

IN_USE = "in use"


def alone(a, b):
    """Make the repository, back up, check, and restore in the other node."""
    a.machine(100)
    a.change(100, 0, 40)
    error = a.api.done("POST", "/vms/100/backups", limit=300)
    if A.before:
        check("Bad file descriptor" in error, "without the correction there is no backup:", error)
        return False
    if not check(error == "", "a backs up a machine in a repository that did not exist", error):
        return False
    box, mark = a.container("shop") if A.containers else (None, None)
    if box:
        a.good("POST", f"/containers/{box}/backups")
    kept = b.backups()
    check([x["vm"] for x in reversed(kept)] == [100, box][: 1 + A.containers] and all((x["verified"] or {}).get("damaged") == 0 for x in kept), "b sees them, read again and whole", kept)
    of = {x["vm"]: x["id"] for x in kept}
    for x in of.values():
        b.good("POST", f"/backups/{x}/verify")
    b.good("POST", f"/backups/{of[100]}/restore", {"id": 150})
    same = sh("qemu-img", "compare", a.disk(100), b.disk(150), ok=False)
    check("identical" in same, "the machine that b restores has the disk of the one of a:", same.strip())
    if not box:
        return True
    b.good("POST", f"/backups/{of[box]}/restore", {})
    there = b.box("shop")["id"]
    b.good("POST", f"/containers/{there}/power/start")
    check(b.mark(there) == mark, "and so does the container")
    b.good("POST", f"/containers/{there}/power/stop")
    return True


def locks(a, b, server_again):
    """What one has, the other sees."""
    held = a.hold("LOCK_SH", 600)
    said = b.tool("clean", ok=False)
    check(IN_USE in said, "b does not clean while a uses it:", said)
    b.good("POST", "/vms/150/backups")
    check(True, "and b can back up at the same time")
    go_on = None
    if server_again and A.kind == "smb":
        # Such a server gives no lock back to who does nothing with the file, so this is about the program, which also leaves a file.
        held.kill()
        held.wait()
        go_on = a.uses()
    if server_again:
        server_again()
        # The client asks for its locks again while the server is in its time of grace.
        time.sleep(20)
        said = b.tool("clean", ok=False)
        check(IN_USE in said, "after the server starts again a still has its lock:", said)
    if go_on:
        good, said = go_on()
        check(good, "and then a goes on with what it was doing:", said)
    held.kill()
    held.wait()
    held = b.hold("LOCK_EX", 600)
    out = []
    a.change(100, 60)
    t = threading.Thread(target=lambda: out.append(a.api.done("POST", "/vms/100/backups", limit=300)))
    t.start()
    time.sleep(6)
    check(not out, "a waits while b cleans", out)
    held.kill()
    held.wait()
    t.join()
    check(out == [""], "and then makes its backup", out)


def inherited(a, share):
    """A folder that was begun by the program that is published, and one of another installation."""
    was, now = f"{a.drive}/older", f"{share}/older"
    run = lambda n, program, repo, *cmd: n.as_me(program, "--repo", repo, *cmd, ok=False).strip()
    # Cleaning is what made its lock file, also where nothing else could be done.
    run(a, A.older, was, "init", "--unencrypted")
    said = run(a, A.older, was, "clean")
    check("freed" in said and os.path.exists(f"{now}/lock"), "the published program begins a repository, and makes its lock file", said)
    sync = lambda: run(a, f"{A.bin}/oxhive-backup", a.repo, "sync", "--to", was, "--newest", "1")
    said = sync()
    check(re.search(r"[1-9]\d* copied", said), "with that same lock file this one can use it:", said)

    # As the service leaves them: nobody else may even read.
    def give(owner, files, folders):
        for d, _, fs in os.walk(now):
            os.chown(d, owner, owner)
            os.chmod(d, folders)
            for f in fs:
                os.chown(f"{d}/{f}", owner, owner)
                os.chmod(f"{d}/{f}", files)
        # What the client knew of them.
        time.sleep(5)

    for what, modes in (("that this one may read", (0o644, 0o755)), ("closed", (0o600, 0o700))):
        give(4321, *modes)
        said = sync()
        # Whose it is cannot always be known: with SMB a node sees them all as its own, and one that is closed may be remembered as it was.
        whose = "belongs to user number 4321" in said and said.endswith(f"chown -R {ME.pw_uid} {was}")
        whole = f"{was}, that folder and what is in it have to belong to user number {ME.pw_uid}," in said
        good = "still uses this folder, choose another one" in said and (whose or whole and (A.kind == "smb" or "closed" in what))
        check(good, f"with a folder of another user, {what}, it says what to do:", said)
    give(ME.pw_uid, 0o600, 0o700)
    said = sync()
    check("already there" in said and "damaged" not in said, "and after doing it, it can be used:", said)


def together(a, b, box, server_again):
    """Both at once, while old ones are deleted and somebody cleans."""
    wrong, stop, cleaned = [], threading.Event(), {"yes": 0, "in use": 0}

    def work(n, id, kind):
        try:
            for i in range(6):
                if kind == "vms":
                    n.change(id, 100 + i * 20)
                n.good("POST", f"/{kind}/{id}/backups")
                for old in n.backups(id)[2:]:
                    n.good("DELETE", f"/backups/{old['id']}")
        except Exception as e:
            wrong.append(f"{n.name}, {kind}: {e}")

    def clean():
        while not stop.is_set():
            said = b.tool("clean", ok=False)
            if IN_USE in said:
                cleaned["in use"] += 1
            elif "freed" in said:
                cleaned["yes"] += 1
            else:
                wrong.append(f"cleaning: {said}")
            time.sleep(0.5)

    all = [threading.Thread(target=work, args=x) for x in ((a, 100, "vms"), (b, 150, "vms"), (a, box, "containers")) if x[1]]
    sweeper = threading.Thread(target=clean)
    for t in (*all, sweeper):
        t.start()
    if server_again:
        time.sleep(4)
        check(any(t.is_alive() for t in all), "somebody backs up when the server starts again")
        server_again()
    for t in all:
        t.join()
    stop.set()
    sweeper.join()
    check(not wrong, "both back up, delete and clean at once", wrong)
    say("cleaned:", cleaned)
    left = [x["id"] for x in a.backups()]
    check(left and left == [x["id"] for x in b.backups()], f"both see the same {len(left)} backups")
    for n in (a, b):
        bad = [said for x in left if "FAILED" in (said := verify(n, x))]
        check(not bad, f"{n.name} reads all of them again, and they are whole", bad)
    for n, other, id, new in ((a, b, 100, 160), (b, a, 150, 160)):
        other.good("POST", f"/backups/{n.backups(id)[0]['id']}/restore", {"id": new})
        same = sh("qemu-img", "compare", n.disk(id), other.disk(new), ok=False)
        check("identical" in same, f"the last one of {n.name} is its disk of now:", same.strip())
    said = a.tool("clean", ok=False)
    check("freed" in said, "and at the end it can be cleaned", said)
    odd = a.as_me("find", a.repo, "-path", f"{a.repo}/tmp/*", "-o", "-name", ".nfs*").split()
    check(not odd, "nothing is left halfway", odd)


def verify(n, id):
    r = subprocess.run([*n.enter, *AS_ME, "--clear-groups", f"{A.bin}/oxhive-backup", "--repo", n.repo, "verify", id], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    return f"FAILED {id}: {r.stdout}" if r.returncode else r.stdout


def main():
    network()
    what, server_again = smb_server() if A.kind == "smb" else nfs_server()
    # With NFS 3 the client and the server would be the same service of locks here, so it does not start again.
    if A.kind == "nfs3":
        server_again = None
    a, b = Node(0, A.kind, what), Node(1, A.kind, what)
    say("two nodes")
    if not alone(a, b):
        return
    say("alone")
    locks(a, b, server_again)
    say("locks")
    if A.older:
        inherited(a, f"{W}/smb" if A.kind == "smb" else what)
        say("inherited")
    else:
        say("NOT TRIED, without --older: folders of an older program and of another user")
    together(a, b, A.containers and a.box("shop")["id"], server_again)
    say("together")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--bin", required=True)
    p.add_argument("--older", type=os.path.abspath, help="the oxhive-backup that is published, to go on with what it left")
    p.add_argument("--before", action="store_true")
    p.add_argument("--without-containers", action="store_false", dest="containers", help="for a computer that has no runc. It says that they were not tried")
    p.add_argument("kind", choices=["nfs4", "nfs3", "smb"])
    A = p.parse_args()
    A.bin, R.A = os.path.abspath(A.bin), A
    if os.geteuid() or os.environ.get("CI") != "true":
        sys.exit("it changes the servers of this computer: only as root, and with CI=true, in one that is thrown away afterwards")
    if not A.containers:
        print("NOT TRIED: containers")
    os.chmod(W, 0o755)
    # The home of whoever builds them may be closed to others, and downloads run as a user without privileges.
    os.makedirs(f"{W}/bin")
    for p in ("oxhive-vm", "oxhive-backup", "oxhive-box", "oxhive-shares"):
        if A.containers or p != "oxhive-box":
            os.chmod(shutil.copy(f"{A.bin}/{p}", f"{W}/bin/{p}"), 0o755)
    os.chmod(f"{W}/bin", 0o755)
    A.bin = f"{W}/bin"
    os.environ["PATH"] += ":/usr/sbin:/sbin"
    try:
        main()
    except Exception as e:
        traceback.print_exc()
        check(False, "was cut short:", e)
    if R.failed:
        for l in dict.fromkeys(R.logs):
            print(f"--- {l}\n" + open(l, errors="replace").read()[-3000:])
        print(sh("sh", "-c", "dmesg | tail -40", ok=False))
    for f in reversed(R.undo):
        try:
            f()
        except Exception as e:
            print("cleaning:", e)
    if any(W in l for l in open("/proc/self/mountinfo")):
        print("something is still mounted under", W)
    else:
        shutil.rmtree(W, ignore_errors=True)
    print("FAILED:" if R.failed else "All well", len(R.failed) or "")
    sys.exit(bool(R.failed))
