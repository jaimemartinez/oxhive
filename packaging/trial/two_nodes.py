#!/usr/bin/env python3
"""A cluster of two separate servers with a third vote, in the drive that both share or in a witness, and what fails in it.

    sudo packaging/trial/two_nodes.py --image debian-13-generic-amd64.qcow2 --deb oxhive.deb --witness target/release/oxhive-witness [--only PART,...] [--rehearse]

`a` and `b` are the nodes. `w` is another computer, which serves the drive with NFS and runs the witness. The protected machine has no
system: it writes a record in one sector of its disk after another, with a number that it chose when it started, and before each one it
looks whether somebody wrote there already. So the disk itself tells, at the end, whether two of them were ever at once.

    alone      without a third vote: it is said, and what is lost with a node
    drive      the drive has the vote: who can have it, choosing it, and the power of each node cut
    cable      the cable between the nodes is cut, and the drive goes on
    islands    everything is cut
    undriven   the drive is cut for one node, and for both
    upkeep     the node with the machine is emptied and switched off by a person, and the other one goes on with the drive
    frozen     the node with the machine stops for a minute, and wakes up
    server     the server of the drive restarts, and loses its power
    locks      the server fails twice in a minute, and a node does not reach the drive several times: each time the drive is cured by itself,
               and a move works
    first      after three such cuts, a move that is asked for once, four times, with what the kernels and the server do meanwhile
    unlent     the same with a server that lends no files to the nodes
    lapse      the same for a node that does not reach it for longer than the server waits, or that is stopped for as long
    quiet      the server forgets the locks of a machine that writes nothing, which goes on running and is held back
    nolock     the same folder mounted by hand without locks: the second node is still refused
    witness    the vote goes to a witness: the power of each node cut, the cable, the witness off, and one that is far away
    iscsi      a drive of iSCSI with OCFS2, which both have at once: what its system does by itself when something is cut
    three      a third node comes, and leaves
"""
import re, struct, sys, threading, time

sys.dont_write_bytecode = True
import servers as v
from servers import Servers, Trial, check, host, say, small_machine, until

ID, NAME = 100, "one"
GUEST = """
.code16
start: xor %ax,%ax; mov %ax,%ds; mov %ax,%es; mov %ax,%ss; mov $0x7c00,%sp; cld; sti
       rdtsc; xor 0x46c,%eax; or $1,%al; mov %eax,id
find:  call read; cmpl $0,0x8000; je next; incl lba; jmp find
next:  call read; cmpl $0,0x8000; je free; movb $1,clash; incl lba; jmp next
free:  movl $0x5457584f,0x8000; mov id,%eax; mov %eax,0x8004; mov seq,%eax; mov %eax,0x8008
       mov clash,%al; mov %al,0x800c; mov 0x46c,%eax; mov %eax,0x8010
put:   mov $0x4300,%ax; call disk; jc put; incl seq
       mov $4,%cx
ticks: hlt; loop ticks
       call read; mov id,%eax; cmp %eax,0x8004; je mine; movb $2,clash
mine:  incl lba; jmp next
read:  mov $0x4200,%ax; call disk; jc read; ret
disk:  mov $dap,%si; mov $0x80,%dl; int $0x13; ret
.balign 4
id:    .long 0
seq:   .long 1
clash: .byte 0
dap:   .byte 16,0; .word 1; .word 0x8000,0
lba:   .long 2048; .long 0
.org 510
.word 0xaa55
"""
SEEN = r"""import glob, re, time
f = open("/root/seen", "a", buffering=1)
while True:
    t, l = time.time(), []
    for p in glob.glob("/proc/[0-9]*/cmdline"):
        try: c = open(p).read().replace("\0", " ")
        except OSError: continue
        m = re.match(r"\S*qemu-system\S* .*-name oxhive-(\d+)( |,|$)", c)
        if m: l.append(m[1] + ":" + p.split("/")[2])
    f.write(f"{t:.2f} {' '.join(sorted(l))}\n")
    time.sleep(0.1)
"""


# What the kernel and Oxhive say, with the time, and each thing once while it does not change.
SPY = r"""
import glob, os, re, subprocess, threading, time
os.system("mountpoint -q /sys/kernel/debug || mount -t debugfs none /sys/kernel/debug; mountpoint -q /sys/kernel/tracing || mount -t tracefs none /sys/kernel/tracing")
out, turn, T = open("/root/spy", "a", 1), threading.Lock(), "/sys/kernel/tracing/"
def put(*a):
    with turn: out.write(f"{time.time():.2f} {' '.join(map(str, a))}\n")
def read(f):
    try: return open(f, errors="replace").read()
    except OSError: return ""
for e in ("nfsd/nfsd_cb_", "nfsd/nfsd_deleg_", "nfsd/nfsd_stid_revoke", "nfs4/nfs4_cb_", "nfs4/nfs4_delegreturn", "nfs4/nfs4_state_mgr", "nfs4/nfs4_bind_conn", "nfs4/nfs4_setup_sequence_"):
    for g in glob.glob(T + "events/" + e + "*/enable"):
        try: open(g, "w").write("1")
        except OSError: pass
def trace():
    for l in open(T + "trace_pipe", errors="replace"): put("trace", re.sub(r"^.*?: ", "", l.strip(), count=1)[:260])
def log(f):
    p = subprocess.Popen(["tail", "-n0", "-F", f], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, errors="replace")
    for l in p.stdout: put(os.path.basename(f), l.strip()[:330])
def kernel():
    p = subprocess.Popen(["dmesg", "-W"], stdout=subprocess.PIPE, text=True, errors="replace")
    for l in p.stdout: put("dmesg", l.strip()[:200])
for f, *a in [(trace,), (kernel,)] + [(log, "/var/lib/oxhive/logs/" + n + ".log") for n in ("vm", "ha")]: threading.Thread(target=f, args=a, daemon=True).start()
was = {}
def tell(k, v):
    if was.get(k) != v:
        was[k] = v; put(k, v or "(nothing)")
while True:
    for c in glob.glob("/proc/fs/nfsd/clients/*/info"):
        t = read(c)
        tell("client " + c.split("/")[5], " | ".join(l.strip() for l in t.splitlines() if re.match(r"address|status|name|callback|admin", l)))
    # Those that wait for the server: which operation, and for what.
    wait = []
    for c in glob.glob("/sys/kernel/debug/sunrpc/rpc_clnt/*/tasks"):
        wait += [" ".join(l.split()[-4:]) for l in read(c).splitlines() if " a:" in l]
    tell("requests", "; ".join(sorted(set(wait)))[:600])
    stuck = []
    for p in glob.glob("/proc/[0-9]*/task/*/stat"):
        m = re.match(r"\d+ \((.*)\) D", read(p))
        if m: stuck.append(m[1] + ": " + " < ".join(re.sub(r"\+.*", "", l.split()[-1]) for l in read(p[:-4] + "stack").splitlines()[:9]))
    tell("waiting", "; ".join(sorted(set(stuck)))[:900])
    tell("connections", "; ".join(sorted(" ".join(l.split()) for l in subprocess.run("ss -Htn '( sport = :2049 or dport = :2049 )'", shell=True, capture_output=True, text=True).stdout.splitlines())))
    time.sleep(0.5)
"""


