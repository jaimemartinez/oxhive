#!/usr/bin/env python3
"""Linux for ARM with a native kernel, made by Oxhive itself as from its page (src/arm_linux.rs), and what is done with any machine.

    python3 linux.py OXHIVE_VM SYSTEM PROGRAMS [compiler] [faster]     debian-13, ubuntu-24.04     arm64, armhf

It needs KVM, a way to the Internet, qemu-system-x86 and qemu-utils. Two nodes run on this computer: the machine is made on one, has
its snapshots, copies and backups there, and moves to the other while it runs. With `faster`, the package oxhive-qemu-arm is
installed and the machine has to translate with what it brings."""
import os, sys, time
import product
from product import Node, Text, say, until

PASSWORD = "only-for-this-trial"
MACHINE = {"arm64": "aarch64", "armhf": "armv7l"}


def enter(n, id, limit=600):
    t = Text(n, id)
    t.expect(rb"login: ", limit)
    t.send("ana")
    t.expect(rb"Password: ", 60)
    t.send(PASSWORD)
    t.expect(rb"\$ $", 120)
    t.send("sudo -n env PS1='# ' bash --norc --noprofile")
    t.expect(rb"# $", 60)
    t.send("stty cols 1000; bind 'set enable-bracketed-paste off'")
    t.expect(rb"# $", 60)
    return t


def made(n, system, programs, compiler):
    began = time.time()
    n.must("POST", "/arm/linux", {"id": 100, "name": "arm", "system": system, "programs": programs, "compiler": compiler, "cores": 2, "memory_mib": 3072, "disk_gib": 20,
                                  "start": True, "guest": {"hostname": "arm", "user": "ana", "password": PASSWORD}})
    say(f"its image is here, and it starts, after {time.time() - began:.0f} s")
    t = Text(n, 100)
    said = t.expect(rb"this is Linux for ARM|could not be made", 2400)
    assert "could not be made" not in said, "it could not be made: " + said[-5000:]
    say(f"its system is for ARM {time.time() - began:.0f} s after asking for it")
    t.send("")
    return enter(n, 100)


def stop(n, id):
    n.must("POST", f"/vms/{id}/power/shutdown")
    n.off(id)


def main():
    system, programs, more = sys.argv[2], sys.argv[3], sys.argv[4:]
    name = MACHINE[programs]
    a, b = Node("one"), Node("two")
    for n, o in ((a, b), (b, a)):
        n.must("POST", "/nodes", {"name": o.name, "fingerprint": o.get("/nodes")["fingerprint"], "address": f"127.0.0.1:{o.peers}"})
    assert system in a.get("/node")["arm"]["fast"]
    a.refuses("10 GiB", "POST", "/arm/linux", {"name": "x", "system": system, "programs": programs, "cores": 1, "memory_mib": 2048, "disk_gib": 4, "guest": {"hostname": "x", "user": "ana", "password": PASSWORD}})
    t = made(a, system, programs, "compiler" in more)
    vm = a.get("/vms/100")
    assert vm["confinement"]["level"] == "full" and not vm["confinement"]["missing"], vm["confinement"]
    t.run("cloud-init status --wait", 1500)
    assert t.run("uname -m") == name
    say(t.run("systemctl is-system-running --wait; systemctl --failed --no-legend; systemd-analyze | head -1"))
    say("what translates: " + t.run("mount -t binfmt_misc x /proc/sys/fs/binfmt_misc 2>/dev/null; grep -h interpreter /proc/sys/fs/binfmt_misc/ox* | tr '\\n' ' '; cat /usr/lib/oxhive-arm/made-from 2>/dev/null || true"))
    if "faster" in more:
        assert "/usr/lib/oxhive-arm/qemu-" in t.run("grep -h interpreter /proc/sys/fs/binfmt_misc/ox*"), "it does not use what the package brings"
    if "compiler" in more:
        assert t.run("oxhive-arm-compiler status").startswith("on: ")
        t.run("printf '#include <stdio.h>\\nint main(void) { return puts(\"made here\") < 0; }\\n' >/root/a.c; gcc -O2 /root/a.c -o /root/a")
        assert "made here" in t.run("/root/a") and "ARM" in t.run("file /root/a")
        say("its compiler makes programs for ARM")
    until("its agent answers", lambda: (a.get("/vms/100").get("agent") or {}).get("state") == "up", 120)
    say("the agent of the machine answers")

    t.run("echo before >/root/mark; sync")
    a.must("POST", "/vms/100/backups")
    backup = a.get("/backups")["items"][0]["id"]
    t.run("echo after >/root/mark; sync")
    say("backed up while it runs")
    stop(a, 100)
    a.must("POST", "/vms/100/snapshots", {"name": "one"})

    def mark(n, id, wanted):
        n.must("POST", f"/vms/{id}/power/start")
        began = time.time()
        t = enter(n, id)
        assert t.run("cat /root/mark; uname -m").split() == [wanted, name]
        say(f"machine {id} asked who is there and had {wanted!r}, {time.time() - began:.0f} s after starting")
        return t

    mark(a, 100, "after").run("echo later >/root/mark; sync")
    stop(a, 100)
    a.must("POST", "/vms/100/snapshots/one/rollback")
    mark(a, 100, "after")
    say("a snapshot is taken and brought back")
    stop(a, 100)
    a.must("POST", "/vms/100/clone", {"name": "copy", "id": 101})
    mark(a, 101, "after")
    stop(a, 101)
    a.must("POST", f"/backups/{backup}/restore", {"id": 102})
    mark(a, 102, "before")
    stop(a, 102)
    say("a copy and a restored backup start")

    a.must("DELETE", "/vms/100/snapshots/one")
    t = mark(a, 100, "after")
    # The notes of a backup made while it runs stay behind, and do not hold it.
    a.must("POST", "/vms/100/backups")
    t.run("echo alive >/dev/shm/mark; (while :; do date +%s >>/dev/shm/beats; sleep 1; done) & true")
    to = b.get("/nodes")["fingerprint"]
    code, check, _ = a.raw("POST", "/api/vms/100/migrate/check", {"node": to})
    check = product.json.loads(check)
    assert code == 200 and check["live"] and not check["reasons"], check
    began = time.time()
    a.must("POST", "/vms/100/migrate", {"node": to})
    until("it runs on the other node", lambda: b.get("/vms/100")["status"] == "running", 120)
    t = Text(b, 100)
    t.send("")
    t.expect(rb"# $", 60)
    assert t.run("cat /dev/shm/mark") == "alive", "it is not the same one"
    beats = [int(x) for x in t.run("cat /dev/shm/beats").split()]
    say(f"moved while it runs in {time.time() - began:.0f} s, and between two of its seconds there were at most {max(y - x for x, y in zip(beats, beats[1:]))}")
    # A program that begins there. The kernel also writes in this console.
    said = t.run("sh -c 'uname -m'")
    assert said.split()[-1:] == [name], said
    stop(b, 100)
    mark(b, 100, "after")
    say("and it starts there from nothing")


if __name__ == "__main__":
    product.PROGRAM = os.path.abspath(sys.argv[1])
    product.attempt("linux", main)
