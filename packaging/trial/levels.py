#!/usr/bin/env python3
"""Machines that go between nodes with different processors and different versions of QEMU, while they run.

    sudo packaging/trial/levels.py --deb FILE --image IMAGE [--only PARTS] [--rehearse]

Three nodes and a server of files, each a virtual machine with Debian 13 (servers.py). `a` and `b` have the processor of this computer, and `c` an
older one, imitated: QEMU does not let it have what that one did not have, so what c cannot give is really not there. The machine that moves has a
real Linux, which sends a packet every 5 ms, changes 50 MiB of memory per second and writes files all the time (beat.py).

shares    the three share the level of c, each says that c holds the others back, and one that starts has that processor
goes      it goes from a to b, to c and back to a, and never stops being the same one
refuses   one that has all that its node has, and one with a level that c cannot give, do not go to c, and it is said why before
long      with the QEMU of Debian 13 of today, whose devices the later one does not understand, it is said before moving and nothing is lost.
          From here on b and c have the one that Debian 13 had until then, which it does understand
earlier   what an earlier QEMU does with the memory of a later one, asked of QEMU alone and without Oxhive in between
updates   QEMU is updated in one node after another, from 10.0 to that of the backports of Debian 13, with the machine moved out of the way:
          it goes on all the time. Before going it is said that it cannot come back until the other one is updated, and it is refused
sleeps    one suspended with the earlier QEMU goes on with the later one, and one with all that its node has does not
there_and_back, there_and_back_whole
          apart, with --only one of them: a machine goes between a and b, which are equal, for an hour, and is listened to after each move. With
          the level of all, and with all that its node has
alone_many  apart, with --only: the same hundreds of times with QEMU alone inside a, without Oxhive (again.py)
speed     apart, with --only: the same work in a machine with all that its node has, with the level of that processor and with that of all
dies      the node of a protected machine loses its power, and it starts again in another one with the level of all
"""
import json, os, socket, statistics, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import Servers, Trial, check, patience, protect, runs_again, say, small_machine, until
import moves
from moves import Heard, VM, bridge, do, fingerprint, has

INTEL = "GenuineIntel" in open("/proc/cpuinfo").read(400)
# A real one from then has MD_CLEAR, which a cloud hides. Without that nor MDS_NO it would be set apart, as it should.
OLDER = "Skylake-Server-v4,vmx=on,stibp=on,ssbd=on,md-clear=on,arch-capabilities=on,rdctl-no=on,mds-no=on" if INTEL else "EPYC-Rome,svm=on"
# When the files of 10.0.11 were those of Debian 13.
BEFORE = "20260801T000000Z"
WHOLE, CHOSEN, SLEEPY, SLEEPY_WHOLE, SLEEPY_LONG = 201, 202, 203, 204, 205


def tried(s, method, path, body=None, limit=300):
    """The task that came out of it, or why there was none."""
    status, v = s.task(method, path, body, limit)
    return v if status == 202 else {"state": "ok" if 200 <= status < 300 else "error", "message": str(v)}


def kinds(s):
    v = s.must("GET", "/processors")
    if not v.get("able"):
        raise ValueError(f"{s.name}: {v}")
    return v


def command(s, id):
    """What its QEMU was started with."""
    return s.sh(f"pid=$(pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)' | head -1); tr '\\0' '\\n' </proc/$pid/cmdline").split("\n")


def processor(s, id):
    c = command(s, id)
    return c[c.index("-cpu") + 1]


def asked(here, there, id):
    return here.must("POST", f"/vms/{id}/migrate/check", {"node": fingerprint(there)}, 120)


def refused(here, there, id, *words):
    v = asked(here, there, id)
    text = ". ".join(v["reasons"])
    check(v["reasons"] and all(w in text for w in words), f"{id} does not go from {here.name} to {there.name}:", text)
    state = tried(here, "POST", f"/vms/{id}/migrate", {"node": fingerprint(there)}) if v["reasons"] else None
    check(state is None or state["state"] != "ok" and has_it(here, id), "and trying it changes nothing")


def has_it(s, id):
    return s.api("GET", f"/vms/{id}")[0] == 200