def data(x, path="/cluster"):
    r = x.api("GET", path, limit=8)[1]
    if isinstance(r, str) and r:
        raise v.Failed(f"{x}: {r[:200]}")
    return (r or {}).get("data") or {}


def quorum(x):
    return data(x).get("quorum") is True


def votes(*those):
    """The third vote is there, for those."""
    t = [data(x).get("third") or {} for x in those]
    return all(x.get("votes") and x.get("answers") for x in t) and all(quorum(x) for x in those)


def machine(x):
    r = x.api("GET", "/ha", limit=8)[1]["ha"]
    return next((m for m in (r.get("data") or {}).get("machines", []) if m["id"] == ID), None)


def safe():
    """It runs, with a deadline, and the other node could start it."""
    m = machine(a)
    return m and m["armed"] and m["running"] is not None and m["could_start_on"] and m


def calm(limit=600):
    try:
        return until("the machine is protected and could start on the other node", safe, limit, 1)
    except v.Failed:
        say("it is:", machine(a))
        raise


def leads(x):
    """The node that leads, as `x` sees it."""
    d = data(x)
    n = {n["id"]: n["name"] for n in d["nodes"]}.get(d["leader"])
    return next((y for y in (a, b) if y.name == n), None)


def home():
    """The node where it runs, and the other one."""
    m = calm()
    n = {x["id"]: x["name"] for x in data(a)["nodes"]}[m["target"]]
    return (a, b) if n == "a" else (b, a)


def guest(work):
    f = f"{work}/record"
    open(f + ".s", "w").write(GUEST)
    host("as", "--32", "-o", f + ".o", f + ".s")
    host("ld", "-m", "elf_i386", "-Ttext", "0x7c00", "--oformat", "binary", "-e", "start", "-o", f, f + ".o")
    return open(f, "rb").read()


def watch(*those):
    for x in those:
        if x.run("systemctl is-active seen")[0]:
            x.sh("cat >/root/seen.py && systemd-run -q --unit=seen python3 /root/seen.py", input=SEEN)


def seen(x, since):
    """The processes of the machine in that server: first and last time, from `since`."""
    out = {}
    for l in x.sh("tail -n 9000 /root/seen").splitlines():
        t, *l = l.split()
        for id, pid in (i.split(":") for i in l):
            if int(id) == ID and float(t) >= since:
                out.setdefault(pid, [float(t), 0])[1] = float(t)
    return sorted(([p, t[0] - since, t[1] - since] for p, t in out.items()), key=lambda x: x[1])


def moves(x, since, limit=300):
    """How long after `since` it began on `x`, to stay there."""
    s, took = v.runs_again(ID, x, since=since, limit=limit)
    return took


def disk():
    (d,) = home()[0].must("GET", f"/vms/{ID}")["disks"]
    return f"/srv/oxhive/nas/oxhive-disks/{d['place']['file']}"


def proof(what):
    """Read in the server of the drive while the machine runs. Each start has one run of numbers without a hole, and nobody wrote between."""
    f = disk()
    w.sh(f"qemu-img convert -U -f qcow2 -O raw {f} /root/all.raw && dd if=/root/all.raw of=/root/part.raw bs=1M skip=1 count=60 status=none", 200)
    w.get("/root/part.raw", f"{T.work}/part.raw")
    raw, runs = open(f"{T.work}/part.raw", "rb").read(), []
    for at in range(0, len(raw), 512):
        magic, id, seq, clash, ticks = struct.unpack("<IIIII", raw[at:at + 20])
        if magic != 0x5457584f:
            break
        if not runs or runs[-1][0] != id:
            runs.append([id, seq, seq, 0])
        r = runs[-1]
        # Another one that wrote in the middle would leave a hole, or come back later.
        r[3] |= clash or (seq != r[2] + 1 and seq != r[1])
        r[2] = seq
    good = runs and all(r[1] == 1 and not r[3] for r in runs) and len({r[0] for r in runs}) == len(runs)
    left = any(raw[at * 512:].strip(b"\0") for at in [sum(r[2] for r in runs)])
    check(good and not left, f"{what}: the disk has {len(runs)} starts, one after another, and nobody wrote at the same time.", " ".join(str(r[2]) for r in runs), "" if good and not left else runs)
    return len(runs)


def power(how):
    """The power of the node that has the machine, twice, so that each one is lost once. Then of the one that does not have it."""
    for turn in range(2):
        x, y = home()
        led = leads(x) is x
        since = time.time()
        x.cut_power()
        got = until(f"{y} decides alone", lambda: quorum(y) and leads(y) is y and time.time() - since, 120, 0.2)
        took = moves(y, since)
        check(took < 200, f"MEASURE {how}: {x}, which {'led' if led else 'did not lead'}, lost its power. {y} decides alone after {got:.1f} s, and the machine runs there after {took:.1f} s")
        x.start()
        until("the third vote is there for both", lambda: votes(a, b), 300, 1)
        watch(a, b)
    x, y = home()
    was = seen(x, time.time() - 2)
    y.cut_power()
    v.rest(40, 25)
    check([p for p, *_ in seen(x, time.time() - 2)] == [p for p, *_ in was] and quorum(x), f"{how}: without {y}, which had nothing, the machine of {x} goes on in the same process")
    y.start()
    until("the third vote is there for both", lambda: votes(a, b), 300, 1)
    watch(a, b)
    proof(how)


