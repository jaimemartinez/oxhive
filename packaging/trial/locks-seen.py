#!/usr/bin/env python3
"""Two Oxhive with the same SMB folder, each with its own mount of it. With `nobrl` the locks of one do not reach the server, and the
second one has to be refused; without it, it is let in. The options of the mount are what tells them apart, and Oxhive does not read that one.

    CI=true python3 packaging/trial/locks-seen.py target/debug/oxhive-vm

Only for a computer that is thrown away afterwards: it needs samba, cifs-utils and QEMU, and writes /etc/samba/smb.conf.
Both nodes are of the same computer, so it says nothing of two kernels.
"""
import os, subprocess, sys, time
from failing import ROOT, case, check, end, say, sudo, until
from server import Oxhive

BIN, USER = os.path.abspath(sys.argv[1]), subprocess.run(["id", "-un"], text=True, stdout=subprocess.PIPE).stdout.strip()
PORTS = [18290, 18291]
nodes, mounted = [], []


def mount(name, more):
    at = f"{ROOT}/{name}"
    os.makedirs(at)
    # Without `nosharesock` both would be the same mount for the kernel, which knows its own locks.
    sudo("mount", "-t", "cifs", "//127.0.0.1/drive", at, "-o", f"username={USER},password=trial,uid={os.getuid()},gid={os.getgid()},vers=3.1.1,nosharesock,cache=none{more}")
    mounted.append(at)
    return at


def server():
    os.makedirs(f"{ROOT}/drive")
    conf = f"[global]\nserver min protocol = SMB3\ndisable netbios = yes\nlisten on = 127.0.0.1\n[drive]\npath = {ROOT}/drive\nread only = no\nforce user = {USER}\n"
    os.chmod(ROOT, 0o755)
    sudo("tee", "/etc/samba/smb.conf", input=conf)
    sudo("smbpasswd", "-a", "-s", USER, input="trial\ntrial\n")
    sudo("systemctl", "restart", "smbd")
    until("the server answers", lambda: subprocess.run(["smbclient", "-U", f"{USER}%trial", "//127.0.0.1/drive", "-c", "ls"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0)


def pair():
    prints = [o.do("GET", "/nodes")["fingerprint"] for o in nodes]
    for o, port in zip(nodes, PORTS):
        o.do("PUT", "/nodes/listen", {"port": port})
    for n, o in enumerate(nodes):
        o.do("POST", "/nodes", {"name": f"node{1 - n}", "fingerprint": prints[1 - n], "address": f"127.0.0.1:{PORTS[1 - n]}"})


def add(o, name, path):
    """What it says when it is refused, or nothing."""
    try:
        o.do("POST", "/storage", {"name": name, "path": path})
    except SystemExit as e:
        return str(e)


def of(o, name):
    return next((l for l in o.do("GET", "/storage") if l["name"] == name), None)


def blind():
    a, b = mount("a-blind", ",nobrl"), mount("b-blind", ",nobrl")
    check("the first one adds it", (said := add(nodes[0], "blind", a)) is None, said)
    said = add(nodes[1], "blind", b) or ""
    check("the second one is refused, and it is told why", "does not see the lock that node0 holds" in said, said or "it was added")
    check("it has nothing left of it", of(nodes[1], "blind") is None, of(nodes[1], "blind"))


def seen():
    sudo("sh", "-c", f"rm -rf {ROOT}/drive/*")
    a, b = mount("a-seen", ""), mount("b-seen", "")
    check("the first one adds it", (said := add(nodes[0], "seen", a)) is None, said)
    check("the second one is let in, because it sees the lock of the first", (said := add(nodes[1], "seen", b)) is None, said)
    # It is proved again each minute when somebody new is there.
    time.sleep(75)
    for o in nodes:
        l = of(o, "seen")
        check("neither has anything to say of the locks", l and not l["no_locks"] and "lock" not in str(l["warnings"]), l)


def quiet():
    """The one that cannot be asked."""
    nodes[1].do("DELETE", "/storage/seen")
    nodes[0].stop()
    b = f"{ROOT}/b-seen"
    check("with the first one off it is let in", (said := add(nodes[1], "seen", b)) is None, said)
    l = of(nodes[1], "seen")
    check("and it is said that it is not known", l and "not known whether this node sees the locks" in str(l["warnings"]), l)
    nodes[0].start()
    until("it is known once the first one is back", lambda: "not known" not in str(of(nodes[1], "seen")["warnings"]), 180)
    check("it is known once the first one is back", True)


try:
    server()
    for n in range(2):
        nodes.append(Oxhive(BIN, 18280 + n, data=f"{ROOT}/data-{n}", backups=f"{ROOT}/backups-{n}"))
    pair()
    case(blind)
    case(lambda: nodes[0].do("DELETE", "/storage/blind"))
    case(seen)
    case(quiet)
except SystemExit as e:
    check("the trial, to the end", False, e)
finally:
    for o in nodes:
        o.p.terminate()
        o.p.wait(60)
    if nodes:
        with open(f"{ROOT}/oxhive.log") as f:
            print("==== oxhive.log\n" + f.read()[-4000:])
    for at in mounted:
        subprocess.run(["sudo", "-n", "umount", "-l", at])
    say("over")
    end()