def go(heard, here, there, id=VM):
    v = asked(here, there, id)
    say(f"   before: {v['reasons'] or 'it can go'}; {v['note'] or 'nothing to say'}")
    boots, began = len(heard.boots), time.monotonic()
    before = processor(here, id)
    # These computers are shared, and their discs are slow at times: then it refuses to stop the machine for longer than was said, and it is tried again.
    for _ in range(4):
        t = tried(here, "POST", f"/vms/{id}/migrate", {"node": fingerprint(there)}, 900)
        if "would be stopped for" not in str(t.get("message")) or t["state"] == "ok":
            break
        say("   it did not go, and it is tried again:", t["message"])
        check(has_it(here, id) and heard.alive() and len(heard.boots) == boots, "meanwhile it went on where it was")
        time.sleep(30)
    time.sleep(3)
    if not listened(there if has_it(there, id) else here, heard, 10):
        raise ValueError(f"the machine is silent after going from {here.name} to {there.name}")
    quiet = heard.silence(began)
    good = t["state"] == "ok" and has_it(there, id) and not has_it(here, id) and heard.alive()
    check(good, f"it goes from {here.name} to {there.name} in {time.monotonic() - began:.0f} s and is heard; the longest silence, {quiet:.0f} ms", "" if good else t)
    if good:
        after = processor(there, id)
        check(after == before, "with the same processor", *([] if after == before else [before, after]))
    check(len(heard.boots) == boots, "it did not start again")
    heard.clean("nothing went back nor was twice")
    return v


def qemu(s):
    return kinds(s)["node"]["qemu"]


def shares(s, a, b, c, heard):
    for x in (a, b, c):
        say(x.name, x.sh("grep -m1 'model name' /proc/cpuinfo; qemu-system-x86_64 --version | head -1").replace("\n", "; "))
    until("they know each other", lambda: all(all(n["part"] != "unknown" for n in kinds(x)["nodes"]) and len(kinds(x)["nodes"]) == 2 for x in (a, b, c)), 180, 2)
    ka, kb, kc = kinds(a), kinds(b), kinds(c)
    for k in (ka, kc):
        say(json.dumps(k))
    check(ka["shared"]["id"] == kb["shared"]["id"] == kc["shared"]["id"] == kc["levels"][0]["id"], "all share the level of c:", ka["shared"]["text"])
    check(ka["levels"][0]["id"] != ka["shared"]["id"] and "c" in ka["levels"][0]["not_in"], "a has a later one, which c cannot give:", ka["levels"][0]["text"])
    held = {n["name"]: n["holds"] for n in ka["nodes"]}
    check(held["c"] and not held["b"], "a says that c holds the others back:", held["c"])
    check(ka["shared"]["loses"], "and what that costs:", ka["shared"]["loses"])


def machine(s, a, heard):
    disk = moves.image(T.image, s.work, True)
    settings = {"name": "moved", "cores": 2, "memory_mib": 1024, "firmware": "uefi", "networks": [{"mode": "bridge", "bridge": moves.BRIDGE}]}
    do(a, "POST", "/vms", {"id": VM, "settings": settings, "disks": [{"size_gib": 4, "location": "nas"}]})
    a.put(disk, "/var/tmp/guest.qcow2")
    a.sh("qemu-img convert -O qcow2 /var/tmp/guest.qcow2 /var/tmp/full.qcow2 && qemu-img resize -q /var/tmp/full.qcow2 4G && chmod 644 /var/tmp/full.qcow2", limit=600)
    a.sh(f"cd / && runuser -u oxhive -- sh -c 'cat /var/tmp/full.qcow2 >{moves.file_of(a)}' && sync && rm /var/tmp/*.qcow2", limit=600)
    do(a, "POST", f"/vms/{VM}/power/start")
    until("the machine is heard", heard.alive, patience(600))
    time.sleep(20)
    heard.wrong.clear()


def goes(s, a, b, c, heard):
    machine(s, a, heard)
    v = has(a)
    check(v["settings"]["processor"] == "shared" and v["level"]["id"] == kinds(a)["shared"]["id"], "a new machine has the level of all:", v["level"])
    say("  ", processor(a, VM))
    for here, there in ((a, b), (b, c), (c, a)):
        go(heard, here, there)


