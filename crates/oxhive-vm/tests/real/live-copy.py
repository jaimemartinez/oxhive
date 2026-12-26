#!/usr/bin/env python3
"""Copies of a real system while it runs, with Oxhive itself.

    python3 live-copy.py OXHIVE_VM IMAGE
    CI=true python3 live-copy.py OXHIVE_VM IMAGE --folders OXHIVE_FOLDERS
    python3 live-copy.py OXHIVE_VM IMAGE --many 20
    python3 live-copy.py OXHIVE_VM IMAGE --database postgresql

IMAGE is a cloud image of Debian or Ubuntu (qcow2) with cloud-init. The machine downloads its guest
agent by itself. Everything goes through the API of `oxhive-vm serve`, with its confinement required.
It makes copies of it while it writes, and looks inside each one: what it has in its disks, its name
and identity, whether anything leaves it before it is another machine, and what happens when their
base ends, the server restarts, and they are separated. It needs the packages qemu-system-x86 and
qemu-utils, and 12 GiB free. It uses KVM if it can. It prints ok or FAIL for each thing.

With --folders the original also sees a folder of the node, as docs/FOLDERS.md says to mount it, and
its copy does not. That needs virtiofsd and sudo, and not to be root. It leaves a user, a configuration
and a program in the node: only for a machine that is thrown away afterwards.

With --many it is another trial: that many copies at once, what they cost, the server restarted while
they become other machines, and all of them separated at once. For 20 it needs 12 GiB of free memory.

With --database the original has PostgreSQL moving money between accounts all the time, and writes down
each movement once the database says that it is saved. It is copied, backed up, started from the backup
as another machine and over itself, with and without the guest agent, and in each one the database is
asked whether every movement written down is there, no money is missing and no index or page is wrong.
"""
import base64, os, pwd, re, shutil, signal, socket, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "arm"))
import product
from product import Node, Text, say, until

COPIES, ORIGINAL, SECRET = 3, 100, os.urandom(9).hex()
bad = 0


def check(good, what):
    global bad
    bad += not good
    say("ok  " if good else "FAIL", what)


def vm(n, id):
    # What it has nothing to say about is not there.
    return {"apart": None, "sharing": None, "copies": None} | n.get(f"/vms/{id}")


class HungUp(Exception):
    pass


class Console(Text):
    def over(self, why="it said goodbye"):
        v = vm(self.node, self.vm)
        did = [f"{t['action']}: {t['state']}" for t in self.node.get("/tasks") if t.get("vm") == self.vm][:3]
        raise HungUp(f"the server closed the text console of machine {self.vm} ({why}), which is {v['status']}, {v['apart']}, after {did}. The last it said: {self.seen[-300:].decode(errors='replace')!r}")

    def read(self):
        try:
            super().read()
        except ConnectionError as e:
            self.over(e)


class Calls:
    """Each system says its name to this computer as soon as its SSH answers and its network goes."""
    def __init__(self):
        self.s, self.at = socket.create_server(("127.0.0.1", 0)), {}
        self.port = self.s.getsockname()[1]
        threading.Thread(target=self.hear, daemon=True).start()

    def hear(self):
        while True:
            c = self.s.accept()[0]
            with c:
                c.settimeout(5)
                try:
                    self.at.setdefault(c.recv(100).decode().strip(), time.time())
                except (OSError, ValueError):
                    pass

    def unit(self, t):
        t.run(f"""printf '%s\\n' '#!/bin/bash' 'until [ "$(exec 3<>/dev/tcp/127.0.0.1/22 && head -c4 <&3)" = SSH- ]; do sleep 0.2; done' 'until (exec 3<>/dev/tcp/10.0.2.2/{self.port} && hostname >&3); do sleep 0.2; done' > /usr/local/bin/here && chmod +x /usr/local/bin/here""")
        t.run("printf '%s\\n' '[Service]' 'ExecStart=/usr/local/bin/here' 'StandardError=null' '[Install]' 'WantedBy=multi-user.target' > /etc/systemd/system/here.service && systemctl enable here.service 2>/dev/null; sync")


