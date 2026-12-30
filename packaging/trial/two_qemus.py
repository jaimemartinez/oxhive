#!/usr/bin/env python3
"""The QEMU of our image beside that of Debian: what one does, the other goes on with.

    sudo packaging/trial/two_qemus.py --deb FILE --image IMAGE --qemu ARCHIVE [--only PARTS] [--rehearse]

ARCHIVE is a .tar of what packaging/qemu/server/build.sh leaves. Two nodes with Debian 13 and a server of files, each a virtual machine
(servers.py). `a` begins with the QEMU of Debian 13 and `b` with ours. The machine has a real Linux that sends a packet every 5 ms, writes files all the
time, and has 256 MiB of numbered pieces of memory that it looks at before writing them again (beat.py).

goes      it goes from one to the other and back while it runs, with its disk in a network drive: VirtIO, and then a SATA disk and an Intel card
copied    the same with a disk of the node, which is copied
updated   the QEMU of `a` is changed to ours while the machine runs there: it goes on with the one that it had, and then goes to b
sleeps    it is suspended with that of Debian and wakes with ours, and the other way round
kept      a snapshot with memory made with one is returned to with the other, both ways, and a backup made with one is restored with the other
"""
import os, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from servers import Servers, Trial, check, pace, patience, say, until
import moves
from moves import Heard, VM, bridge, do, fingerprint, has

NAMES = ("qemu-system-x86", "qemu-system-common", "qemu-utils")
RESTORED = 220


def version(s):
    return s.sh("qemu-system-x86_64 --version | head -1")


def ours(s):
    s.sh("cd /root/qemu && sha256sum --check --strict --quiet SHA256SUMS && DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends ./*.deb", 600)
    check("+oxhive" in version(s), f"{s.name} has ours:", version(s))


def of_debian(s):
    s.sh("DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends --allow-downgrades " + " ".join(f"{n}/trixie" for n in NAMES), 600)
    check("+oxhive" not in version(s), f"{s.name} has that of Debian:", version(s))


def running_with(s, id):
    """The program of its process, which may be one that is no longer in the disk."""
    return s.sh(f"pid=$(pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)' | head -1); /proc/$pid/exe --version | head -1")


def turns(heard, seconds=60):
    """That it has gone through all of its memory since now, twice, so that what was looked at was there before."""
    first = until("it says how its memory is", lambda: heard.starts, patience(120))
    until("it goes through all of its memory", lambda: heard.starts and heard.starts >= first + 2, patience(seconds))


def same(heard, boots, *what):
    check(heard.alive(3), *what, "and it is heard")
    check(len(heard.boots) == boots, "it is the same one, and did not start again")
    turns(heard)
    heard.clean("its memory and its disk are right, and nothing went back")


def go(heard, here, there):
    boots, began = len(heard.boots), time.monotonic()
    v = here.must("POST", f"/vms/{VM}/migrate/check", {"node": fingerprint(there)}, 120)
    check(not v["reasons"], f"it can go from {here.name} to {there.name}", *v["reasons"])
    for _ in range(4):
        status, t = here.task("POST", f"/vms/{VM}/migrate", {"node": fingerprint(there)}, 900)
        if status != 202 or t["state"] == "ok" or "would be stopped for" not in str(t.get("message")):
            break
        say("   this computer is slow now, and it is tried again:", t["message"])
        time.sleep(30)
    good = status == 202 and t["state"] == "ok" and has(there) and not has(here)
    check(good, f"it goes from {here.name} to {there.name} in {time.monotonic() - began:.0f} s", "" if good else t)
    if not good:
        raise RuntimeError("it did not go")
    same(heard, boots, f"the longest silence, {heard.silence(began):.0f} ms,")


def machine(s, node, heard, location="nas", bus="virtio", card=None):
    """The same number each time: only one of them is heard."""
    heard.another()
    net = {"mode": "bridge", "bridge": moves.BRIDGE, **({"model": card} if card else {})}
    settings = {"name": "moved", "cores": 2, "memory_mib": 1024, "firmware": "uefi", "networks": [net]}
    do(node, "POST", "/vms", {"id": VM, "settings": settings, "disks": [{"size_gib": 4, "bus": bus, **({"location": location} if location else {})}]})
    node.put(s.guest, "/var/tmp/guest.qcow2")
    node.sh("qemu-img convert -O qcow2 /var/tmp/guest.qcow2 /var/tmp/full.qcow2 && qemu-img resize -q /var/tmp/full.qcow2 4G && chmod 644 /var/tmp/full.qcow2", limit=600)
    node.sh(f"cd / && runuser -u oxhive -- sh -c 'cat /var/tmp/full.qcow2 >{moves.file_of(node)}' && sync && rm /var/tmp/*.qcow2", limit=600)
    started = len(heard.boots)
    do(node, "POST", f"/vms/{VM}/power/start")
    until("the machine is heard", lambda: heard.alive() and len(heard.boots) > started, patience(600))
    turns(heard, 300)
    heard.wrong.clear()


def gone(*nodes):
    for x in nodes:
        if has(x):
            do(x, "POST", f"/vms/{VM}/power/stop")
            do(x, "DELETE", f"/vms/{VM}")


