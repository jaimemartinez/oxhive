#!/usr/bin/env python3
"""A storage server that is restored from a copy of its own, in the same address, with two Oxhive that have it connected.

    CI=true python3 packaging/trial/server-restored.py target/debug/oxhive-vm nfs|smb files|image

It stops, what it had is changed for a copy, and it starts. `files`: each file was copied, so all are other ones for the kernel. `image`: the whole
drive was, so they have the same numbers. Afterwards both have to use the location again without anybody doing anything, and hold their locks in the new one: a third
mount tries to take them. The machine has to start with its disk.

Only for a computer that is thrown away afterwards: it needs the servers of NFS and SMB and writes their configuration. All is in the same computer,
so it says nothing of two kernels."""
import fcntl, glob, os, shutil, subprocess, sys, time
from failing import ROOT, case, check, end, run, say, sudo, until
from server import Oxhive

BIN, KIND, WAY = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3]
USER, PORTS = run("id", "-un"), [18390, 18391]
DRIVE, SERVICE = f"{ROOT}/drive", {"nfs": "nfs-server", "smb": "smbd"}[KIND]
nodes, mounted = [], []


def new_image(path):
    with open(path, "wb") as f:
        f.truncate(512 << 20)
    run("mkfs.ext4", "-q", "-E", f"root_owner={os.getuid()}:{os.getgid()}", path)


def serve():
    """Its configuration, once."""
    os.chmod(ROOT, 0o755)
    os.makedirs(DRIVE)
    new_image(f"{ROOT}/first.img")
    sudo("mount", "-o", "loop", f"{ROOT}/first.img", DRIVE)
    if KIND == "nfs":
        sudo("tee", "/etc/exports", input=f"{DRIVE} 127.0.0.1(rw,sync,no_subtree_check,insecure,fsid=77)\n")
    else:
        sudo("tee", "/etc/samba/smb.conf", input=f"[global]\nserver min protocol = SMB3\ndisable netbios = yes\n[drive]\npath = {DRIVE}\nread only = no\nforce user = {USER}\n")
        sudo("smbpasswd", "-a", "-s", USER, input="trial\ntrial\n")
    sudo("systemctl", "restart", SERVICE)


def mount(name):
    at = f"{ROOT}/{name}"
    os.makedirs(at)
    if KIND == "nfs":
        a = ["-t", "nfs4", f"127.0.0.1:{DRIVE}", at, "-o", "vers=4.2,nosharecache,hard"]
    else:
        a = ["-t", "cifs", "//127.0.0.1/drive", at, "-o", f"username={USER},password=trial,uid={os.getuid()},gid={os.getgid()},vers=3.1.1,nosharesock,cache=none"]
    until(f"{name} is mounted", lambda: subprocess.run(["sudo", "-n", "mount", *a], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0, 120)
    mounted.append(at)
    return at


def restore():
    """Its copy is of when nobody wrote."""
    sudo("systemctl", "stop", SERVICE)
    if KIND == "nfs":
        sudo("exportfs", "-ua")
    sudo("umount", DRIVE)
    if WAY == "image":
        shutil.copyfile(f"{ROOT}/first.img", f"{ROOT}/second.img")
    else:
        new_image(f"{ROOT}/second.img")
        old = f"{ROOT}/old"
        os.makedirs(old)
        sudo("mount", "-o", "loop,ro", f"{ROOT}/first.img", old)
    sudo("mount", "-o", "loop", f"{ROOT}/second.img", DRIVE)
    if WAY == "files":
        # In another order than they were made in, so that no number is the same by chance.
        for f in ("oxhive-location.json", "oxhive-machines", "oxhive-disks"):
            if os.path.exists(f"{old}/{f}"):
                sudo("cp", "-a", f"{old}/{f}", DRIVE)
        sudo("umount", old)
    say("the server is off, and has its copy")
    time.sleep(20)
    sudo("systemctl", "start", SERVICE)


def is_held(at, server):
    with open(f"{at}/oxhive-disks/{server}/lock", "r+") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return False
        except OSError as e:
            say(f"the lock of {server} cannot be taken: {e}")
            return True


def of(o):
    return next((l for l in o.do("GET", "/storage") if l["name"] == "store"), {})


def is_well(o):
    l = of(o)
    return l.get("ready") and not l["problem"] and not l["no_locks"] and "lock" not in str(l["warnings"])


def pair():
    prints = [o.do("GET", "/nodes")["fingerprint"] for o in nodes]
    for o, port in zip(nodes, PORTS):
        o.do("PUT", "/nodes/listen", {"port": port})
    for n, o in enumerate(nodes):
        o.do("POST", "/nodes", {"name": f"node{1 - n}", "fingerprint": prints[1 - n], "address": f"127.0.0.1:{PORTS[1 - n]}"})


def before():
    for n, o in enumerate(nodes):
        o.do("POST", "/storage", {"name": "store", "path": mount(f"node-{n}")})
    probe = mount("probe")
    servers = sorted(os.listdir(f"{probe}/oxhive-disks"))
    check("both have their folder there", len(servers) == 2, servers)
    check("both locks are held in the server", all([is_held(probe, s) for s in servers]))
    nodes[0].do("POST", "/vms", {"id": 100, "settings": {"name": "machine", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1, "location": "store"}]})
    check("the machine has its disk there", glob.glob(f"{probe}/oxhive-disks/*/*/*.qcow2") or glob.glob(f"{probe}/oxhive-disks/*/*.qcow2"), run("find", probe))
    run("sync")
    return servers


def after(servers):
    restore()
    for n, o in enumerate(nodes):
        try:
            took = until(f"node {n} has it again", lambda: is_well(o), 300)
            check(f"node {n} has it again by itself, after {took:.0f} s", True)
        except SystemExit:
            check(f"node {n} has it again by itself", False, of(o))
    probe = mount("probe-after")
    for s in servers:
        # Each one looks at its storage every minute.
        try:
            took = until("the lock is held", lambda: is_held(probe, s), 150)
            check(f"the lock of {s} is held in the new one, after {took:.0f} s", True)
        except SystemExit:
            check(f"the lock of {s} is held in the new one", False)
    time.sleep(70)
    for n, o in enumerate(nodes):
        check(f"node {n} goes on well", is_well(o), of(o))
    nodes[0].do("POST", "/vms/100/power/start")
    check("the machine starts with its disk", nodes[0].vm(100)["status"] == "running", nodes[0].vm(100))
    nodes[0].do("POST", "/vms/100/power/stop")


try:
    serve()
    for n in range(2):
        nodes.append(Oxhive(BIN, 18380 + n, data=f"{ROOT}/data-{n}", backups=f"{ROOT}/backups-{n}"))
    pair()
    servers = []
    case(lambda: servers.extend(before()))
    if servers:
        case(lambda: after(servers))
except SystemExit as e:
    check("the trial, to the end", False, e)
finally:
    for o in nodes:
        o.p.terminate()
        try:
            o.p.wait(60)
        except subprocess.TimeoutExpired:
            o.p.kill()
    with open(f"{ROOT}/oxhive.log", "a+") as f:
        f.seek(0)
        print("==== oxhive.log\n" + f.read()[-5000:])
    for at in mounted:
        subprocess.run(["sudo", "-n", "umount", "-l", at])
    say("over")
    end()