def refuses(s, a, b, c, heard):
    small_machine(a, WHOLE, "whole", start=False)
    a.must("PUT", f"/vms/{WHOLE}", {**a.must("GET", f"/vms/{WHOLE}")["settings"], "processor": "node"})
    do(a, "POST", f"/vms/{WHOLE}/power/start")
    check(processor(a, WHOLE).startswith("max"), "one with all that its node has:", processor(a, WHOLE))
    refused(a, c, WHOLE, "Switched off and on with the processor that all the nodes share")
    check(not asked(a, b, WHOLE)["reasons"], "and it can go to b, which is the same")
    own = kinds(a)["levels"][0]["id"]
    small_machine(a, CHOSEN, "chosen", start=False)
    a.must("PUT", f"/vms/{CHOSEN}", {**a.must("GET", f"/vms/{CHOSEN}")["settings"], "processor": own})
    do(a, "POST", f"/vms/{CHOSEN}/power/start")
    say("   chosen by hand:", processor(a, CHOSEN))
    refused(a, c, CHOSEN, "Its processor lacks something that the machine has had since it started")
    # Switched off it goes, and there it does not start with less than what somebody chose.
    do(a, "POST", f"/vms/{CHOSEN}/power/stop")
    do(a, "POST", f"/vms/{CHOSEN}/migrate", {"node": fingerprint(c)})
    t = tried(c, "POST", f"/vms/{CHOSEN}/power/start")
    check(t["state"] != "ok" and "cannot give the machine the processor that was chosen" in t["message"], "c does not start it with less:", t.get("message"))
    c.must("PUT", f"/vms/{CHOSEN}", {**c.must("GET", f"/vms/{CHOSEN}")["settings"], "processor": "shared"})
    t = tried(c, "POST", f"/vms/{CHOSEN}/power/start")
    check(t["state"] == "ok", "and with that of all it does", t.get("message"))
    go_small(c, a, CHOSEN)
    for id in (WHOLE, CHOSEN):
        do(a, "POST", f"/vms/{id}/power/stop")
        do(a, "DELETE", f"/vms/{id}")


def go_small(here, there, id):
    t = tried(here, "POST", f"/vms/{id}/migrate", {"node": fingerprint(there)}, 300)
    check(t["state"] == "ok" and there.must("GET", f"/vms/{id}")["status"] == "running", f"{id} goes from {here.name} to {there.name}", t.get("message"))


def change(s, line, version=""):
    """Another QEMU of Debian, with the packages of it that there are."""
    before = s.sh("qemu-system-x86_64 --version | head -1")
    names = s.sh("dpkg-query -W -f '${db:Status-Abbrev} ${source:Package} ${Package}\\n' | awk '$1 == \"ii\" && $2 == \"qemu\" {print $3}'").split()
    what = " ".join(n + version for n in names)
    s.sh("cat >/etc/apt/sources.list.d/other.list", input=line + "\n")
    s.sh(f"export DEBIAN_FRONTEND=noninteractive; for i in 1 2 3 4; do apt-get update -qq && apt-get install -yqq --allow-downgrades --no-install-recommends {'' if version else '-t trixie-backports'} {what} >/var/tmp/other.log 2>&1 && exit 0; sleep 20; done; tail -n 30 /var/tmp/other.log; exit 1", 1200)
    after = s.sh("qemu-system-x86_64 --version | head -1")
    check(after != before, f"{s.name}: {before} is now {after}")
    until(f"{s.name} says its new QEMU", lambda: qemu(s) == ".".join(after.split()[3].split(".")[:2]), 60, 1)


def later(s):
    change(s, "deb http://deb.debian.org/debian trixie-backports main")


def until_then(s):
    """The one of Debian 13 from before 10.0.13."""
    change(s, "deb [check-valid-until=no] https://snapshot.debian.org/archive/debian/TIME/ trixie main".replace("TIME", BEFORE), "=1:10.0.11+ds-0+deb13u1")


