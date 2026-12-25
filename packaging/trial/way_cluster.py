#!/usr/bin/env python3
"""The way to a node changes while the node is in a cluster of three separate servers, with protected machines on it.

    sudo packaging/trial/way_cluster.py --throwaway --image debian-13-generic-amd64.qcow2 --deb oxhive.deb [--dhcp] [--times 10]

The servers are those of servers.py. The network between them is a bridge of Linux that speaks spanning tree: as in many
switches, a port whose card has just got light says nothing for 30 seconds. With --dhcp the address of `a` is given by a
DHCP server on that bridge. What is looked at, all the time and in the three, is which process each protected machine
is: one that was ended, or that is twice, is seen in that list.

    two      two servers and nothing protected, then something protected
    right    the second card reaches the same switch: made, confirmed and put back
    late     the same, and nobody confirms it
    wrong    the second card leads nowhere, so many times
    fallen   the same, and oxhive-vm is killed meanwhile
    lost     another server is without power
    slow     the switch takes 30 seconds, with protected machines on the node and without them

Only for a computer that is thrown away after: it makes networks and changes their settings."""
import argparse, os, subprocess, sys, threading, time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "../iso")]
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


def show():
    if "page" not in CARD:
        r = until("the keeper tells the way", lambda: a.must("GET", "/setup")["way"], 60)
        if r["why_not"] or all(c["why_not"] for c in r["others"]):
            raise v.Failed(f"it is not offered: {r}")
        CARD["page"] = {"card": r["card"], "with": next(c["name"] for c in r["others"] if not c["why_not"])}
    return a.must("POST", "/setup/show", ask())


def ask():
    return {"thing": "way", "points": ["way.cards"], "cards": CARD["page"]}


def make(c, seconds=60, **more):
    """What it answers, and how long it took."""
    t = time.time()
    r = a.api("POST", "/setup/make", ask() | {"sum": c["sum"], "seconds": seconds, "accept": c["cluster"]["accept"]} | more, 130)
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
    return {id: sorted((*k, *t) for k, t in l.items()) for id, l in out.items()}


def same(what, since):
    """No protected machine was ended, nor started twice."""
    l = seen(since)
    good = set(l) == set(IDS) and all(len(x) == 1 and x[0][0] == "a" for x in l.values())
    return check(good, f"{what}: no machine was ended, and none is twice", "" if good else l)


def once(what, since):
    """They may have changed of server, and never in two at once."""
    l = seen(since)
    good = set(l) == set(IDS) and all(x[3] < y[2] for k in l.values() for x, y in zip(k, k[1:]))
    told = {IDS.get(id, id): " then ".join(f"{x[0]} until {x[3] - since:.1f} s" if n < len(k) - 1 else f"{x[0]} from {x[2] - since:.1f} s" for n, x in enumerate(k)) for id, k in l.items()}
    return check(good, f"{what}: each machine is once at every moment.", told, "" if good else l)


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
    if check(code == 200 and p, f"accepted, and its cluster reached again in {took:.1f} s", code, p):
        r = confirm(p["id"])
        check(r[0] == 204, "confirmed at its own address", r)
        time.sleep(30)
        same("two cards", since)
        code, p, took = back()
        if check(code == 200 and p, f"one card again, and its cluster reached in {took:.1f} s", code, p):
            r = confirm(p["id"])
            check(r[0] == 204, "confirmed", r)
        time.sleep(30)
        same("and back", since)
    calm()


def late():
    since = time.time()
    code, p, _ = make(show(), seconds=30)
    if check(code == 200 and p, "made, and nobody confirms it", code, p):
        until("it is undone", lambda: files() == ["0"], 60)
        time.sleep(30)
        same("undone", since)
    calm()


def silence(end, out):
    """How long the others do not reach it, at most."""
    last = time.time()
    longest = 0
    while not end.is_set():
        if subprocess.run(["ping", "-c1", "-W1", a.ip], stdout=subprocess.DEVNULL).returncode == 0:
            last = time.time()
        longest = max(longest, time.time() - last)
        time.sleep(0.1)
    out.append(longest)


def bad(what, meanwhile=None):
    """One time with a card that leads nowhere."""
    x, since, end, out = show(), time.time(), threading.Event(), []
    t = threading.Thread(target=silence, args=(end, out))
    t.start()
    if meanwhile:
        threading.Thread(target=meanwhile, daemon=True).start()
    code, said, took = make(x, seconds=900)
    try:
        until("it is undone", lambda: files() == ["0"], 60)
        time.sleep(30)
    finally:
        end.set()
        t.join()
    if not meanwhile:
        check(code == 409, f"{what}: undone, and it answers after {took:.1f} s", code, said)
    good = same(f"{what}, {out[0]:.1f} s without being reached", since)
    return good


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


def lost():
    b.cut_power()
    x = until("it is refused", lambda: (x := show()["cluster"])["refused"] and x, 60)
    check("Bring b back first" in x["refused"], "another server without power: refused", x)
    code, said, _ = make(show(), accept="100,101")
    check(code == 409 and files() == ["0"], "also for whoever insists", code, said)
    b.start()
    b.sh("systemd-run -q --unit=seen python3 /root/seen.py")
    s.wait_cluster(a, b, c)
    calm()


def slow():
    a.move_cable(1, BRIDGE)
    time.sleep(DOWN + 5)
    since, x = time.time(), show()
    check(any("empty the node first" in n for n in x["cluster"]["notes"]), "it is said before", x["cluster"]["notes"])
    flap(1)
    code, said, took = make(x)
    # The first card gets light again when it comes out of the group.
    flap(0)
    check(code == 409, f"the switch takes {DOWN} s, with machines: undone in {took:.1f} s", code, said)
    until("the others start them", lambda: sum(running(o, id) for o in (b, c) for id in IDS) == len(IDS), 120)
    alone()
    time.sleep(20)
    once("after that", since)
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


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--dhcp", action="store_true")
    p.add_argument("--times", type=int, default=10)
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    CARD, MEMBERS, dhcp = {}, {"a", "b"}, None
    with Servers(["a", "b", "c"], image=A.image, cards={"a": [BRIDGE]}, memory=3584, work=A.work) as s:
        a, b, c = s
        try:
            host("ip", "link", "add", "nowhere", "type", "bridge")
            host("ip", "link", "set", "nowhere", "up")
            s.bridges.append("nowhere")
            host("ip", "link", "set", BRIDGE, "type", "bridge", "stp_state", "1", "forward_delay", str(DOWN * 50))
            if A.dhcp:
                dhcp = subprocess.Popen(["dnsmasq", "--keep-in-foreground", "--conf-file=/dev/null", "--port=0", f"--interface={BRIDGE}", "--bind-interfaces", f"--dhcp-range={NET}.0,static,255.255.255.0,1h", f"--dhcp-host={a.mac(0)},{a.ip}", "--dhcp-authoritative", "--user=root", "--dhcp-option=3", "--dhcp-option=6", f"--dhcp-leasefile={A.work}/leases", f"--log-facility={A.work}/dnsmasq.log", "--log-dhcp"])
            s.install(A.deb)
            ready(a)
            say("the network of a:", a.sh("networkctl --version | head -1; . /etc/os-release; echo $PRETTY_NAME; uname -r; ip -br addr").replace("\n", " | "))
            s.cluster(a, b, modules=("cluster",))
            s.nfs(c, on=[a, b, c])
            for part in (two, third, right, late, wrong, fallen, lost, slow):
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