# ---- The parts ----


def alone():
    d = until("two nodes that agree", lambda: quorum(a) and quorum(b) and data(a), 120)
    check(d["voters"] == 2 and d["third"] is None and any("tolerate no failures" in x for x in d["warnings"]), "without a third vote it is said:", d["warnings"])
    offer = until("what could have the vote", lambda: (r := a.must("GET", "/cluster/vote")) and any(p["name"] == "nas" and not p["why_not"] for p in r["drives"]) and r, 90)
    check(offer["refused"] is None, "the drive of NFS is offered", offer)
    small_machine(a, ID, NAME, boots=guest(T.work))
    v.protect(a, ID)
    m = until("it is protected", lambda: (m := machine(a)) and m["armed"] and m, 60)
    check(m["undecided"], "and it is not said that it could start elsewhere", m["cannot"])
    watch(a, b)
    since = time.time()
    b.cut_power()
    end = until("the machine is ended", lambda: not v.running(a, ID) and time.time() - since, 60, 0.2)
    check(end < 30, f"MEASURE without a third vote: {b} lost its power and the machine of {a} is ended after {end:.1f} s")
    b.start()
    until("it starts again by itself", lambda: v.running(a, ID) + v.running(b, ID) == 1, 300, 1)
    until("both answer", lambda: quorum(a) and quorum(b), 120)
    watch(a, b)


def drive():
    code, x = a.api("PUT", "/cluster/vote", {"drive": "nothing"})
    check(code in (404, 409), "a drive that is not there is refused", code, x)
    # `b` has just begun, and it connects its drives after it answers.
    until("both have the drive", lambda: all(any(p["name"] == "nas" and not p["why_not"] for p in x.must("GET", "/cluster/vote")["drives"]) for x in (a, b)), 120, 1)
    began = time.time()
    a.must("PUT", "/cluster/vote", {"drive": MARK()})
    until("the drive votes", lambda: votes(a, b), 90, 0.2)
    say(f"MEASURE the drive votes {time.time() - began:.1f} s after it was chosen")
    d = data(a)
    check(d["voters"] == 3 and d["failures_tolerated"] == 1 and not d["warnings"], "three votes, one failure and no warnings", d["voters"], d["failures_tolerated"], d["warnings"])
    say("what it takes:", w.sh("du -h --apparent-size /srv/oxhive/nas/oxhive-votes/*; du -h /srv/oxhive/nas/oxhive-votes/*"))
    power("the drive votes")


def cable():
    for turn in range(2):
        x, y = home()
        # Once each: the one that has it leads, and wins, or the other one does.
        for _ in range(8):
            if leads(a) is (y if turn else x):
                break
            z = leads(a)
            # Less than what ends its machines.
            z.sh("pkill -STOP -x oxhive-cluster; sleep 7; pkill -CONT -x oxhive-cluster")
            until("the third vote is there for both", lambda: votes(a, b) and leads(a) is leads(b), 60, 1)
            calm()
        check(home()[0] is x and leads(a) is (y if turn else x), f"{x} has the machine, and {leads(a)} leads")
        since = time.time()
        s.cut_between(a, b)
        v.rest(60, 45)
        on, off = [n for n in (a, b) if quorum(n)], [n for n in (a, b) if not quorum(n)]
        check(len(on) == 1, f"with the cable cut, one decides and the other does not: {on}")
        until("the machine runs in the one that decides", lambda: v.running(on[0], ID) == 1 and v.running(off[0], ID) == 0, 200, 1)
        t = {n.name: seen(n, since) for n in (a, b)}
        if on[0] is x:
            check(len(t[x.name]) == 1 and not t[y.name], f"{x} had it and decides: the same process goes on", t)
        else:
            for z in (x, y):
                say(f"what {z} wrote:\n" + z.sh("date -u +%T; tail -n 60 /var/lib/oxhive/logs/ha.log; tail -n 15 /var/lib/oxhive/logs/vm.log | grep -av Password:"))
            check(max(p[2] for p in t[x.name]) < t[y.name][0][1], f"MEASURE {x} had it and lost: it ended at {t[x.name][-1][2]:.1f} s, and it runs in {y} from {t[y.name][-1][1]:.1f} s", t)
        s.mend_between(a, b)
        until("both decide", lambda: votes(a, b), 120, 1)
        calm()
        # A node that has just come back is given nothing for a minute, and for two if it was the second time.
        if not turn:
            v.rest(130, 130)
    proof("the cable")


def islands():
    x, y = home()
    since = time.time()
    [n.cut_wire() for n in (a, b)]
    v.rest(60, 40)
    t = {n.name: seen(n, since) for n in (a, b)}
    check(not quorum(a) and not quorum(b) and v.running(a, ID) + v.running(b, ID) == 0, "with everything cut nobody decides, and the machine is off", t)
    check(t[x.name][-1][2] < 25, f"MEASURE it was ended after {t[x.name][-1][2]:.1f} s")
    [n.mend_wire() for n in (a, b)]
    since = time.time()
    until("it runs once", lambda: v.running(a, ID) + v.running(b, ID) == 1, 300, 0.5)
    say(f"MEASURE it runs again {time.time() - since:.1f} s after the cables were put back")
    until("both decide", lambda: votes(a, b), 120, 1)
    calm()
    proof("everything cut")