ALONE = """
import json, os, socket, subprocess, sys, time
way, file, cpu = sys.argv[1:4]
args = ["qemu-system-x86_64", "-machine", "pc-q35-10.0", "-accel", "kvm", "-cpu", cpu, "-m", "256", "-nodefaults", "-display", "none", "-vga", "std", "-device", "pcie-root-port,id=p1,chassis=1",
        "-drive", "driver=null-co,size=1G,if=none,id=d", "-device", "virtio-blk-pci,drive=d", "-netdev", "user,id=n", "-device", "virtio-net-pci,netdev=n", "-device", "virtio-rng-pci",
        "-device", "qemu-xhci", "-device", "usb-tablet", "-device", "virtio-serial-pci", "-device", "virtio-balloon-pci", "-qmp", "unix:/run/alone,server=on,wait=off"]
p = subprocess.Popen(args + (["-incoming", "defer"] if way == "in" else []), stderr=subprocess.PIPE, text=True)
time.sleep(5)
if p.poll() is not None:
    print("ended:", p.stderr.read()[-1500:]); sys.exit(0)
s = socket.socket(socket.AF_UNIX); s.connect("/run/alone"); f = s.makefile("rw")
def ask(what, **a):
    f.write(json.dumps({"execute": what, "arguments": a}) + "\\n"); f.flush()
    while line := f.readline():
        r = json.loads(line)
        if "return" in r or "error" in r: return r
    return {"error": "it ended"}
def ended():
    p.wait(20)
    print(way, "ended with", p.returncode, p.stderr.read()[-2500:], flush=True)
    os._exit(0)
f.readline(); ask("qmp_capabilities")
if way == "out": ask("stop")
r = ask("migrate" if way == "out" else "migrate-incoming", uri=f"file:{file}")
for _ in range(100):
    try: m = ask("query-migrate").get("return", {})
    except OSError: ended()
    if not m and p.poll() is not None: ended()
    if p.poll() is not None or m.get("status") in ("completed", "failed"): break
    time.sleep(0.2)
if p.poll() is None and way == "in" and m.get("status") == "completed":
    ask("cont"); time.sleep(2)
    print("goes on:", ask("query-status").get("return"))
else:
    print(way, m.get("status"), m.get("error-desc", ""), r.get("error", ""))
if p.poll() is None: ask("quit")
p.wait(20)
print(p.stderr.read()[-1500:])
"""


def long(s, a, b, c, heard):
    small_machine(a, SLEEPY_LONG, "sleepy-long")
    time.sleep(3)
    do(a, "POST", f"/vms/{SLEEPY_LONG}/power/suspend")
    if has(a):
        go(heard, a, b)
    later(a)
    if "10.0.13" not in b.sh("qemu-system-x86_64 --version | head -1"):
        say("   Debian 13 has another QEMU now, and this may be cured:", asked(b, a, VM)["reasons"])
    else:
        refused(b, a, VM, "VirtIO", "known fault")
        v = a.must("GET", f"/vms/{SLEEPY_LONG}/memory")
        check(any("VirtIO" in x for x in v["reasons"]) and "10.0" in (v["way_back"] or ""), "nor does one that slept there meanwhile, and it says how to have it back:", v)
    check(heard.alive() and len(heard.boots) == 1, "the machine never noticed")
    until_then(c)
    go(heard, b, c)
    if "10.0.13" in b.sh("qemu-system-x86_64 --version | head -1"):
        refused(c, a, VM, "VirtIO", "known fault")
    do(c, "POST", f"/vms/{VM}/power/stop")
    until_then(b)
    do(c, "POST", f"/vms/{VM}/power/start")
    until("the machine is heard with the QEMU from before", lambda: heard.alive() and len(heard.boots) == 2, patience(600))
    time.sleep(20)
    heard.clean("it kept what it had")
    go(heard, c, b)


def earlier(s, a, b, c, heard):
    """The machine stays in b meanwhile. a has the later one already, and c the earlier one."""
    cpu = processor(b, VM)
    for x in (a, c):
        x.sh("cat >/root/alone.py", input=ALONE)
    for here, there in ((c, a), (a, c)):
        out = here.sh(f"rm -f /var/tmp/state; python3 /root/alone.py out /var/tmp/state '{cpu}'", 90)
        local = f"{s.work}/state"
        here.get("/var/tmp/state", local)
        there.put(local, "/var/tmp/state")
        into = there.sh(f"python3 /root/alone.py in /var/tmp/state '{cpu}'", 90)
        way = f"from QEMU {qemu(here)} to {qemu(there)}"
        say(f"   alone, {way}: {out.strip()} | {into.strip()}")
        if here is c:
            check("goes on" in into, "alone, the later QEMU takes what the earlier one wrote")