def copied(n, calls, name, count, limit=120):
    """Makes them, and says how long until somebody can come in through the network of each one."""
    before = {v["id"] for v in n.get("/vms")}
    began = time.time()
    said = n.must("POST", f"/vms/{ORIGINAL}/copies", {"name": name, "count": count, "start": True})
    made, was = [v["id"] for v in n.get("/vms") if v["id"] not in before], {}
    say(f"{count} made and started in {time.time() - began:.1f} s {said}")
    names = [vm(n, id)["settings"]["name"] for id in made]
    while not all(x in calls.at for x in names) and time.time() < began + 900:
        for id in made:
            v = vm(n, id)
            now = (v["status"], (v["agent"] or {}).get("state"), v["apart"] and [v["apart"][k] for k in ("state", "joined", "connected", "why")])
            if was.get(id) != now:
                was[id] = now
                say(f"  {time.time() - began:5.1f} s, {id}: {now}")
        time.sleep(0.3)
    took = [calls.at.get(x, began + 900) - began for x in names]
    check(len(made) == count and max(took) < limit, f"from the click until SSH answers on the network of each of {count}: {', '.join(f'{t:.0f} s' for t in took)}")
    return made


def last(t):
    """How what it has said ends, once it is quiet. What was said before one arrived comes again."""
    t.s.settimeout(2)
    begun, size = time.time(), -1
    while len(t.seen) != size and time.time() < begun + 60:
        size = len(t.seen)
        t.read()
    return re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", t.seen).decode(errors="replace")[-200:]


def revive(n, id):
    """In a virtual machine KVM may fail to enter a guest, for a reason of the computer below it ("KVM:
    entry failed"). That halts the guest for good, so it is told, and the machine starts again."""
    if vm(n, id)["status"] != "internal-error":
        return False
    log = open(f"{n.dir}/vms/{id}/qemu.log", errors="replace").read()
    if "KVM: entry failed" not in log:
        raise SystemExit(f"FAILED: machine {id} is halted, and not by KVM: {log[-500:]}")
    say(f"  machine {id} was halted by the KVM of this computer ({re.search('KVM: entry failed.*', log)[0]}): it is started again")
    n.must("POST", f"/vms/{id}/power/stop")
    until(f"{id} is off", lambda: vm(n, id)["status"] == "stopped", 60)
    n.must("POST", f"/vms/{id}/power/start")
    return True


def inside(n, id):
    """The system of a machine, with its text console open as root."""
    t, end = Console(n, id), time.time() + 900
    while time.time() < end:
        if revive(n, id):
            t = Console(n, id)
        try:
            if done := enter(t):
                return done
        except HungUp as e:
            say(f"  again: {e}")
            time.sleep(1)
            t = Console(n, id)
    raise SystemExit(f"FAILED: nobody could enter machine {id}, which is {vm(n, id)['status']}: {t.seen[-500:]}")


def enter(t):
    """As root, or nothing if it did not get to it this time."""
    t.seen = b""
    t.send("")
    said = last(t)
    if said.endswith("login: "):
        t.seen = b""
        t.send("ana")
        t.expect(rb"assword: ", 60)
        t.send(SECRET)
        time.sleep(5)
    elif said.endswith("$ "):
        t.seen = b""
        t.send("sudo -S -i; exit")
        time.sleep(3)
        if "assword" in last(t):
            t.send(SECRET)
            time.sleep(3)
    elif said.endswith("# "):
        t.send("stty cols 1000; bind 'set enable-bracketed-paste off'; PS1='# '")
        last(t)
        t.seen = b""
        return t
    else:
        time.sleep(3)


def whole(t):
    """Whether what was written before copying is all there, and no disk gave an error."""
    return t.run("echo 3 > /proc/sys/vm/drop_caches; sha256sum -c --quiet /root/known.sum && ! dmesg | grep -qiE 'I/O error|EXT4-fs error|corrupt' && echo WELL || echo WRONG", 600).endswith("WELL")


def who(t):
    return t.run("cat /etc/hostname"), t.run("cat /etc/machine-id"), t.run("cat /etc/ssh/ssh_host_ed25519_key.pub | cut -d' ' -f2")


def readers():
    found = []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            a = open(f"/proc/{p}/cmdline", "rb").read().split(b"\0")
            if a[0].endswith(b"qemu-nbd") and product.ROOT.encode() in b" ".join(a):
                found.append(int(p))
        except OSError:
            pass
    return found


def apart(n, id, state):
    return until(f"copy {id} is {state}", lambda: (lambda a: a and a["state"] == state and (state != "done" or a["connected"]) and a)(vm(n, id)["apart"]), 900)