def undriven():
    x, y = home()
    leases = lambda n: {l["vm"]: l["epoch"] for l in data(n)["leases"]}
    for what, cut, mend in (
        (f"{y}, which does not have the machine, without the drive", lambda: s.cut_between(y, w), lambda: s.mend_between(y, w)),
        (f"{x}, which has it, without the drive", lambda: s.cut_between(x, w), lambda: s.mend_between(x, w)),
        ("both without the drive", w.cut_wire, w.mend_wire),
    ):
        since, before = time.time(), leases(a)
        cut()
        bad = []
        while time.time() - since < v.pace(70, 45):
            bad += [n.name for n in (a, b) if not quorum(n)]
            time.sleep(1)
        warned = [any("does not answer this node" in e for e in data(n)["warnings"]) for n in (a, b)]
        check(not bad and any(warned), f"{what}: both nodes went on deciding all the time, and it is said {warned}", bad)
        check(leases(a) == before and [len(seen(n, since)) for n in (x, y)] == [1, 0], f"{what}: the machine was neither ended nor started elsewhere", leases(a), before)
        mend()
        until("the drive votes again", lambda: votes(a, b), 200, 1)
        say(f"MEASURE the drive answers both again, {time.time() - since - v.pace(70, 45):.1f} s after it was back")
        calm()
    proof("without the drive")


def upkeep():
    x, y = home()
    starts = proof("before the maintenance")
    ha = lambda: x.api("GET", "/ha", limit=8)[1]["ha"]["data"]
    me = str(ha()["node"])

    def begin():
        code, p = x.api("POST", "/ha/plan")
        if code != 200 or p["blockers"] or p["undecided"]:
            raise v.Failed(str(p))
        code, e = x.api("POST", "/ha/maintenance", {"plan": p["id"], "accept_risk": True, "accept_stops": False, "accept_power_cut": []})
        if code != 204:
            raise v.Failed(str(e))
        return p
    since = time.time()
    p = until("maintenance begins", begin, 400, 2)
    say("the plan:", [i["text"] for i in p["steps"]], p["risks"], p["warnings"])
    until("the node is empty", lambda: ha()["maintenance"][me]["phase"] == "ready", 300, 1)
    check(v.running(y, ID) == 1 and v.running(x, ID) == 0, f"MEASURE {x} is empty after {time.time() - since:.1f} s, and the machine is in {y}")
    x.shut_down()
    since = time.time()
    v.rest(75, 60)
    check(quorum(y) and [len(seen(n, since)) for n in (y,)] == [1], f"with {x} switched off, {y} decides with the drive and the machine goes on", data(y)["warnings"])
    x.start()
    until("the third vote is there for both", lambda: votes(a, b), 300, 1)
    watch(a, b)
    # Once: what comes after that is not in maintenance any more, and is refused.
    until("the end of maintenance is taken", lambda: x.api("DELETE", f"/ha/maintenance/{me}")[0] in (200, 204), 90, 1)
    until("maintenance ends", lambda: ha()["maintenance"] == {}, 90, 1)
    calm()
    check(proof("the maintenance") == starts, "and it was one machine all the time, that never started again")


def frozen():
    x, y = home()
    since = time.time()
    x.freeze()
    took = moves(y, since)
    say(f"MEASURE {x} stopped for a while, and the machine runs in {y} after {took:.1f} s")
    v.rest(max(0, 60 - (time.time() - since)), 5)
    x.thaw()
    end = time.time()
    until("the old one is ended", lambda: v.running(x, ID) == 0, 30, 0.1)
    check(time.time() - end < 10, f"MEASURE {x} woke up, and the machine that it had is seen ended {time.time() - end:.1f} s later")
    until("both decide", lambda: votes(a, b), 120, 1)
    v.rest(20, 5)
    check(v.running(y, ID) == 1 and v.running(x, ID) == 0, "and it goes on in the other one")
    # Its clock is behind the others since then.
    x.sh(f"date -s @{time.time():.0f}")
    calm()
    proof("a node that woke up")


def server():
    x, y = home()
    for what, how in (("restarts", w.restart), ("loses its power", lambda: (w.cut_power(), w.start()))):
        since = time.time()
        how()
        until("the drive votes again", lambda: votes(a, b), 400, 1)
        say(f"MEASURE the server of the drive {what}: the vote is back after {time.time() - since:.1f} s")
        check([len(seen(n, since)) for n in (x, y)] == [1, 0] and not (data(a)["third"] or {}).get("spoilt"), f"the server of the drive {what}: nothing was ended nor started, and the vote is good")
        calm()
    # And it still counts.
    since = time.time()
    x.cut_power()
    say(f"MEASURE after that, {x} loses its power and the machine runs in {y} after {moves(y, since):.1f} s")
    x.start()
    until("the drive votes", lambda: votes(a, b), 300, 1)
    watch(a, b)
    proof("the server of the drive")


def of_drive(x, name="nas"):
    """What that node says of the locks of a location, and of whatever keeps it from being used."""
    l = next(l for l in x.must("GET", "/storage") if l["name"] == name)
    return [t for t in [l["problem"], *l["warnings"]] if t and ("lock" in t or t == l["problem"])]


def forgot(x):
    return int(x.sh("dmesg | grep -c 'NFS: .* lost .* locks'; true"))