def updates(s, a, b, c, heard):
    """a is done. The machine is in b, which has the earlier one."""
    v = go(heard, b, a)
    check(v["note"] and "cannot come back while it runs until this node has QEMU" in v["note"], "it was said before that it does not come back")
    refused(a, b, VM, "a running machine needs the same version or a later one")
    # Still in b, one with all that its node has, and one that sleeps in c.
    small_machine(b, WHOLE, "whole", start=False)
    b.must("PUT", f"/vms/{WHOLE}", {**b.must("GET", f"/vms/{WHOLE}")["settings"], "processor": "node"})
    do(b, "POST", f"/vms/{WHOLE}/power/start")
    refused(b, a, WHOLE, "a running machine needs the same version")
    do(b, "POST", f"/vms/{WHOLE}/power/stop")
    do(b, "DELETE", f"/vms/{WHOLE}")
    later(b)
    until("a knows it", lambda: next(n for n in kinds(a)["nodes"] if n["name"] == "b")["qemu"] == qemu(b), 120, 1)
    go(heard, a, b)
    for id, kind in ((SLEEPY, "shared"), (SLEEPY_WHOLE, "node")):
        small_machine(c, id, f"sleepy-{kind}", start=False)
        c.must("PUT", f"/vms/{id}", {**c.must("GET", f"/vms/{id}")["settings"], "processor": kind})
        do(c, "POST", f"/vms/{id}/power/start")
        time.sleep(3)
        do(c, "POST", f"/vms/{id}/power/suspend")
    later(c)
    until("b knows it", lambda: next(n for n in kinds(b)["nodes"] if n["name"] == "c")["qemu"] == qemu(c), 120, 1)
    go(heard, b, c)
    go(heard, c, a)
    check(len(heard.boots) == 2, "all the cluster has another QEMU, and the machine is still the one of the beginning")


def sleeps(s, a, b, c, heard):
    v = c.must("GET", f"/vms/{SLEEPY}/memory")
    check(v["reasons"] == [], "the one with the level can go on:", v["reasons"])
    t = tried(c, "POST", f"/vms/{SLEEPY}/power/start")
    check(t["state"] == "ok" and c.must("GET", f"/vms/{SLEEPY}")["status"] == "running" and "-incoming" in command(c, SLEEPY), "and it does, with its memory:", processor(c, SLEEPY))
    v = c.must("GET", f"/vms/{SLEEPY_WHOLE}/memory")
    check(any("the same version" in r for r in v["reasons"]), "the one with all of its node cannot:", v)


def dies(s, a, b, c, heard):
    small_machine(b, WHOLE, "guarded")
    protect(b, WHOLE)
    ready = lambda: next((m for m in b.must("GET", "/ha")["ha"]["data"]["machines"] if m["id"] == WHOLE and m["armed"] and m["running"] and m["could_start_on"]), None)
    say("   it could start on", until("it is protected, and could start elsewhere", ready, 600, 2)["could_start_on"])
    since = time.time()
    b.cut_power()
    there, took = runs_again(WHOLE, a, c, since=since)
    level = there.must("GET", f"/vms/{WHOLE}")["level"]
    check(level and level["id"] == kinds(there)["shared"]["id"], f"it runs in {there.name} after {took:.0f} s, with the level of all, although b is off:", level)
    counts = {n["name"]: n["part"] for n in kinds(there)["nodes"]}
    check(counts["b"] == "counts", "the node that is off goes on counting:", counts)


LOOK = """
import glob, json, re, socket, subprocess, sys, time
pid = subprocess.run(["pgrep", "-f", "^[^ ]*qemu-system[^ ]* .*-name oxhive-%s( |$)" % sys.argv[1]], capture_output=True, text=True).stdout.split()[0]
text = open(f"/proc/{pid}/cmdline").read()
def threads():
    all = {}
    for t in glob.glob(f"/proc/{pid}/task/*"):
        v = open(t + "/stat").read().rsplit(")", 1)[1].split()
        all[open(t + "/comm").read().strip() + " " + t.rsplit("/", 1)[1]] = (v[0], int(v[11]), int(v[12]))
    return all
def counts():
    all = {}
    for f in glob.glob(f"/sys/kernel/debug/kvm/{pid}-*/*") + glob.glob(f"/sys/kernel/debug/kvm/{pid}-*/vcpu*/*"):
        try: all["/".join(f.split("/")[6:])] = int(open(f).read())
        except (OSError, ValueError): pass
    return all
net = lambda: re.findall(r"^ *(oxe\\w+):(.*)", open("/proc/net/dev").read(), re.M)
one = threads(), counts(), net()
time.sleep(3)
two = threads(), counts(), net()
print("threads, state and work of 3 s:", {k: (v[0], v[1] - one[0].get(k, v)[1], v[2] - one[0].get(k, v)[2]) for k, v in two[0].items()})
print("kvm in 3 s:", {k: v - one[1].get(k, 0) for k, v in two[1].items() if v != one[1].get(k, 0)})
print("its network:", one[2], two[2])
subprocess.run(["systemctl", "stop", "oxhive"])
time.sleep(1)
path = subprocess.run("find /var/lib/oxhive -name qmp.sock -path '*%s*'" % sys.argv[1], shell=True, capture_output=True, text=True).stdout.split()[0]
s = socket.socket(socket.AF_UNIX); s.settimeout(20); s.connect(path); f = s.makefile("rw")
def ask(what, **a):
    f.write(json.dumps({"execute": what, "arguments": a}) + "\\n"); f.flush()
    while line := f.readline():
        r = json.loads(line)
        if "return" in r or "error" in r: return r.get("return", r)
hmp = lambda line: ask("human-monitor-command", **{"command-line": line})
f.readline(); ask("qmp_capabilities")
print(ask("query-status"), ask("query-block-jobs"))
for i in range(3):
    print(hmp("info registers -a")[:6000] if i == 0 else re.findall(r"[RE]IP=\\w+|HLT=\\d", hmp("info registers -a")))
    time.sleep(0.5)
sent = lambda: net()[0][1].split()[:2]
for what, does in (("it is stopped and goes on", lambda: (ask("stop"), ask("cont"))), ("a key", lambda: hmp("sendkey shift")), ("an NMI", lambda: ask("inject-nmi"))):
    before = sent(); does(); time.sleep(4)
    print("after", what, "its card sent", before, "->", sent())
s.close()
subprocess.run(["systemctl", "start", "oxhive"])
"""