def goes(s, a, b, heard):
    for what in ({}, {"bus": "sata", "card": "e1000e"}):
        say("  with", what or "VirtIO")
        machine(s, a, heard, **what)
        for _ in range(pace(5, 1)):
            go(heard, a, b)
            go(heard, b, a)
        gone(a)
    # And one that was born in ours.
    machine(s, b, heard)
    go(heard, b, a)
    go(heard, a, b)
    gone(b)


def copied(s, a, b, heard):
    machine(s, a, heard, location=None)
    for _ in range(pace(3, 1)):
        go(heard, a, b)
        go(heard, b, a)
    gone(a)


def updated(s, a, b, heard):
    machine(s, a, heard)
    before = running_with(a, VM)
    ours(a)
    check(running_with(a, VM) == before and "+oxhive" not in before, "the machine goes on with the one that it had:", before)
    same(heard, len(heard.boots), "after the change")
    go(heard, a, b)
    go(heard, b, a)
    check("+oxhive" in running_with(a, VM), "back in a, it has ours:", running_with(a, VM))
    gone(a)
    of_debian(a)


def sleeps(s, a, b, heard):
    machine(s, a, heard)
    for change in (ours, of_debian):
        boots = len(heard.boots)
        do(a, "POST", f"/vms/{VM}/power/suspend")
        time.sleep(3)
        check(not heard.alive(2), "it sleeps, and is not heard")
        change(a)
        v = a.must("GET", f"/vms/{VM}/memory")
        check(not v["reasons"], "it can go on with the other one", *v["reasons"])
        do(a, "POST", f"/vms/{VM}/power/start")
        until("it is heard again", heard.alive, patience(120))
        same(heard, boots, "it wakes")
    gone(a)


def kept(s, a, b, heard):
    machine(s, a, heard)
    for name, change in (("debian", ours), ("ours", of_debian)):
        do(a, "POST", f"/vms/{VM}/snapshots", {"name": name, "memory": True})
        do(a, "POST", f"/vms/{VM}/backups", {})
        copy = max(a.must("GET", "/backups")["items"], key=lambda b: b["created"])["id"]
        safe, boot = heard.kept, heard.boots[-1]
        a.sh("sync")
        do(a, "POST", f"/vms/{VM}/power/stop")
        change(a)
        # It goes back on purpose: its numbers do so too, and what is looked at is that its memory is the one of then.
        heard.boots.clear()
        heard.another()
        do(a, "POST", f"/vms/{VM}/snapshots/{name}/rollback", {"memory": True})
        until("it is heard again", heard.alive, patience(180))
        check(heard.boots == [boot], f"the snapshot with memory {name}: it goes on from that moment, without starting", heard.boots, boot)
        heard.wrong.clear()
        same(heard, 1, "and there")
        do(a, "POST", f"/vms/{VM}/power/stop")
        # The restored one has the same system and address, so only one of them is on.
        heard.boots.clear()
        heard.another()
        do(a, "POST", f"/backups/{copy}/restore", {"id": RESTORED})
        do(a, "POST", f"/vms/{RESTORED}/power/start")
        until("the restored one is heard", heard.alive, patience(600))
        time.sleep(5)
        check(heard.boots != [boot] and heard.kept > 0, "the backup restored starts, with what had been safe on its disk:", heard.kept, "of", safe)
        heard.clean("and it is right")
        a.sh(f"cd / && for d in /var/lib/oxhive-shares/at/nas/oxhive-disks/*.qcow2 /var/lib/oxhive/vms/{RESTORED}/*.qcow2; do [ ! -e $d ] || qemu-img check -U -q $d || echo wrong $d; done")
        do(a, "POST", f"/vms/{RESTORED}/power/stop")
        do(a, "DELETE", f"/vms/{RESTORED}")
        heard.boots.clear()
        heard.another()
        do(a, "POST", f"/vms/{VM}/power/start")
        until("the machine is heard", heard.alive, patience(600))
        turns(heard, 300)
        heard.wrong.clear()
    gone(a)


T = Trial(__doc__, [goes, copied, updated, sleeps, kept], minutes=60, must={"qemu": "a .tar of what packaging/qemu/server/build.sh leaves"})
with T, Servers(["a", "b", "nas"], image=T.image, work=T.work, memory={"nas": 1024, None: 4096}) as S:
    a, b = S["a"], S["b"]
    for x in (a, b):
        bridge(x)
    S.install(T.deb, on=[a, b])
    for x in (a, b):
        x.packages("nftables")
        x.sh("systemctl enable --now oxhive-net.service", 60)
        if not x.kvm:
            raise SystemExit(f"{x.name} has no KVM, and there is nothing to try without it")
        x.put(T.options.qemu, "/root/qemu.tar")
        x.sh("mkdir /root/qemu && tar -xf /root/qemu.tar -C /root/qemu --strip-components=1")
        say(x.name, version(x))
    ours(b)
    S.nfs(S["nas"], on=[a, b], name="nas")
    S.cluster(a, b)
    S.pair(a, b)
    S.guest = moves.image(T.image, S.work, "busy memory")
    T.run(S, a, b, Heard())
T.end()