def cured(what, before, since=None):
    """By itself, for both, and then the machine goes to the other node and comes back without stopping."""
    since = since or time.time()
    try:
        until("neither node has anything to say of the drive", lambda: not of_drive(a) and not of_drive(b), 400, 2)
    finally:
        say("of the drive:", {x.name: of_drive(x) for x in (a, b)}, "and their kernels lost locks", {x.name: forgot(x) - before[x.name] for x in (a, b)})
    took = time.time() - since
    calm()
    waited = []
    starts = proof(what)
    for _ in range(2):
        x, y = home()
        there = next(n["id"] for n in data(a)["nodes"] if n["name"] == y.name)
        since = time.time()
        # What was moved a moment ago waits a little.
        went, no, flaps = False, None, 0
        while time.time() < since + 300 + flaps:
            code, said = x.api("POST", f"/ha/machines/{ID}/move", {"to": there})
            if went := code in (200, 202, 204):
                break
            said = re.sub(r"\d+ s more", "some time more", str(said))
            if said != no:
                say(f"the move to {y} is not taken:", code, no := said)
            # What these cuts do to a node: high availability leaves it alone for longer each time.
            if "times in the last hour" in said:
                flaps = 2400
            time.sleep(3)
        if not went:
            raise v.Failed(f"the move to {y} was not taken: {no}")
        # The node that is asked may still show the one before.
        time.sleep(3)
        asked = time.time()
        # Once is enough: while the server of the drive recovers, it is the move that waits.
        how = until(f"the move to {y} ends", lambda: next((w for w in [(machine(x) or {}).get("wish") or {}] if w.get("to") == there and w.get("state") in ("done", "failed")), None), 540, 1)
        say(f"the move to {y} ended {time.time() - asked + 3:.1f} s after it was asked for:", how)
        if how["state"] != "done":
            raise v.Failed(f"the move to {y} failed: {how}")
        until(f"it runs in {y}", lambda: home()[0] is y and v.running(y, ID) == 1 and v.running(x, ID) == 0, 60, 1)
        waited.append(round(time.time() - since))
    say("seconds until each move was done, with one order:", waited)
    check(proof(f"{what}, and two moves") == starts, f"MEASURE {what}: neither node said anything of the drive {took:.1f} s after it answered, and the machine went and came back without stopping")


def folder(x):
    return x.sh("cat /var/lib/oxhive/server-id.json").strip().strip('"')


def take_lock(x, y, server):
    """`x` tries the lock of the folder of `y`, as whoever makes the server choose between both."""
    code, text = x.run(f"cd / && runuser -u oxhive -- flock -n /var/lib/oxhive-shares/at/nas/oxhive-disks/{server}/lock true", 60)
    say(f"{x} tries the lock of the folder of {y}:", "it takes it" if code == 0 else "it is held", text.strip())


def locks():
    for turn in range(v.pace(3, 1)):
        n = {x.name: forgot(x) for x in (a, b)}
        w.restart()
        v.rest(20, 20)
        w.cut_power()
        w.start()
        until("the drive votes again", lambda: votes(a, b), 400, 1)
        cured(f"the server failed twice, {turn + 1}", n)
    for turn in range(v.pace(2, 1)):
        n = {x.name: forgot(x) for x in (a, b)}
        x, y = home()
        for those in ((y,), (x,), (x, y)):
            [s.cut_between(z, w) for z in those]
            v.rest(70, 70)
            [s.mend_between(z, w) for z in those]
            until("the drive votes again", lambda: votes(a, b), 200, 1)
            v.rest(15, 15)
        cured(f"three cuts of the drive, {turn + 1}", n)


def spied(x, since, until_, most=240):
    """What was seen in that server between those two moments, and what went on from before."""
    before, now = {}, []
    for l in x.sh("tail -n 30000 /root/spy").splitlines():
        t, _, l = l.partition(" ")
        if float(t) < since:
            if not l.startswith(("trace", "vm.log", "ha.log", "dmesg")):
                before[" ".join(l.split()[:2]) if l.startswith("client") else l.split()[0]] = l
        elif float(t) <= until_ and not re.match(r"connections|trace nfs4_state_mgr", l):
            now.append(f"{float(t) - since:7.2f} {l}")
    say("\n      ".join([f"{x}, before:", *before.values()]))
    say("\n      ".join([f"{x}, since the third cut ended:", *now[:most], *([f"... and {len(now) - most} more"] if len(now) > most else [])]))


def first():
    for x in s:
        x.sh("cat >/root/spy.py && systemctl stop spy 2>/dev/null; systemd-run -q --unit=spy python3 /root/spy.py", input=SPY)
    starts, all, once = proof("before the cuts"), [], 0
    for turn in range(4):
        x, y = home()
        for those in ((y,), (x,), (x, y)):
            [s.cut_between(z, w) for z in those]
            v.rest(70, 70)
            [s.mend_between(z, w) for z in those]
            mended = time.time()
            until("the drive votes again", lambda: votes(a, b), 200, 1)
            v.rest(15, 15)
        until("neither node has anything to say of the drive", lambda: not of_drive(a) and not of_drive(b), 400, 2)
        calm()
        there = next(n["id"] for n in data(a)["nodes"] if n["name"] == y.name)
        until("the move is taken", lambda: x.api("POST", f"/ha/machines/{ID}/move", {"to": there})[0] in (200, 202, 204), 900, 1)
        asked, last, how = time.time(), None, None
        while time.time() < asked + 400:
            m = until("it is told how it goes", lambda: machine(x), 60, 0.5)
            wish = m.get("wish") or {}
            now = {"state": wish.get("state"), "why": wish.get("why"), "note": m.get("note"), "waits": wish.get("waits"), "moving": m.get("moving")}
            if now != last:
                say(f"  {time.time() - asked:6.1f} s:", last := now)
            if time.time() > asked + 2 and wish.get("to") == there and wish.get("state") in ("done", "failed"):
                how = wish
                break
            time.sleep(0.3)
        took = time.time() - asked
        all.append((how or {}).get("state") or "without an end")
        once += all[-1] == "done"
        say(f"MEASURE turn {turn + 1}: the move that was asked for once, 15 s after the third cut, was {all[-1]} after {took:.1f} s", (how or {}).get("why"))
        for z in s:
            spied(z, mended, asked + took + 2)
        say(f"it was asked for {asked - mended:.1f} s after the end of the third cut")
        say("tasks:", [{k: t.get(k) for k in ("action", "started", "ended", "state", "message")} for z in (x, y) for t in z.api("GET", "/tasks")[1] if t.get("vm") == ID and (t.get("started") or 0) > asked - 5][:6])
        v.rest(60, 60)
        check(proof(f"turn {turn + 1}") == starts, "and it never started again")
    check(once == 4, "each move was made with one order", all)


def unlent():
    w.sh("sysctl -w fs.leases-enable=0")
    first()