def listened(s, heard, seconds):
    """Whether it goes on for all that time. If not, what is seen from outside."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if not heard.alive(6):
            quiet = time.monotonic() - heard.all[-1]
            say(f"   SILENT in {s.name} for {quiet:.0f} s: {s.sh('uptime')}")
            s.sh("cat >/root/look.py", input=LOOK)
            say(s.sh(f"mount -t debugfs none /sys/kernel/debug 2>/dev/null; python3 /root/look.py {VM} 2>&1; systemctl start oxhive", 120))
            time.sleep(20)
            say("   and after that it is", "heard again" if heard.alive(5) else "silent still")
            return False
        time.sleep(0.5)
    return True


def there_and_back(s, a, b, c, heard, kind="shared"):
    machine(s, a, heard)
    if kind != "shared":
        do(a, "POST", f"/vms/{VM}/power/stop")
        a.must("PUT", f"/vms/{VM}", {**has(a)["settings"], "processor": kind})
        do(a, "POST", f"/vms/{VM}/power/start")
        until("the machine is heard", lambda: heard.alive() and len(heard.boots) == 2, patience(600))
        time.sleep(20)
    say("  ", processor(a, VM)[:60])
    here, there, good, bad, end = a, b, 0, 0, time.monotonic() + 3600
    while time.monotonic() < end:
        t = tried(here, "POST", f"/vms/{VM}/migrate", {"node": fingerprint(there)}, 900)
        if t["state"] != "ok":
            say("   it did not go:", t["message"])
            time.sleep(10)
            continue
        if listened(there, heard, 20):
            good += 1
        else:
            bad += 1
            boots = len(heard.boots)
            do(there, "POST", f"/vms/{VM}/power/stop")
            do(there, "POST", f"/vms/{VM}/power/start")
            until("the machine is heard", lambda: heard.alive() and len(heard.boots) > boots, patience(600))
            time.sleep(10)
        say(f"   to {there.name}: {good} good, {bad} silent; {t['message'][:90]}")
        here, there = there, here
    check(good and not bad, f"it went on after each move: {good} times, and {bad} not")


def there_and_back_whole(s, a, b, c, heard):
    there_and_back(s, a, b, c, heard, "node")


def alone_many(s, a, b, c, heard):
    a.sh("mkdir -p /var/tmp/again")
    a.put(moves.image(T.image, s.work, True), "/var/tmp/again/guest.qcow2")
    a.put(f"{HERE}/again.py", "/var/tmp/again/again.py")
    code, text = a.run("python3 /var/tmp/again/again.py run /var/tmp/again/guest.qcow2 3300 2>&1", 4500)
    say(text)
    check(code == 0, "with QEMU alone it was heard after each move:", text.strip().split("\n")[-1])


def speed(s, a, b, c, heard):
    """One after another and not each kind together, because the computer is of others too."""
    ears = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    ears.bind((moves.RUNNER, 7006))
    disk = moves.image(T.image, s.work, False, "speed.py", 7006)
    own = kinds(a)["levels"][0]["id"]
    settings = {"name": "quick", "cores": 2, "memory_mib": 1024, "firmware": "uefi", "networks": [{"mode": "bridge", "bridge": moves.BRIDGE}]}
    do(a, "POST", "/vms", {"id": VM, "settings": settings, "disks": [{"size_gib": 4}]})
    a.put(disk, "/var/tmp/guest.qcow2")
    a.sh("qemu-img convert -O qcow2 /var/tmp/guest.qcow2 /var/tmp/full.qcow2 && qemu-img resize -q /var/tmp/full.qcow2 4G && chmod 644 /var/tmp/full.qcow2", limit=600)
    a.sh(f"cd / && runuser -u oxhive -- sh -c 'cat /var/tmp/full.qcow2 >{moves.file_of(a)}' && sync && rm /var/tmp/*.qcow2", limit=600)
    all, faults = {}, {}
    for turn in range(3):
        for kind in ("node", own, "shared"):
            a.must("PUT", f"/vms/{VM}", {**a.must("GET", f"/vms/{VM}")["settings"], "processor": kind})
            ears.setblocking(False)
            do(a, "POST", f"/vms/{VM}/power/start")
            try:
                while True:
                    ears.recv(60000)
            except BlockingIOError:
                pass
            ears.settimeout(900)
            v = json.loads(ears.recv(60000))
            if not turn:
                say(f"   {kind}: the system sees {v['name']}, with {v['flags']} features")
                faults[kind] = v["faults"]
            for work, figures in v["speed"].items():
                all.setdefault(work, {}).setdefault(kind, []).extend(figures)
            do(a, "POST", f"/vms/{VM}/power/stop")
    say("the middle of nine, and how much of that with all of the node:")
    for work, by in all.items():
        whole = statistics.median(by["node"])
        say(f"   {work}: " + "; ".join(f"{k} {statistics.median(f):.1f} ({statistics.median(f) / whole * 100:.0f} %, from {min(f):.1f} to {max(f):.1f})" for k, f in by.items()))
    for f, text in faults["node"].items():
        say(f"   {f}: with all of the node, {text}" + "".join(f"; with {k}, {x[f]}" for k, x in faults.items() if x[f] != text))
    # What the page says that a system does not see, and what it really does not see.
    names = {"tsa": "TSA", "retbleed": "Retbleed", "spec_rstack_overflow": "Inception (SRSO)"}
    v = kinds(a)
    for k, said in ((own, v["levels"][0]["unseen"]), ("shared", v["shared"]["unseen"])):
        really = [names.get(f, f) for f, text in faults["node"].items() if text != "Not affected" and faults[k][f] == "Not affected"]
        check(set(really) == set(said), f"with {k} the system does not see {really or 'less'}, and the page says so:", said)
    for k, x in faults.items():
        worse = [f for f, text in x.items() if text.startswith("Vulnerable") and not faults["node"][f].startswith("Vulnerable")]
        check(not worse, f"with {k} the system inside protects itself against as much as with all of the node", worse)
    do(a, "DELETE", f"/vms/{VM}")


T = Trial(__doc__, [shares, goes, refuses, long, earlier, updates, sleeps, dies, there_and_back, there_and_back_whole, alone_many, speed], needs={speed: [shares], goes: [shares], refuses: [shares], long: [goes], earlier: [long], updates: [earlier], sleeps: [updates], dies: [shares]}, minutes=35)
if not T.options.only:
    T.wanted = [f for f in T.wanted if f not in (there_and_back, there_and_back_whole, alone_many, speed)]
with T, Servers(["a", "b", "c", "nas"], image=T.image, work=T.work, memory={"nas": 1024, None: 3584}, qemu={"c": ["-cpu", OLDER]}) as S:
    a, b, c = S["a"], S["b"], S["c"]
    for x in (a, b, c):
        bridge(x)
    S.install(T.deb, on=[a, b, c])
    for x in (a, b, c):
        x.packages("nftables")
        x.sh("systemctl enable --now oxhive-net.service", 60)
        if not x.kvm:
            raise SystemExit(f"{x.name} has no KVM, and there is nothing to try without it")
    S.nfs(S["nas"], on=[a, b, c], name="nas")
    S.cluster(a, b, c)
    S.pair(a, b, c)
    T.run(S, a, b, c, Heard())
T.end()