def original(memory, mib):
    """The machine that is copied, writing all the time. Its console, and who it is."""
    n = Node("one")
    with open(IMAGE, "rb") as f:
        code, body, _ = n.raw("PUT", "/api/imports/system.qcow2", f)
    assert code < 300, (code, body[:300])
    guest = {"hostname": "original", "user": "ana", "password": SECRET, "ssh_keys": [], "network": {"mode": "dhcp"}, "agent": True}
    n.must("POST", "/imports/system.qcow2", {"id": ORIGINAL, "name": "original", "cores": 2, "memory_mib": memory, "bus": "virtio", "guest": guest})
    n.must("POST", f"/vms/{ORIGINAL}/power/start")
    until("its agent answers", lambda: (vm(n, ORIGINAL)["agent"] or {}).get("state") == "up", 1200)
    o = inside(n, ORIGINAL)
    o.run("cloud-init status --wait >/dev/null; true", 900)
    first = who(o)
    o.run(f"head -c {mib}M /dev/urandom > /root/known && cd /root && sha256sum /root/known > /root/known.sum && sync", 300)
    o.run("(while :; do date +%s.%N >> /root/beats; sync /root/beats; sleep 0.1; done) >/dev/null 2>&1 &")
    calls = Calls()
    calls.unit(o)
    say(f"the original runs, {vm(n, ORIGINAL)['status']}")
    return n, o, first, calls


def pause(o):
    gap = float(o.run("awk 'NR > 1 { d = $1 - last; if (d > most) most = d } { last = $1 } END { printf \"%.2f\", most }' /root/beats"))
    check(gap < 3, f"the longest that the original stopped writing was {gap:.2f} s")


def taken(id):
    """By its disks, in the drive."""
    at = os.path.join(product.ROOT, "one", "vms", str(id))
    return sum(os.stat(os.path.join(at, f)).st_blocks * 512 for f in os.listdir(at) if f.endswith(".qcow2"))