def lapse():
    # Somebody asks for the locks meanwhile. First the node without the machine, and then the one that has it.
    for which in (1, 0):
        n, both = {x.name: forgot(x) for x in (a, b)}, home()
        z, other = both[which], both[1 - which]
        its = folder(z)
        s.cut_between(z, w)
        v.rest(110, 110)
        take_lock(other, z, its)
        v.rest(20, 20)
        s.mend_between(z, w)
        until("the drive votes again", lambda: votes(a, b), 200, 1)
        until("its kernel says that it lost them", lambda: forgot(z) > n[z.name], 200, 1)
        # Each node looks at the drive once a minute, and a machine that got an error starts again.
        since = time.time()
        v.rest(75, 75)
        cured(f"a long cut of {z}, which {'had the machine' if which == 0 else 'had nothing'}", n, since)
    for which in (1, 0):
        n, both = {x.name: forgot(x) for x in (a, b)}, home()
        z, other = both[which], both[1 - which]
        its = folder(z)
        z.freeze()
        v.rest(110, 110)
        take_lock(other, z, its)
        v.rest(20, 20)
        z.thaw()
        z.sh(f"date -s @{time.time():.0f}")
        until("the drive votes again", lambda: votes(a, b), 200, 1)
        since = time.time()
        v.rest(75, 75)
        cured(f"{z}, which {'had the machine' if which == 0 else 'had nothing'}, stopped for two minutes", n, since)


def quiet():
    x, y = home()
    n = {z.name: forgot(z) for z in (a, b)}
    # It halts and never asks for anything.
    small_machine(x, 101, "still", boots=b"\xfa\xf4\xeb\xfd".ljust(510, b"\0") + b"\x55\xaa")
    (d,) = x.must("GET", "/vms/101")["disks"]
    look = lambda: y.run(f"cd / && runuser -u oxhive -- qemu-img info /var/lib/oxhive-shares/at/nas/oxhive-disks/{d['place']['file']} 2>&1", 90)[1]
    check("Failed to get" in look(), "the other node is refused the disk of a machine that writes nothing")
    pid = x.sh("pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-101( |$)' | head -n 1")
    there = y.must("GET", "/nodes")["fingerprint"]
    asks = lambda: x.api("POST", "/vms/101/migrate/check", {"node": there, "disks": "stay"})[1]
    check(asks()["reasons"] == [], "and it could move with its disk where it is", asks()["reasons"])
    s.cut_between(x, w)
    v.rest(110, 110)
    say("without its node, the disk:", look().strip()[:200])
    v.rest(20, 20)
    s.mend_between(x, w)
    until("the kernel says that it lost them", lambda: forgot(x) > n[x.name], 200, 1)
    until("the machine is held back", lambda: x.must("GET", "/vms/101")["unlocked_in"] == "nas", 200, 1)
    v.rest(130, 130)
    m = x.must("GET", "/vms/101")
    check(m["unlocked_in"] == "nas" and x.sh("pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-101( |$)' | head -n 1") == pid, f"it goes on, {m['status']}, in the same process, and it is still held back")
    check("Failed to get" not in look(), "and the other node could open its disk, so it has no lock")
    check(any("still (101)" in t for t in of_drive(x)) and not of_drive(y), "the page of its node names it, and the location is fine for the other one", of_drive(x), of_drive(y))
    check("forgot the locks" in str(asks()["reasons"]), "it does not move without its disk", asks()["reasons"])
    # The rest of the location works.
    until("the protected machine is well", calm, 400, 1)
    small_machine(x, 102, "new", start=False)
    x.must("POST", "/vms/102/power/start")
    check(x.api("POST", "/vms/102/migrate/check", {"node": there, "disks": "stay"})[1]["reasons"] == [], "another machine started there now can move")
    x.must("POST", "/vms/102/power/stop")
    # What cures it.
    x.must("POST", "/vms/101/power/stop")
    x.must("POST", "/vms/101/power/start")
    check(x.must("GET", "/vms/101")["unlocked_in"] is None and "Failed to get" in look(), "stopped and started, its disk is locked again")
    x.must("POST", "/vms/101/migrate", {"node": there, "disks": "stay"})
    check(v.running(y, 101) == 1 and v.running(x, 101) == 0, "and it moves with its disk where it is")
    y.must("POST", "/vms/101/power/stop")
    cured("a machine that wrote nothing", n)


def nolock():
    at = "/var/lib/oxhive-shares/hand"
    w.sh(f"mkdir -p /srv/oxhive/hand && chown {a.sh('id -u oxhive')} /srv/oxhive/hand && echo '/srv/oxhive/hand {v.NET}.0/24(rw,sync,no_subtree_check)' >>/etc/exports && exportfs -ra")
    for x in (a, b):
        x.packages("nfs-common")
    for options in ("vers=3,nolock", "vers=4.2,nolock", "vers=4.2,local_lock=all"):
        for x in (a, b):
            x.sh(f"mkdir -p {at} && mount -t nfs -o {options} {w.ip}:/srv/oxhive/hand {at}")
            # As the page asks: the service may write there, also after it starts again.
            x.sh(f"mkdir -p /etc/systemd/system/oxhive.service.d && printf '[Service]\\nReadWritePaths=-{at}\\n' >/etc/systemd/system/oxhive.service.d/hand.conf && systemctl daemon-reload && systemctl restart oxhive")
        until("both answer again", lambda: votes(a, b), 200, 1)
        real = a.sh(f"grep ' {at} ' /proc/mounts")
        one, two = (x.task("POST", "/storage", {"name": "hand", "path": at}) for x in (a, b))
        added = [r[0] < 300 and (r[0] != 202 or r[1]["state"] == "ok") for r in (one, two)]
        say(f"mounted with {options}:", real, "|", one, "|", two)
        if not added[0]:
            check(False, f"the first node has a folder with {options}", one)
        elif "local_lock=none" in real:
            check(added[1], f"with {options} the kernel gives its locks to the server all the same, and the second node is let in", two)
        else:
            v.rest(130, 130)
            check(not added[1], f"with {options} the second node is refused, also after the first one looked at it several times", two, of_drive(a, "hand"))
            again = b.task("POST", "/storage", {"name": "hand", "path": at})
            check(again[0] >= 300 or again[1].get("state") == "error", "and once more", again)
        for x in (b, a):
            x.task("DELETE", "/storage/hand")
            x.sh(f"umount -l {at}")
        w.sh("rm -rf /srv/oxhive/hand/*")


