#!/usr/bin/env python3
"""The way to a node changes while the node is in a cluster of three separate servers, with protected machines on it.

    sudo packaging/trial/way_cluster.py --throwaway --image debian-13-generic-amd64.qcow2 --deb oxhive.deb [--dhcp] [--times 10] [--short] [PART...]

The servers are those of servers.py. The network between them is a bridge of Linux that speaks spanning tree: as in many
switches, a port whose card has just got light says nothing for 30 seconds. With --dhcp the address of `a` is given by a
DHCP server on that bridge. What is looked at, all the time and in the three, is which process each protected machine
is: one that was ended, or that is twice, is seen in that list.

    two      two servers and nothing protected, then something protected. It and `third` are always done, to have the cluster
    right    the second card reaches the same switch: made, confirmed and put back
    late     the same, and nobody confirms it
    wrong    the second card leads nowhere, so many times
    fallen   the same, and oxhive-vm is killed meanwhile
    lost     another server is without power
    slow     the switch takes 30 seconds, with protected machines on the node and without them
    page     the same in the page, pressed in a browser (way_page.mjs): looked at, made and not confirmed, confirmed,
             put back, both cards at once with a switch that does not speak LACP, and another server without power
    joined   both cards at once, with a group of LACP at the other end: made, each cable cut and put back in its two steps
    asking   the same with a switch that asks slowly, which goes on for a minute and a half with a card that does not speak any
             more: nobody confirms it, it is confirmed, and put back in its two steps
    pressed  what `asking` does with somebody who confirms it, in the page
    unjoined the same with a switch that does not speak it, that speaks it at one card only, and with two switches

Without parts it does the first ones, up to `slow`. The last ones, from `joined`, are apart from them: a group of LACP in a switch that waits 30 seconds
at each port would only repeat `slow`, so there the ports speak at once. `page` and `pressed` need Node 22 and Chrome, and leaves its pictures in SHOTS.

With --short the same steps are done, looking for less time after each one and with one wrong way: it is to know that the trial itself works.

Only for a computer that is thrown away after: it makes networks and changes their settings."""
import argparse, json, os, re, subprocess, sys, threading, time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "../iso")]
import lacp
import servers as v
from servers import BRIDGE, CLUSTER_PORT, NET, Servers, check, host, running, say, small_machine, until
from trial import Page

DOWN = 30
IDS = {100: "web", 101: "db"}
FOLDER = "/etc/systemd/network"
# Which process each machine is, five times a second. A folder of /proc that goes away meanwhile is not a machine.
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
    time.sleep(0.2)
"""


def ready(a):
    """The network of `a` as our installer writes it, and its page also at its own address."""
    way = f"[Match]\nPermanentMACAddress={a.mac(0)}\nType=ether\n\n[Network]\n" + ("DHCP=yes\n\n[DHCPv4]\nClientIdentifier=mac\n" if A.dhcp else f"Address={a.ip}/24\n")
    a.sh("cloud-init status --wait >/dev/null 2>&1; touch /etc/cloud/cloud-init.disabled")
    a.sh("python3 -", input="""import glob, yaml
for f in glob.glob("/etc/netplan/*.yaml"):
    d = yaml.safe_load(open(f))
    for c in ("ox0", "ox1"):
        d["network"]["ethernets"].pop(c, None)
    yaml.safe_dump(d, open(f, "w"))