def sudo(script):
    r = subprocess.run(["sudo", "-n", "sh", "-ec", script], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    assert r.returncode == 0, r.stdout[-2000:]


def serve_folder():
    """What the unit of the package does, where there may be no systemd."""
    me = pwd.getpwuid(os.getuid()).pw_name
    sudo(f"""id oxhive-folders >/dev/null 2>&1 || useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin oxhive-folders
        mkdir -p /etc/oxhive /usr/lib/oxhive /run/oxhive-folders /srv/shared
        chown oxhive-folders /srv/shared
        install -m 755 '{FOLDERS}' /usr/lib/oxhive/oxhive-folders
        printf '%s\\n' 'user = "{me}"' '[[folders]]' 'name = "shared"' 'path = "/srv/shared"' 'write = true' > /etc/oxhive/folders.toml
        /usr/lib/oxhive/oxhive-folders check""")
    log = open(os.path.join(product.ROOT, "folders.log"), "w")
    subprocess.Popen(["sudo", "-n", "/usr/lib/oxhive/oxhive-folders", "serve"], stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    until("the folders are served", lambda: os.path.exists("/run/oxhive-folders/vm.sock"), 20)


def folder(n):
    """What docs/FOLDERS.md says of a system that mounts one when it starts, with it and without it."""
    serve_folder()
    o = inside(n, ORIGINAL)
    o.run("echo 'shared /mnt virtiofs nofail 0 0' >> /etc/fstab")
    o.run("""printf '%s\\n' '[Unit]' 'RequiresMountsFor=/mnt' '[Service]' 'Type=oneshot' 'RemainAfterExit=yes' 'ExecStart=/bin/sh -c "hostname >> /mnt/names"' '[Install]' 'WantedBy=multi-user.target' > /etc/systemd/system/needs.service && systemctl enable needs.service 2>/dev/null; sync""")
    n.must("POST", f"/vms/{ORIGINAL}/power/shutdown")
    n.off(ORIGINAL)
    n.must("PUT", f"/vms/{ORIGINAL}/folders", {"folders": [{"name": "shared", "write": True}]})
    n.must("POST", f"/vms/{ORIGINAL}/power/start")
    names = lambda: open("/srv/shared/names").read().split()
    now = started(inside(n, ORIGINAL))
    check(now == ("virtiofs", "active", "active") and names() == ["original"], f"the original mounts its folder by itself, and what needs it starts: {now} {names()}")
    until("its agent answers", lambda: (vm(n, ORIGINAL)["agent"] or {}).get("state") == "up", 120)

    said = n.must("POST", f"/vms/{ORIGINAL}/copies", {"name": "without", "start": True})
    id = max(v["id"] for v in n.get("/vms"))
    check("without the folders" in said and not vm(n, id)["settings"].get("folders"), f"its copy has none, and it is said: {said}")
    apart(n, id, "done")
    t = inside(n, id)
    now, tried = started(t), t.run("journalctl -b --no-pager | grep -c 'Dependency failed for needs' || true")
    check(now == ("none", "inactive", "active") and tried != "0", f"the copy starts without it, and what needs it does not: {now}, refused {tried} times")
    check(names() == ["original"] and t.run("ls -A /mnt") == "", f"nothing was written in its place, there or here: {names()}")
    n.must("POST", f"/vms/{id}/power/stop")
    n.must("DELETE", f"/vms/{id}")


def started(t):
    """Once it has finished starting: what is mounted, what needs it, and the system."""
    t.run("timeout 200 systemctl is-system-running --wait >/dev/null 2>&1; true", 240)
    return tuple(t.run(c) for c in ("findmnt -no FSTYPE /mnt || echo none", "systemctl is-active needs.service || true", "systemctl is-active multi-user.target || true"))


def settled(n, ids):
    """Those that did not become other machines by themselves, with the reason."""
    now = lambda: {id: vm(n, id)["apart"] for id in ids}
    until("nobody waits to be another machine", lambda: all(a is None or a["state"] == "person" or a["state"] == "done" and (a["connected"] or a["why"]) for a in now().values()), 900)
    return {id: a["why"] for id, a in now().items() if a and not (a["state"] == "done" and a["connected"])}


def look(n, ids):
    """Inside each of them, a few at a time: whether it is whole, and who it is."""
    def one(id):
        t = inside(n, id)
        return whole(t), who(t)
    with ThreadPoolExecutor(4) as p:
        return dict(zip(ids, p.map(one, ids)))


def available():
    return int(re.search(r"MemAvailable:\s+(\d+)", open("/proc/meminfo").read())[1]) >> 10


def many():
    each = 512
    n, o, first, calls = original(each, 64)
    path, before = f"/vms/{ORIGINAL}/copies", taken(ORIGINAL)
    n.refuses("From 1 to 20", "POST", path, {"name": "too", "count": 21})
    fit = min(MANY, available() // each - 2)
    check(fit == MANY, f"{MANY} copies of {each} MiB fit in this node, with {available()} MiB free")
    made = copied(n, calls, "many", fit, 900)
    wrong = settled(n, made)
    check(not wrong, f"{fit} at once became other machines by themselves: {wrong}")
    pause(o)
    check(len(readers()) == 1, f"one process gives their base to all of them ({len(readers())})")
    o.run("dd if=/dev/zero of=/root/known bs=1M count=64 conv=notrunc status=none; sync")
    seen = look(n, made)
    check(all(good for good, _ in seen.values()), f"each one has what there was at that instant: {[id for id, (good, _) in seen.items() if not good]} do not")
    people = [first, *(w for _, w in seen.values())]
    check(all(len(set(x)) == fit + 1 for x in zip(*people)), f"{fit + 1} host names, identities and SSH keys, all different")
    macs = [m for id in [ORIGINAL, *made] for m in vm(n, id)["macs"]]
    check(len(set(macs)) == len(macs) >= fit + 1, f"{len(macs)} network addresses, all different")
    own = [taken(id) for id in made]
    check(max(own) < before / 2, f"the original took {before >> 20} MiB, and each copy from {min(own) >> 20} to {max(own) >> 20}, {sum(own) >> 20} in all")
    if (free := available()) < 19 * each:
        there = len(n.get("/vms")), n.get(f"/vms/{ORIGINAL}/snapshots")
        n.refuses("Not enough free memory", "POST", path, {"name": "more", "count": 20, "start": True})
        check((len(n.get("/vms")), n.get(f"/vms/{ORIGINAL}/snapshots")) == there, "and those that do not fit leave nothing")
    else:
        say(f"not tried, that more do not fit: {free} MiB are free")
    for id in made:
        n.must("POST", f"/vms/{id}/power/stop")
        n.must("DELETE", f"/vms/{id}")
    until("nobody reads their base", lambda: not readers(), 120)

    # The server goes away while they are becoming other machines.
    o.run("head -c 64M /dev/urandom > /root/known && cd /root && sha256sum /root/known > /root/known.sum && sync")
    there = {v["id"] for v in n.get("/vms")}
    n.must("POST", path, {"name": "again", "count": 8, "start": True})
    made = [v["id"] for v in n.get("/vms") if v["id"] not in there]
    time.sleep(8)
    states = sorted(vm(n, id)["apart"]["state"] for id in made)
    n.stop()
    time.sleep(15)
    n.start()
    wrong = settled(n, made)
    check(len(made) == 8 and not wrong, f"the server was away while they were {states}, and they became other machines: {wrong}")
    began = time.time()
    n.must("POST", f"{path}/separate")
    until("they are separated", lambda: not any(vm(n, id)["sharing"] for id in made), 2400)
    say(f"8 separated at once in {time.time() - began:.0f} s, running")
    n.must("POST", f"/vms/{ORIGINAL}/power/stop")
    until("nothing is left of what they shared", lambda: not [s for s in n.get(f"/vms/{ORIGINAL}/snapshots") if s.get("copies") is not None], 300)
    n.must("DELETE", f"/vms/{ORIGINAL}")
    seen = look(n, made)
    check(all(good for good, _ in seen.values()) and len({w for _, w in seen.values()}) == 8 and not readers(), "separated, and without the original, they have everything and are who they were")


def trial():
    n, o, first, calls = original(1024, 200)

    alone = copied(n, calls, "alone", 1)[0]
    n.must("POST", f"/vms/{alone}/power/stop")
    n.must("DELETE", f"/vms/{alone}")
    all = copied(n, calls, "copy", COPIES)
    check(vm(n, ORIGINAL)["status"] == "running", "the original runs")
    pause(o)
    # What it rewrites from now on is only its own.
    grown = taken(ORIGINAL)
    o.run("dd if=/dev/zero of=/root/known bs=1M count=200 conv=notrunc status=none; sync", 300)
    time.sleep(2)
    grown = taken(ORIGINAL) - grown
    o.run("rm /root/known")
    seen, open_ = {first[1]: ORIGINAL}, {}
    for id in all:
        a = apart(n, id, "done")
        t = open_[id] = inside(n, id)
        name, identity, key = who(t)
        check(whole(t), f"copy {id} has what there was at that instant")
        check(name == vm(n, id)["settings"]["name"] and identity not in seen and key != first[2], f"copy {id} is {name}, with an identity and an SSH key of its own")
        check(any("host name" in x for x in a["changed"]) and a["same"], f"its page says what is new and what is not: {a['changed']} {a['same']}")
        until("it has an address", lambda: t.run("ip -4 -o addr show scope global | wc -l") != "0", 120)
        check("0" == t.run("timeout 20 bash -c 'exec 3<>/dev/tcp/deb.debian.org/80' >/dev/null 2>&1; echo $?"), f"copy {id} is on its network")
        seen[identity] = id
    view = vm(n, ORIGINAL)["copies"]
    # It is looked at every five minutes, and the first time was before that.
    held = until("what is kept for them is known", lambda: (lambda s: s and (s["held"] or 0) > 150 << 20 and s)((vm(n, ORIGINAL)["copies"] or {}).get("space")), 700)
    check(view["count"] == COPIES and grown > 150 << 20, f"what is kept for them is said: {held}, and the file of the original grew {grown} when it rewrote 200 MiB")
    n.refuses("cop", "DELETE", f"/vms/{ORIGINAL}")

    # Without what reads their base.
    before = readers()
    for p in before:
        os.kill(p, signal.SIGKILL)
    check(before and all_well(open_), f"their base ended ({len(before)} processes) and they went on")
    n.stop()
    for p in readers():
        os.kill(p, signal.SIGKILL)
    time.sleep(40)
    n.start()
    until("they run again", lambda: all_running(n, all), 90)
    open_ = {id: inside(n, id) for id in all}
    check(all_well(open_), "the server and their base were away for 40 s, and they went on")

    if FOLDERS:
        folder(n)

    # Copied with a fixed address, it stays on nothing until somebody decides.
    o = inside(n, ORIGINAL)
    o.run("mkdir -p /etc/systemd/network && printf '[Match]\\nName=nothing0\\n[Network]\\nAddress=192.0.2.9/24\\n' > /etc/systemd/network/90-fixed.network; sync")
    n.must("POST", f"/vms/{ORIGINAL}/copies", {"name": "fixed"})
    fixed = max(v["id"] for v in n.get("/vms"))
    a = apart(n, fixed, "person")
    t = inside(n, fixed)
    link, out = t.run("cat /sys/class/net/e*/carrier 2>/dev/null || echo down"), t.run("timeout 20 bash -c 'exec 3<>/dev/tcp/deb.debian.org/80' >/dev/null 2>&1; echo $?")
    check("fixed address" in a["why"] and out != "0", f"one with a fixed address waits for a person ({a['why']}), with nothing leaving (its card: {link})")
    n.must("DELETE", f"/vms/{fixed}") if n.do("POST", f"/vms/{fixed}/power/stop")[0] else None

    # On their own.
    began = time.time()
    n.must("POST", f"/vms/{ORIGINAL}/copies/separate")
    until("they are separated", lambda: not any(vm(n, id)["sharing"] for id in all), 1200)
    say(f"separated in {time.time() - began:.0f} s, running")
    n.must("POST", f"/vms/{ORIGINAL}/power/stop")
    until("nothing is left of what they shared", lambda: not [s for s in n.get(f"/vms/{ORIGINAL}/snapshots") if s.get("copies") is not None], 120)
    n.must("DELETE", f"/vms/{ORIGINAL}")
    check(all_well(open_), "separated, and without the original, they have everything")
    for id in all:
        n.must("POST", f"/vms/{id}/power/reboot")
    time.sleep(5)
    until("they run again", lambda: all_running(n, all), 300)
    check(all_well({id: inside(n, id) for id in all}), "and after restarting")


# Run by the database's own user. One line for each movement that the database said was saved, with when.
WORK = """
import os, random, subprocess, sys, time
db = subprocess.Popen(["psql", "-qAtX", "-v", "ON_ERROR_STOP=1", "bank"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
said = open("/var/lib/bank/saved." + sys.argv[1], "a")
while True:
    a, b = sorted(random.sample(range(1, 101), 2))
    x = random.randint(-50, 50)
    db.stdin.write(f"begin; update account set has = has - {x} where id = {a}; update account set has = has + {x} where id = {b}; "
                   f"insert into moved (a, b, x, pad) values ({a}, {b}, {x}, repeat(md5(random()::text), 20)) returning n; commit; select 'saved';\\n")
    n, end = db.stdout.readline(), db.stdout.readline()
    if end != "saved\\n":
        sys.exit("the database went away")
    said.write(f"{int(n)} {time.time()}\\n")
    said.flush()
    os.fsync(said.fileno())
    time.sleep(0.01)
"""
# What was written down is read first: what is saved meanwhile is only more.
ASK = """
import glob, subprocess
def ask(q):
    return subprocess.run(["psql", "-qAtX", "-v", "ON_ERROR_STOP=1", "bank"], input=q, capture_output=True, text=True, check=True).stdout.split()
saved = [int(l.split()[0]) for f in glob.glob("/var/lib/bank/saved.*") for l in open(f) if l.endswith("\\n")]
there = set(map(int, ask("select n from moved where a > 0")))
wrong = []
if lost := [n for n in saved if n not in there]:
    wrong.append(f"{len(lost)} of {len(saved)} movements that were saved are not there, the first {min(lost)}")
if ask("select sum(has) from account") != ["100000"]:
    wrong.append("the money does not add up")
if off := ask("select id from account join (select id as i, 1000 + coalesce((select sum(x) from moved where b = id), 0) - coalesce((select sum(x) from moved where a = id), 0) as should from account) s on i = id where has <> should"):
    wrong.append(f"accounts {off} do not have what was moved")
r = subprocess.run(["pg_amcheck", "--install-missing", "--heapallindexed", "bank"], capture_output=True, text=True)
if r.returncode or r.stdout.strip():
    wrong.append((r.stdout + r.stderr)[-400:])
if r := subprocess.run("pg_dump bank > /dev/null", shell=True, capture_output=True, text=True).stderr:
    wrong.append(r[-400:])
print("BANK", max(saved), len(saved), "; ".join(wrong) or "WELL")
"""
UNIT = """
[Unit]
After=postgresql.service
[Service]
User=postgres
ExecStart=/usr/bin/python3 /opt/work.py %i
Restart=always
RestartSec=1
[Install]
WantedBy=multi-user.target
"""


def leave(t, path, text):
    """A file inside the machine, in lines that the terminal takes."""
    t.run(f": > {path}.64")
    data = base64.b64encode(text.lstrip().encode()).decode()
    for at in range(0, len(data), 900):
        t.run(f"echo {data[at:at + 900]} >> {path}.64")
    t.run(f"base64 -d {path}.64 > {path} && rm {path}.64 && chmod 644 {path}")


def bank(t, what, least):
    """Whether the database has everything that it said was saved. The last movement written down."""
    until("the database answers", lambda: "yes" in t.run("runuser -u postgres -- psql -qAtXc \"select 'yes'\" bank 2>/dev/null || true"), 600)
    said = t.run("cd /; runuser -u postgres -- python3 /opt/ask.py 2>&1 | tail -n 5; true", 1500)
    found = re.search(r"BANK (\d+) (\d+) (.*)", said, re.S)
    end = found and int(found[1])
    check(found and found[3].strip() == "WELL" and end >= least, f"{what}: the database is whole, with the {found and found[2]} movements that it had saved, up to {end}, and at least to {least}: {'' if found and found[3].strip() == 'WELL' else said}")
    # Recovering after a cut is what it does; what it may not find is a page that is wrong.
    log = t.run("cat /var/log/postgresql/*.log | grep -E 'PANIC|invalid page|could not (read|write|access)|corrupt|unexpected data beyond EOF' | tail -n 3; true")
    check(not log, f"{what}: nor does it complain in its log {log}")
    return end or 0


def goes_on(t, what):
    """It moves money again by itself."""
    count = lambda: int(t.run("cat /var/lib/bank/saved.* | wc -l"))
    before = count()
    until(f"{what}: it goes on moving money", lambda: count() > before + 20, 300)
    say(f"  {what}: it goes on moving money")


def newest(n):
    return max((b for b in n.get("/backups")["items"] if b["vm"] == ORIGINAL), key=lambda b: b["created"])


def saved(o):
    return int(o.run("cat /var/lib/bank/saved.* | cut -d' ' -f1 | sort -n | tail -n 1"))


def database():
    n, o, first, calls = original(1024, 64)
    n.must("POST", f"/vms/{ORIGINAL}/disks/0/resize", {"size_gib": 12})
    o.run("d=$(findmnt -no SOURCE /); p=$(cat /sys/class/block/${d#/dev/}/partition); growpart /dev/$(lsblk -no PKNAME $d) $p >/dev/null && resize2fs $d 2>/dev/null >/dev/null")
    o.run("for i in 1 2 3 4 5; do apt-get update -q >/dev/null 2>&1 && DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends postgresql >/dev/null 2>&1 && break; sleep 10; false; done", 1500)
    leave(o, "/opt/work.py", WORK)
    leave(o, "/opt/ask.py", ASK)
    leave(o, "/etc/systemd/system/bank@.service", UNIT)
    leave(o, "/opt/bank.sql", """
create table account (id int primary key, has int not null);
insert into account select i, 1000 from generate_series(1, 100) i;
create table moved (n bigserial primary key, a int not null, b int not null, x int not null, pad text);
create index on moved (a); create index on moved (b);
insert into moved (a, b, x, pad) select 0, 0, 0, repeat(md5(i::text), 20) from generate_series(1, 200000) i;
""")
    o.run("cd /; install -d -o postgres /var/lib/bank && runuser -u postgres -- createdb bank && runuser -u postgres -- psql -qX -v ON_ERROR_STOP=1 -f /opt/bank.sql bank && systemctl daemon-reload && systemctl enable --now bank@1 bank@2 bank@3 bank@4 2>/dev/null", 600)
    goes_on(o, "the original")
    say(o.run("runuser -u postgres -- psql -qAtXc \"select 'PostgreSQL ' || current_setting('server_version') || ', ' || pg_size_pretty(pg_database_size('bank')) || ', saving each one: ' || current_setting('fsync')\" bank"))

    # Copied while it works.
    least = saved(o)
    made = copied(n, calls, "copy", 2, 600)
    wrong = settled(n, made)
    check(not wrong, f"both became other machines by themselves: {wrong}")
    pause(o)
    for id in made:
        t = inside(n, id)
        bank(t, f"copy {id}", least)
        goes_on(t, f"copy {id}")
    n.must("POST", f"/vms/{ORIGINAL}/copies/separate")
    until("they are separated", lambda: not any(vm(n, id)["sharing"] for id in made), 1800)
    for id in made:
        bank(inside(n, id), f"copy {id}, separated while it worked", least)
        n.must("POST", f"/vms/{id}/power/stop")
        n.must("DELETE", f"/vms/{id}")
    until("nobody reads their base", lambda: not readers(), 120)
    bank(o, "the original, after its copies", least)
    n.must("POST", f"/vms/{ORIGINAL}/power/shutdown")
    n.off(ORIGINAL)
    until("nothing is left of what they shared", lambda: not [s for s in n.get(f"/vms/{ORIGINAL}/snapshots") if s.get("copies") is not None], 300)
    n.must("POST", f"/vms/{ORIGINAL}/power/start")

    for rest in (True, False):
        words = "with the agent" if rest else "without the agent, as after a power cut"
        o = inside(n, ORIGINAL)
        until("the database answers", lambda: "yes" in o.run("runuser -u postgres -- psql -qAtXc \"select 'yes'\" bank 2>/dev/null || true"), 600)
        if not rest:
            o.run("systemctl stop qemu-guest-agent")
            until("its agent is gone", lambda: (vm(n, ORIGINAL)["agent"] or {}).get("state") != "up", 300)
        goes_on(o, "the original")
        least = saved(o)
        n.must("POST", f"/vms/{ORIGINAL}/backups")
        b = newest(n)
        check(b["at_rest"] is rest, f"backed up while it worked, {words}: at rest {b['at_rest']}")
        goes_on(o, "the original")

        # As another machine, from the backup, while the original goes on.
        id, began = 200 + rest, time.time()
        n.must("POST", f"/backups/{b['id']}/run", {"id": id, "isolated": True})
        say(f"  machine {id} started from the backup in {time.time() - began:.1f} s")
        t = inside(n, id)
        bank(t, f"from the backup {words}, {'while its disks arrive' if vm(n, id).get('arriving') else 'with its disks there'}", least)
        goes_on(t, "from the backup")
        until("its disks arrived", lambda: not vm(n, id).get("arriving"), 1800)
        bank(t, f"from the backup {words}, with its disks there", least)
        n.must("POST", f"/vms/{id}/power/stop")
        n.must("DELETE", f"/vms/{id}")

        # Somebody deletes the database, and the machine goes back.
        o.run("systemctl stop 'bank@*' && cd / && runuser -u postgres -- dropdb bank && sync", 300)
        n.must("POST", f"/vms/{ORIGINAL}/power/stop")
        n.off(ORIGINAL)
        began = time.time()
        n.must("POST", f"/backups/{b['id']}/put-back", {"disks": [], "start": True})
        say(f"  the machine runs from its backup {time.time() - began:.1f} s after asking")
        o = inside(n, ORIGINAL)
        until("the database answers", lambda: "yes" in o.run("runuser -u postgres -- psql -qAtXc \"select 'yes'\" bank 2>/dev/null || true"), 600)
        say(f"  and its database answers {time.time() - began:.0f} s after asking, {'with' if vm(n, ORIGINAL).get('arriving') else 'without'} disks still to arrive")
        # The server goes away in the middle, and the machine does not notice.
        n.stop()
        time.sleep(10)
        n.start()
        o = inside(n, ORIGINAL)
        bank(o, f"restored over itself {words}, and the server away for 10 s", least)
        goes_on(o, "restored")
        until("its disks arrived", lambda: not vm(n, ORIGINAL).get("arriving"), 1800)
        bank(o, f"restored over itself {words}, with its disks there", least)
        n.must("POST", f"/vms/{ORIGINAL}/restored/keep")
        n.must("POST", f"/vms/{ORIGINAL}/power/shutdown")
        n.off(ORIGINAL)
        n.must("POST", f"/vms/{ORIGINAL}/power/start")
        bank(inside(n, ORIGINAL), f"restored over itself {words}, kept and started again", least)


def all_well(open_):
    return all([whole(t) for t in open_.values()])


def all_running(n, ids):
    return all(vm(n, id)["status"] == "running" for id in ids)


if __name__ == "__main__":
    product.PROGRAM, IMAGE = map(os.path.abspath, sys.argv[1:3])
    more = dict(zip(sys.argv[3::2], sys.argv[4::2], strict=True))
    FOLDERS, MANY, DATABASE = more.pop("--folders", None), int(more.pop("--many", 0)), more.pop("--database", None)
    if more or MANY > 20 or DATABASE not in (None, "postgresql") or bool(FOLDERS) + bool(MANY) + bool(DATABASE) > 1:
        sys.exit(__doc__)
    if FOLDERS and (os.environ.get("CI") != "true" or os.getuid() == 0):
        sys.exit("with a folder it installs things in the node with sudo: only for a machine that is thrown away afterwards, and not as root")
    FOLDERS = FOLDERS and os.path.abspath(FOLDERS)
    try:
        many() if MANY else database() if DATABASE else trial()
    except BaseException as e:
        bad += 1
        say("FAIL", repr(e))
        for d, _, files in os.walk(product.ROOT):
            for f in files:
                if f in ("server.log", "qemu.log", "folders.log") or f.startswith("base-") and f.endswith(".log"):
                    lines = open(os.path.join(d, f), errors="replace").read().split("\n")
                    print(f"---- {d}/{f}\n" + "\n".join(l for l in lines if "password" not in l.lower())[-3000:])
    finally:
        # Only what this trial started: its folder is in the command of each one.
        for p in filter(str.isdigit, os.listdir("/proc")):
            try:
                if int(p) != os.getpid() and product.ROOT.encode() in open(f"/proc/{p}/cmdline", "rb").read():
                    os.kill(int(p), signal.SIGKILL)
            except OSError:
                pass
        if FOLDERS:
            subprocess.run(["sudo", "-n", "pkill", "-x", "oxhive-folders"])
        shutil.rmtree(product.ROOT, ignore_errors=True)
    say("FAIL" if bad else "ok  ", "all")
    sys.exit(bad > 0)