def far(ms):
    """What goes to the witness takes that much more, and nothing else."""
    host("tc", "qdisc", "del", "dev", w.tap, "root", ok=False)
    if ms:
        host("tc", "qdisc", "add", "dev", w.tap, "root", "handle", "1:", "prio", "bands", "4")
        host("tc", "qdisc", "add", "dev", w.tap, "parent", "1:4", "handle", "40:", "netem", "delay", f"{ms}ms", "limit", "10000")
        host("tc", "filter", "add", "dev", w.tap, "parent", "1:", "protocol", "ip", "prio", "1", "u32", "match", "ip", "protocol", "6", "0xff", "match", "ip", "dport", "7443", "0xffff", "flowid", "1:4")


def witness():
    w.put(T.options.witness, "/usr/local/bin/oxhive-witness")
    w.put(f"{v.HERE}/../witness/oxhive-witness.service", "/etc/systemd/system/oxhive-witness.service")
    w.sh("chmod 755 /usr/local/bin/oxhive-witness && systemctl daemon-reload && systemctl enable --now oxhive-witness")
    ask = "/usr/local/bin/oxhive-witness"
    code = until("a code", lambda: next(l for l in w.sh(f"{ask} code --address {w.ip}:7443").splitlines() if l.startswith("oxhw1-")), 30)
    began = time.time()
    b.must("PUT", "/cluster/vote", {"witness": {"code": code, "name": "tiny"}})
    until("the witness votes", lambda: votes(a, b) and data(a)["third"]["kind"] == "witness", 90, 0.2)
    say(f"MEASURE the witness votes {time.time() - began:.1f} s after it was chosen, instead of the drive")
    check(w.sh("ls /srv/oxhive/nas/oxhive-votes | wc -l") == "0" and data(a)["voters"] == 3, "and the drive has nothing left of it")
    r = a.api("PUT", "/cluster/vote", {"witness": {"code": code, "name": "again"}})
    check(r[0] == 409, "the code does not work twice", r)
    say(w.sh(f"{ask} list"), "|", w.sh("systemctl show oxhive-witness -p MemoryPeak -p CPUUsageNSec"))
    power("the witness votes")
    x, y = home()
    since = time.time()
    w.sh("systemctl stop oxhive-witness")
    v.rest(45, 40)
    check(quorum(a) and quorum(b) and [len(seen(n, since)) for n in (x, y)] == [1, 0], "without the witness nothing stops")
    w.sh("systemctl start oxhive-witness")
    until("the witness votes again", lambda: votes(a, b), 60, 0.5)
    # Far away, and the drive, which is in the same server, as near as before.
    for ms in v.pace((50, 250, 500, 1000), (250,)):
        far(ms)
        v.rest(15, 15)
        calm()
        t = data(a)["third"]
        x = until("somebody leads", lambda: leads(a), 60)
        y = b if x is a else a
        since = time.time()
        x.cut_power()
        try:
            got = until(f"{y} decides alone", lambda: quorum(y) and leads(y) is y and time.time() - since, 60, 0.2)
            say(f"MEASURE a witness at {ms} ms (its last answer took {t['took_ms']} ms): {y} decides alone after {got:.1f} s")
        except v.Failed as e:
            check(ms > 500, f"a witness at {ms} ms: {y} does not get its vote", e)
        far(0)
        x.start()
        until("the witness votes", lambda: votes(a, b), 300, 1)
        watch(a, b)
        calm()
        # A machine whose nodes die one after another before it has been there for a minute is given up: it may be the cause.
        v.rest(75, 75)
    proof("the witness")


TARGET = "iqn.2024-01.com.example:trial"