""")
    a.sh(f"cat >{FOLDER}/10-oxhive.network", input=way)
    a.sh("mkdir -p /etc/systemd/system/oxhive.service.d && printf '[Service]\\nEnvironment=OXHIVE_HTTPS=[::]:8443\\n' >/etc/systemd/system/oxhive.service.d/https.conf && systemctl daemon-reload && systemctl enable oxhive-keeper")
    a.restart()
    until("the address of a", lambda: v.reaches(b, a), 90)
    until("the page of a", lambda: a.api("GET", "/modules")[0] == 200, 120)


def join(first, s):
    run = "runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster"
    invite = until("an invitation", lambda: first.sh(f"{run} invite 2>/dev/null").split()[-1], 60)
    s.sh(f"{run} join - --name {s.name} --address {s.ip}:{CLUSTER_PORT} --memory-mib {s.memory}", 90, input=invite + "\n")
    s.add_module("cluster")


def flap(card):
    """Its light goes and comes, so the switch holds that port again."""
    host("ip", "link", "set", a.taps[card], "down")
    host("ip", "link", "set", a.taps[card], "up")


def show(mode="backup"):
    if "page" not in CARD:
        r = until("the keeper tells the way", lambda: a.must("GET", "/setup")["way"], 60)
        if r["why_not"] or all(c["why_not"] for c in r["others"]):
            raise v.Failed(f"it is not offered: {r}")
        CARD["page"] = {"card": r["card"], "with": next(c["name"] for c in r["others"] if not c["why_not"])}
    return a.must("POST", "/setup/show", ask(mode))


def ask(mode):
    return {"thing": "way", "points": ["way.cards"], "cards": CARD["page"] | {"mode": mode}}


def make(c, seconds=60, mode="backup", **more):
    """What it answers, and how long it took."""
    t = time.time()
    r = a.api("POST", "/setup/make", ask(mode) | {"sum": c["sum"], "seconds": seconds, "accept": c["cluster"]["accept"]} | more, 130)
    return *r, time.time() - t


def confirm(id):
    """As a person at another computer: at the address of the node itself."""
    p = Page(a.ip, 8443, a.password)
    if not p.login(30):
        return 0, "it does not let in"
    return p.api("POST", "/setup/confirm", {"id": id})


def back(seconds=60):
    c = a.must("POST", "/setup/back/show", {"thing": "way"})
    t = time.time()
    r = a.api("POST", "/setup/back", {"thing": "way", "sum": c["sum"], "seconds": seconds, "accept": c["cluster"]["accept"]}, 130)
    return *r, time.time() - t


def files():
    return a.sh(f"ls {FOLDER} | grep -c oxhive-node; ip -br link show oxnode0 2>/dev/null; true").split()


def one():
    return a.must("GET", "/setup")["way"].get("one")


def alone():
    """Nothing of ours, and everybody sees it again."""
    until("one card again", lambda: files() == ["0"], 90)
    s.wait_cluster(*those())


def those():
    return [x for x in s if x.name in MEMBERS]


# ---- Which machine is where ----


def watch():
    for x in s:
        x.sh("cat >/root/seen.py && systemd-run -q --unit=seen python3 /root/seen.py", input=SEEN)


def seen(since):
    """Of each machine, the times that it was a process, in order: (server, process, from, to)."""
    out = {}
    for x in s:
        if not x.on:
            continue
        for l in x.sh("tail -n 20000 /root/seen").splitlines():
            t, *l = l.split()
            for id, pid in (i.split(":") for i in l):
                if float(t) >= since:
                    k = out.setdefault(int(id), {}).setdefault((x.name, pid), [float(t), 0])
                    k[1] = float(t)
    return {id: sorted(((*k, *t) for k, t in l.items()), key=lambda x: x[2:]) for id, l in out.items()}


def same(what, since):
    """No protected machine was ended, nor started twice."""
    l = seen(since)
    good = set(l) == set(IDS) and all(len(x) == 1 and x[0][0] == "a" for x in l.values())
    return check(good, f"{what}: no machine was ended, and none is twice", "" if good else l)


def once(what, since):
    """They may have changed of server, and never in two at once."""
    l = seen(since)
    good = set(l) == set(IDS) and all(x[3] < y[2] for k in l.values() for x, y in zip(k, k[1:]))
    span = lambda x: f"{x[0]} from {x[2] - since:.1f}"
    told = {IDS.get(id, id): " then ".join(f"{span(x)} to {x[3] - since:.1f} s" if n < len(k) - 1 else f"{span(x)} s on" for n, x in enumerate(k)) for id, k in l.items()}
    return check(good, f"{what}: each machine is once at every moment.", told, "" if good else l)


class Told:
    """What the other servers say of each protected machine, once a second: why a start failed is written over by what comes next."""

    def __init__(self, *those):
        self.lines, self.end = [], threading.Event()
        self.threads = [threading.Thread(target=self.look, args=(x,)) for x in those]

    def __enter__(self):
        [t.start() for t in self.threads]
        return self

    def look(self, x):
        last = {}
        while not self.end.wait(1):
            code, r = x.api("GET", "/ha", limit=5)
            for m in ((r.get("ha") or {}).get("data") or {}).get("machines", []) if code == 200 else []:
                # Without the seconds that are left, or each one would be another line.
                key = re.sub(r"\d+ s\b", "", m["text"])
                if last.get(m["id"]) != key:
                    last[m["id"]] = key
                    self.lines.append((time.time(), x.name, m["id"], m["text"]))

    def __exit__(self, *_):
        self.end.set()
        [t.join() for t in self.threads]

    def tell(self, since):
        for t, name, id, text in sorted(self.lines):
            say(f"    {t - since:5.1f} s, {name} says of {IDS.get(id, id)}: {text}")


def orders(since, *those):
    """What high availability did in each server, and how it ended. Their times are in whole seconds."""
    for x in those:
        for t in sorted(x.must("GET", "/tasks"), key=lambda t: t["started"]):
            if "high availability" in t["action"] and t["started"] >= int(since):
                ended = "not ended" if t["ended"] is None else f"{t['ended'] - since:.0f} s"
                say(f"    {t['started'] - since:3.0f} s to {ended}, {x.name}: {t['action']}, {IDS.get(t['vm'], t['vm'])}: {t['state']} {t['message'] or ''}")


def protected():
    """Those that another server could start, as high availability tells."""
    x = a.must("GET", "/ha")["ha"].get("data") or {}
    l = {m["id"]: m for m in x.get("machines", [])}
    return set(l) == set(IDS) and all(m["armed"] and m["running"] is not None and m["could_start_on"] for m in l.values()) and all(n["text"] == "it can receive machines" for n in x["nodes"]) and all(m["target"] == x["node"] for m in l.values())


def calm():
    """As it was, long enough for a server that was away to receive machines again."""
    alone()
    until("all can receive machines", protected, 900, 2)


# ---- The parts ----


def two():
    c = show()["cluster"]
    check(c["refused"] is None and c["accept"] and not c["machines"], "two servers, nothing protected: it has to be accepted", c)
    code, x, took = make(show(), accept=None)
    check(code == 409, "and without that it is not made", code, x)
    code, x, took = make(show())
    if check(code == 200 and x, f"accepted, it is made in {took:.1f} s", code, x):
        r = confirm(x["id"])
        check(r[0] == 204, "and confirmed", r)
        code, x, took = back()
        if check(code == 200 and x, f"put back in {took:.1f} s", code, x):
            r = confirm(x["id"])
            check(r[0] == 204, "and confirmed", r)
    alone()
    for x in (a, b):
        x.add_module("ha")
    for id, name in IDS.items():
        small_machine(a, id, name)
        until(f"{name} is protected", lambda: a.api("PUT", f"/ha/machines/{id}", {"order": 1})[0] == 204, 120)
    until("it is refused", lambda: show()["cluster"]["refused"], 30)
    x = show()["cluster"]
    check("third node" in x["refused"], "with something protected it is refused", x)
    code, x, _ = make(show(), accept="100,101")
    check(code == 409 and files() == ["0"], "also for whoever insists", code, x)


def third():
    join(a, c)
    MEMBERS.add("c")
    s.wait_cluster(a, b, c)
    c.add_module("ha")
    watch()
    calm()


def right():
    since, x = time.time(), show()
    g = x["cluster"]
    check(g["refused"] is None and sorted(g["machines"]) == ["db", "web"] and x["wait"] == 5, "it names the machines, and gives 5 seconds", g)
    code, said, _ = make(x, accept=None)
    check(code == 409 and "web and db would be started" in str(said), "not without accepting it", code, said)
    code, p, took = make(x)
    if code == 409 and "did not reach its cluster again" in str(p):
        # The first request for an address is lost now and then, and systemd-networkd asks again four seconds later: too late. Then all has to be as it was.
        say(f"undone after {took:.1f} s, and asked once more:", p)
        time.sleep(REST)
        same("undone in time", since)
        since = time.time()
        code, p, took = make(show())
    if check(code == 200 and p, f"accepted, and its cluster reached again in {took:.1f} s", code, p):
        r = confirm(p["id"])
        check(r[0] == 204, "confirmed at its own address", r)
        time.sleep(REST)
        same("two cards", since)
        code, p, took = back()
        if check(code == 200 and p, f"one card again, and its cluster reached in {took:.1f} s", code, p):
            r = confirm(p["id"])
            check(r[0] == 204, "confirmed", r)
        time.sleep(REST)
        same("and back", since)
    calm()


def late():
    since = time.time()
    code, p, _ = make(show(), seconds=30)
    if check(code == 200 and p, "made, and nobody confirms it", code, p):
        until("it is undone", lambda: files() == ["0"], 60)
        time.sleep(REST)
        same("undone", since)
    calm()


class Silence:
    """How long the others do not reach it, at most."""

    def __enter__(self):
        self.end, self.most = threading.Event(), 0
        self.thread = threading.Thread(target=self.look)
        self.thread.start()
        return self

    def look(self):
        last = time.time()
        while not self.end.is_set():
            if subprocess.run(["ping", "-c1", "-W1", a.ip], stdout=subprocess.DEVNULL).returncode == 0:
                last = time.time()
            self.most = max(self.most, time.time() - last)
            time.sleep(0.1)

    def __exit__(self, *_):
        self.end.set()
        self.thread.join()

    def __str__(self):
        return f"{self.most:.1f} s without being reached"


def bad(what, meanwhile=None):
    """One time with a card that leads nowhere."""
    x, since = show(), time.time()
    with Silence() as quiet:
        if meanwhile:
            threading.Thread(target=meanwhile, daemon=True).start()
        code, said, took = make(x, seconds=900)
        until("it is undone", lambda: files() == ["0"], 60)
        time.sleep(REST)
    if not meanwhile:
        check(code == 409, f"{what}: undone, and it answers after {took:.1f} s", code, said)
    return same(f"{what}, {quiet}", since)


def wrong():
    a.move_cable(1, "nowhere")
    good = 0
    for n in range(A.times):
        good += bad(f"the wrong way, time {n + 1}")
        calm()
    check(good == A.times, f"{good} of {A.times} times without ending any machine")


def fallen():
    a.move_cable(1, "nowhere")

    def fall():
        time.sleep(2)
        say("oxhive-vm is killed:", a.run("pkill -9 -x oxhive-vm; echo $?")[1].strip())
    bad("the wrong way, and oxhive-vm falls", fall)
    until("the page of a", lambda: a.api("GET", "/modules")[0] == 200, 60)
    calm()


def without_b():
    b.cut_power()
    return until("it is refused", lambda: (x := show()["cluster"])["refused"] and x, 60)


def with_b():
    b.start()
    b.sh("systemd-run -q --unit=seen python3 /root/seen.py")
    s.wait_cluster(a, b, c)
    calm()


def lost():
    x = without_b()
    check("Bring b back first" in x["refused"], "another server without power: refused", x)
    code, said, _ = make(show(), accept="100,101")
    check(code == 409 and files() == ["0"], "also for whoever insists", code, said)
    with_b()


def slow():
    a.move_cable(1, BRIDGE)
    time.sleep(DOWN + 5)
    since, x = time.time(), show()
    check(any("empty the node first" in n for n in x["cluster"]["notes"]), "it is said before", x["cluster"]["notes"])
    others = Told(b, c)
    try:
        with others:
            flap(1)
            code, said, took = make(x)
            # The first card gets light again when it comes out of the group.
            flap(0)
            check(code == 409, f"the switch takes {DOWN} s, with machines: undone in {took:.1f} s", code, said)
            until("the others start them", lambda: sum(running(o, id) for o in (b, c) for id in IDS) == len(IDS), 120)
            alone()
            time.sleep(20)
    finally:
        once("after that", since)
        others.tell(since)
        orders(since, b, c)
    # `c`, which has the disks, keeps them locked for `a` until it gives them back. Its network is there again after some 38 s, but its kernel only sends
    # what was waiting when its turn comes, near 62. Then the others have to see it soon.
    last = {IDS[id]: round(k[-1][2] - since, 1) for id, k in seen(since).items()}
    check(all(t < 75 for t in last.values()), "they run again soon after a gives their disks back, in seconds:", last)
    # One that was a process for a moment, and then had to be started again.
    if any(sum(x[3] - x[2] < 1 for x in k) for k in seen(since).values()):
        for o in (b, c):
            print(o, o.sh("tail -n 40 /var/lib/oxhive/logs/ha.log /var/lib/oxhive/logs/vm.log | sed -E 's/Password: \\S+/Password: (hidden)/'; tail -n 15 /var/lib/oxhive/vms/*/qemu.log; true", 60), flush=True)
    x = until("nothing protected runs on a", lambda: (x := show()) and not x["cluster"]["machines"] and x["cluster"]["refused"] is None and x, 300, 2)
    check(x["cluster"]["accept"] is None and x["wait"] == 75, "without machines it asks for nothing, and waits 75 seconds", x["cluster"])
    since = time.time()
    flap(1)
    code, p, took = make(x)
    if check(code == 200 and p, f"and the change is made in {took:.1f} s", code, p):
        r = confirm(p["id"])
        check(r[0] == 204, "confirmed", r)
        c0 = a.must("POST", "/setup/back/show", {"thing": "way"})
        flap(0)
        t = time.time()
        code, p = a.api("POST", "/setup/back", {"thing": "way", "sum": c0["sum"], "seconds": 60, "accept": c0["cluster"]["accept"]}, 130)
        if check(code == 200 and p, f"and put back in {time.time() - t:.1f} s", code, p):
            r = confirm(p["id"])
            check(r[0] == 204, "confirmed", r)
    alone()
    l = seen(since)
    check(all(len(k) == 1 for k in l.values()) and set(l) == set(IDS), "the machines on the other servers noticed nothing", l)


# ---- Both cards at once ----


class Wire(lacp.Switch):
    """The two cards of `a`, in groups of the switch where the others are too."""

    def __init__(self, kind, slow=False):
        show()
        self.p = None
        # Without this the ports of the switch would never follow the cards, and it would only be noticed after a cable.
        until("the node tells whether its two cards are on", lambda: len(self.inside()) == 2, 20)
        super().__init__(kind, a.taps, BRIDGE, a.mac(0), self.inside, lambda n, on: (a.put_cable if on else a.pull_cable)(n - 1), slow)

    def inside(self):
        """One connection that stays: opening one each time takes longer than what is looked at."""
        if self.p is None or self.p.poll() is not None:
            both = " ".join(f"/sys/class/net/{CARD['page'][n]}/flags" for n in ("card", "with"))
            self.p = subprocess.Popen([*a._ssh(), f"while read x; do echo $(cat {both}); done"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
        self.p.stdin.write("x\n")
        return [bool(int(f, 16) & 1) for f in self.p.stdout.readline().split()]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
        if self.p:
            self.p.kill()
            self.p.wait()
        for t in a.taps:
            host("ip", "link", "set", t, "master", BRIDGE, "up")


def told():
    return next(p for p in a.must("GET", "/setup")["points"] if p["id"] == "way.cards")


def joined():
    with Wire("lacp") as w:
        calm()
        since = time.time()
        with Silence() as quiet:
            code, p, took = make(show("lacp"), mode="lacp")
        if not check(code == 200 and p, f"both cards at once, and its cluster reached again in {took:.1f} s, {quiet}", code, p):
            time.sleep(REST)
            same("not made", since)
            return
        check(w.ports() == 2, "the switch sees the two as one", w.ports())
        r = confirm(p["id"])
        check(r[0] == 204, "confirmed at its own address", r)
        time.sleep(REST)
        same("both at once", since)
        for n in (2, 1):
            since = time.time()
            with Silence() as quiet:
                w.cable(n, False)
                time.sleep(20)
            check(w.ports() == 1 and v.reaches(b, a), f"without the cable of card {n} the other one works, {quiet}", w.ports())
            until("it is told", lambda: told()["good"] is False, 30)
            w.cable(n, True)
            until("both work at the two ends", lambda: told()["good"] and w.ports() == 2, 60)
            s.wait_cluster(a, b, c)
            same(f"the cable of card {n}", since)
        if first_step(w):
            second_step(w)
        calm()


def step(what, most=5):
    """Put back, or a part of it, and confirmed."""
    since = time.time()
    with Silence() as quiet:
        code, p, took = back()
    if not check(code == 200 and p and quiet.most < most, f"{what} in {took:.1f} s, {quiet}", code, p):
        return False
    r = confirm(p["id"])
    check(r[0] == 204, "confirmed", r)
    time.sleep(REST)
    return same(what, since)


def first_step(w):
    good = step("the second card comes out")
    return check(files()[0] == "3" and w.ports() == 1 and one()["heard"], "the first one stays in its group, and the switch works with it", files(), w.ports(), one()) and good


def out_of_the_switch(w):
    """Somebody takes the port of the card out of its group in the switch."""
    code, said = a.api("POST", "/setup/back/show", {"thing": "way"})
    check(code == 409 and "still speaks LACP" in str(said), "the group is not taken away while the switch speaks it", code, said)
    since = time.time()
    with Silence() as quiet:
        w.apart(1)
        time.sleep(20)
    check(v.reaches(b, a), f"the port of the card is out of its group in the switch, {quiet}")
    until("the node sees it", lambda: not one()["heard"], 40)
    same("the change in the switch", since)


def second_step(w):
    out_of_the_switch(w)
    step("the group is taken away")
    check(files() == ["0"], "and nothing of ours is left", files())


# What a switch that asks slowly takes to notice that a card does not speak any more, and more.
NOTICES = 120


def asking():
    with Wire("lacp", slow=True) as w:
        calm()
        since = time.time()
        with Silence() as quiet:
            code, p, took = make(show("lacp"), seconds=30, mode="lacp")
            if check(code == 200 and p, f"both cards at once, and its cluster reached again in {took:.1f} s", code, p):
                until("nobody confirms it, and it is undone", lambda: files()[0] in ("0", "3"), 60)
                time.sleep(NOTICES)
        same(f"undone by itself, {quiet}", since)
        if not check(files()[0] == "3" and w.ports() == 1, "the card of before stays in its group", files(), w.ports()):
            return calm()
        since = time.time()
        with Silence() as quiet:
            code, p, took = make(show("lacp"), mode="lacp")
        if check(code == 200 and p, f"the second one comes in again in {took:.1f} s, {quiet}", code, p):
            r = confirm(p["id"])
            check(r[0] == 204 and w.ports() == 2, "confirmed", r, w.ports())
            time.sleep(REST)
            same("the second one again", since)
            since = time.time()
            first_step(w)
            time.sleep(NOTICES)
            same("one card for as long as the switch takes", since)
        second_step(w)
        calm()


def without_machines(w):
    """Its cluster was not reached with two cards, so it is not known how long the switch makes a card wait: the node is emptied first."""
    out_of_the_switch(w)
    x = a.must("POST", "/setup/back/show", {"thing": "way"})["cluster"]
    check("was not measured" in (x["refused"] or "") and "Empty this node first" in x["refused"], "with protected machines the group is not taken away without knowing it", x)
    code, said = a.api("POST", "/setup/back", {"thing": "way", "sum": "0", "seconds": 60, "accept": "100,101"}, 130)
    check(code == 409 and files()[0] == "3", "also for whoever insists", code, said)
    for id in IDS:
        a.must("DELETE", f"/ha/machines/{id}")
    until("no machine is protected", lambda: not (x := a.must("POST", "/setup/back/show", {"thing": "way"})["cluster"])["machines"] and x["refused"] is None, 60)
    step("the group is taken away", 14)
    for id in IDS:
        until(f"{IDS[id]} is protected", lambda: a.api("PUT", f"/ha/machines/{id}", {"order": 1})[0] == 204, 120)


def unjoined():
    for kind, what in (("none", "the switch does not speak LACP"), ("one", "it speaks it only at the first card"), ("two", "each card goes to another switch")):
        with Wire(kind) as w:
            calm()
            since = time.time()
            with Silence() as quiet:
                code, said, took = make(show("lacp"), mode="lacp")
                until("it is undone", lambda: files()[0] in ("0", "3"), 60)
                time.sleep(REST)
            check(code == 409, f"{what}: undone, and it answers after {took:.1f} s", code, said)
            same(f"{what}, {quiet}", since)
            # If the switch answered at the card of before, that one goes on speaking to it.
            if check(files()[0] == ("0" if kind == "none" else "3"), f"{what}: what stays is what the switch needs", files()) and kind != "none":
                without_machines(w)
            calm()


# ---- The page ----


class Browser:
    """way_page.mjs, which does one thing each time that it is told."""

    def __enter__(self):
        env = {**os.environ, "PASSWORD": a.password, "PAGE": f"https://{a.ip}:8443", "MACHINES": json.dumps(sorted(IDS.values()))}
        self.p = subprocess.Popen(["node", f"{HERE}/way_page.mjs"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        check(self.until("READY"), "the page opens")
        return self

    def until(self, what):
        good = True
        for line in self.p.stdout:
            if line.strip() == what:
                return good
            good = good and "FAILED" not in line
            say("   page:", line.rstrip())
        raise v.Failed(f"the page ended before {what}")

    def does(self, what):
        try:
            print(what, file=self.p.stdin, flush=True)
        except BrokenPipeError:
            raise v.Failed(f"the page ended before {what}")
        return check(self.until(f"DONE {what}"), f"in the page: {what}")

    def __exit__(self, *_):
        self.p.stdin.close()
        try:
            self.p.wait(30)
        except subprocess.TimeoutExpired:
            self.p.kill()


def page():
    calm()
    since = time.time()
    with Browser() as p:
        p.does("look")
        check(files() == ["0"], "looking changes nothing", files())
        p.does("make")
        check(files()[0] != "0", "it is made", files())
        p.does("wait")
        until("it is undone", lambda: files() == ["0"], 10)
        time.sleep(REST)
        same("nobody confirmed it in the page", since)
        calm()
        since = time.time()
        p.does("make")
        p.does("keep")
        check(files()[0] != "0" and told()["good"], "made and confirmed", files(), told())
        # Longer than the time that there was to confirm it.
        time.sleep(REST if A.short else 200)
        check(files()[0] != "0", "and it stays", files())
        p.does("back")
        p.does("keep")
        check(files() == ["0"], "put back and confirmed", files())
        time.sleep(REST)
        same("changed and put back in the page", since)
        calm()
        since = time.time()
        p.does("both")
        until("it is undone", lambda: files() == ["0"], 60)
        time.sleep(REST)
        same("both at once, and the switch does not speak it", since)
        calm()
        without_b()
        p.does("refused")
        check(files() == ["0"], "and nothing changed", files())
        with_b()


def pressed():
    with Wire("lacp", slow=True) as w:
        calm()
        since = time.time()
        with Browser() as p:
            p.does("lacp")
            p.does("keep")
            check(files()[0] == "4" and w.ports() == 2, "both cards work", files(), w.ports())
            p.does("first")
            p.does("keep")
            check(files()[0] == "3" and w.ports() == 1, "one, in its group", files(), w.ports())
            p.does("alone")
            time.sleep(REST)
            same("two cards and one again in the page", since)
            out_of_the_switch(w)
            since = time.time()
            p.does("second")
            p.does("keep")
            check(files() == ["0"], "and nothing of ours is left", files())
            time.sleep(REST)
            same("the group taken away in the page", since)
        calm()


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--dhcp", action="store_true")
    p.add_argument("--times", type=int, default=10)
    p.add_argument("--short", action="store_true")
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    USUAL, APART = (right, late, wrong, fallen, lost, slow), (joined, asking, unjoined, pressed)
    PARTS = {f.__name__: f for f in (*USUAL, page, *APART)}
    p.add_argument("parts", nargs="*", metavar="PART")
    A = p.parse_args()
    # How long the machines are looked at after each change.
    REST, A.times = (5, 1) if A.short else (30, A.times)
    if unknown := set(A.parts) - set(PARTS):
        p.error(f"there is no {' nor '.join(sorted(unknown))}, only {' '.join(PARTS)}")
    TODO = [PARTS[n] for n in A.parts] or USUAL
    if set(TODO) & set(APART) and "slow" in A.parts:
        p.error("slow is with a switch that waits at each port, and those from joined with one that does not")
    CARD, MEMBERS, dhcp = {}, {"a", "b"}, None
    with Servers(["a", "b", "c"], image=A.image, cards={"a": [BRIDGE]}, memory=3584, work=A.work, qemu={"a": ["-global", "virtio-net-pci.speed=1000", "-global", "virtio-net-pci.duplex=full"]}) as s:
        a, b, c = s
        try:
            host("ip", "link", "add", "nowhere", "type", "bridge")
            host("ip", "link", "set", "nowhere", "up")
            s.bridges.append("nowhere")
            if not set(TODO) & set(APART):
                host("ip", "link", "set", BRIDGE, "type", "bridge", "stp_state", "1", "forward_delay", str(DOWN * 50))
            if A.dhcp:
                dhcp = subprocess.Popen(["dnsmasq", "--keep-in-foreground", "--conf-file=/dev/null", "--port=0", f"--interface={BRIDGE}", "--bind-interfaces", f"--dhcp-range={NET}.0,static,255.255.255.0,1h", f"--dhcp-host={a.mac(0)},{a.ip}", "--dhcp-authoritative", "--user=root", "--dhcp-option=3", "--dhcp-option=6", f"--dhcp-leasefile={A.work}/leases", f"--log-facility={A.work}/dnsmasq.log", "--log-dhcp"])
            s.install(A.deb)
            ready(a)
            say("the network of a:", a.sh("networkctl --version | head -1; . /etc/os-release; echo $PRETTY_NAME; uname -r; ip -br addr").replace("\n", " | "))
            s.cluster(a, b, modules=("cluster",))
            s.nfs(c, on=[a, b, c])
            for part in (two, third, *TODO):
                say("====", part.__name__)
                before = len(v.failed)
                try:
                    part()
                except Exception as e:
                    check(False, part.__name__, "broke:", repr(e))
                if len(v.failed) > before:
                    say(a.run(f"ls {FOLDER} /var/lib/oxhive-keeper; ip -br addr; cat /proc/net/bonding/oxnode0; journalctl -b --no-pager -o short-precise -u oxhive-keeper -u 'oxhive-keeper-undo-*' -u systemd-networkd | tail -60; tail -n 25 /var/lib/oxhive/logs/ha.log /var/lib/oxhive/logs/cluster.log")[1])
                    if part is third:
                        break
        finally:
            if dhcp:
                dhcp.terminate()
    say(f"{len(v.failed)} failed:", *(" ".join(map(str, f))[:300] for f in v.failed))
    sys.exit(bool(v.failed))