def iscsi():
    """Without Oxhive in between: whether what has to be under it would let two nodes go on as with NFS."""
    w.sh(f"""modprobe -a target_core_mod target_core_file iscsi_target_mod; mount | grep -q configfs || mount -t configfs none /sys/kernel/config
truncate -s 4G /srv/lun; B=/sys/kernel/config/target; mkdir -p $B/iscsi; T=$B/iscsi/{TARGET}/tpgt_1; D=$B/core/fileio_0/lun; mkdir -p $D
echo "fd_dev_name=/srv/lun,fd_dev_size=$(stat -c %s /srv/lun)" >$D/control; echo 1 >$D/enable; mkdir -p $T/lun/lun_0; ln -s $D $T/lun/lun_0/lun
echo 0 >$T/attrib/authentication; echo 1 >$T/attrib/generate_node_acls; echo 0 >$T/attrib/demo_mode_write_protect; mkdir -p $T/np/0.0.0.0:3260; echo 1 >$T/enable""")
    conf = "cluster:\n\tnode_count = 2\n\tname = trial\n\n" + "".join(f"node:\n\tip_port = 7777\n\tip_address = {x.ip}\n\tnumber = {i}\n\tname = {x.sh('hostname')}\n\tcluster = trial\n\n" for i, x in enumerate((a, b)))
    for x in (a, b):
        x.packages("open-iscsi", "ocfs2-tools")
        x.sh("mkdir -p /etc/ocfs2 /srv/san && cat >/etc/ocfs2/cluster.conf", input=conf)
        x.sh(f"iscsiadm -m discovery -t sendtargets -p {w.ip} >/dev/null && iscsiadm -m node -T {TARGET} -p {w.ip}:3260 --login >/dev/null")
        x.sh("sed -i 's/^O2CB_ENABLED=.*/O2CB_ENABLED=true/; s/^O2CB_BOOTCLUSTER=.*/O2CB_BOOTCLUSTER=trial/' /etc/default/o2cb; systemctl restart o2cb; o2cb register-cluster trial 2>&1; true")
    dev = "/dev/disk/by-path/ip-%s:3260-iscsi-%s-lun-0" % (w.ip, TARGET)
    until("the drive of iSCSI", lambda: all(x.run(f"test -b {dev}")[0] == 0 for x in (a, b)), 60)
    a.sh(f"mkfs.ocfs2 -q -N 2 -L trial --cluster-stack=o2cb --cluster-name=trial {dev} </dev/null", 120)
    for x in (a, b):
        x.sh(f"mount -t ocfs2 {dev} /srv/san && grep ' /srv/san ' /proc/mounts", 120)
    a.sh("echo hello >/srv/san/f && for i in a b; do dd if=/dev/zero of=/srv/san/$i bs=4096 count=1 status=none; done && sync")
    check(b.sh("cat /srv/san/f") == "hello", "both nodes have the drive of iSCSI at once")
    boots = {x.name: x.sh("cat /proc/sys/kernel/random/boot_id") for x in (a, b)}
    again = lambda: [x.name for x in (a, b) if (r := x.run("cat /proc/sys/kernel/random/boot_id", 8))[0] != 0 or r[1].strip() != boots[x.name]]
    # A lock of the file, as those of QEMU, taken in one and looked for in the other.
    lock = "import fcntl,struct,time,sys; f=open('/srv/san/f','r+'); fcntl.fcntl(f, 37, struct.pack('hhqqi4x', 1, 0, 0, 0, 0)); print('taken', flush=True); time.sleep(float(sys.argv[1]))"
    a.sh(f"systemd-run -q --unit=lock python3 -c {v.shlex.quote(lock)} 60")
    time.sleep(3)
    say("a lock as that of QEMU, taken in both at once:", "yes, so it protects nothing" if b.run(f"python3 -c {v.shlex.quote(lock)} 0")[0] == 0 else "no, the other one is refused")
    s.cut_between(a, b)
    time.sleep(v.pace(90, 90))
    say("MEASURE the cable between the nodes was cut for 90 s, and the drive was well. Restarted by OCFS2:", again() or "none")
    # What a vote would do there: each one writes in its own half and reads the other's.
    for x, y in ((a, b), (b, a)):
        took = time.time()
        code, _ = x.run(f"timeout -s KILL 25 dd if=/dev/zero of=/srv/san/{x} bs=4096 count=1 oflag=direct,dsync conv=notrunc status=none && timeout -s KILL 25 dd if=/srv/san/{y} of=/dev/null bs=4096 count=1 iflag=direct status=none", 70)
        say(f"MEASURE with the cable cut, {x} writes in the drive and reads what {y} wrote:", f"in {time.time() - took:.1f} s" if code == 0 else "no, it hangs")
    s.mend_between(a, b)
    until("both are there", lambda: all(x.run("true", 8)[0] == 0 for x in (a, b)), 240)
    for x in (a, b):
        say(x, x.run("journalctl -k -b -1 --no-pager | grep -i 'o2\\|ocfs' | tail -n 6; dmesg | grep -i 'o2\\|ocfs' | tail -n 6")[1])


def three():
    most, end = [0], threading.Event()

    def count():
        while not end.wait(0.2):
            most[0] = max(most[0], data(a).get("voters") or 0)
    t = threading.Thread(target=count)
    t.start()
    x, y = home()
    since = time.time()
    run = "runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster"
    invite = until("an invitation", lambda: a.sh(f"{run} invite 2>/dev/null").split()[-1], 60)
    c.sh(f"{run} join - --name c --address {c.ip}:{v.CLUSTER_PORT} --memory-mib {c.memory}", 90, input=invite + "\n")
    c.add_module("cluster")
    until("the third node votes and the other vote rests", lambda: (d := data(a))["voters"] == 3 and (d["third"] or {}).get("rests") and quorum(c), 180, 1)
    say(f"MEASURE the third node votes instead of the witness {time.time() - since:.1f} s after it was asked in")
    c.add_module("ha")
    # It is gone for ever.
    c.cut_power()
    until("it is missed", lambda: "c" in data(a)["missing"], 60)
    a.must("DELETE", f"/cluster/nodes/{next(n['id'] for n in data(a)['nodes'] if n['name'] == 'c')}", {"name": "c", "proof": {"password": a.password}})
    until("the other vote is back", lambda: votes(a, b) and data(a)["voters"] == 3, 200, 1)
    end.set()
    t.join()
    check(most[0] == 3 and [n["name"] for n in data(a)["nodes"]] == ["a", "b"], f"never more than {most[0]} votes, and the one that left is not listed", data(a)["nodes"])
    check([len(seen(n, since)) for n in (x, y)] == [1, 0], "and the machine went on in the same process")
    since = time.time()
    x.cut_power()
    say(f"MEASURE with two again, {x} loses its power and the machine runs in {y} after {moves(y, since):.1f} s")
    x.start()
    until("the third vote is there", lambda: votes(a, b), 300, 1)
    watch(a, b)
    proof("a third node that came and left")


def MARK():
    return next(p["mark"] for p in a.must("GET", "/cluster/vote")["drives"] if p["name"] == "nas")


T = Trial(__doc__, [alone, drive, upkeep, cable, islands, undriven, frozen, server, locks, first, unlent, lapse, quiet, nolock, witness, iscsi, three], needs={f: [alone] for f in (drive,)} | {f: [alone, drive] for f in (cable, islands, undriven, upkeep, frozen, server, locks, first, unlent, lapse, quiet, witness)} | {three: [alone, drive, witness]}, minutes=110, must={"witness": "the program of the witness"})
with T, Servers(["a", "b", "w"] + (["c"] if T.wants(three) else []), image=T.image, work=T.work, memory={"w": 1024, None: 3072}) as s:
    a, b, w, *more = s
    c = more[0] if more else None
    s.install(T.deb, on=[x for x in s if x is not w])
    w.packages("nfs-kernel-server", "qemu-utils")
    for x in s:
        say(x, x.sh("uname -r; . /etc/os-release; echo $PRETTY_NAME").replace("\n", ", "))
    s.cluster(a, b)
    s.pair(a, b)
    s.nfs(w, on=[a, b])
    T.run()
T.end()
