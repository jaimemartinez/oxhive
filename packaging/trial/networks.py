#!/usr/bin/env python3
"""The networks of Oxhive between separate servers, with what is around them: switches, cables that are cut, a router that is a
machine, a node of an older version, Docker, and somebody who connects from outside.

    sudo packaging/trial/networks.py --only PART --deb DEB --image DEBIAN --inside UBUNTU [--old DEB] [--rehearse]

    cables    two cards with LACP against a switch that speaks it, each cable cut; and a switch of the node, outside Oxhive
    between   a machine that is the router of a network between nodes, and its node without power
    wide      a tunnel made by hand; large packets that do not arrive; IPv6 with little room, and a machine with NetworkManager
    away      remote access: from a place with the same addresses, with Docker on the node, and to a machine that is moved
    old       a node with a version from before names and IPv6 between nodes, which also was told in its file where to listen: --old
    cards     which machines are let in by a group: deleted, copied and made again with a number, with the other node away
    many      many machines that start at once, by hand and after a power cut

Each part has servers of its own, so they are done one at a time. What a machine reaches is asked to the machine. What Oxhive says of it
is written too, because the guide repeats it."""
import json, re, sys, threading, time

sys.dont_write_bytecode = True
import installed, servers
from inside import CALL, OBEYS, SERVES, Inside, begin, image, machine, must, task, write
from installed import check, wait
from servers import Servers, Trial, host, pace, patience, rest, together

# What `inside.py` finds wrong counts too.
servers.failed = installed.failed
RED = "10.9.0.0/24"
# What is outside of every server, in the computer that holds them.
OUTSIDE = "203.0.113.1"
OUT = f"""import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        t = ("you are " + self.client_address[0]).encode()
        self.send_response(200); self.send_header("content-length", str(len(t))); self.end_headers(); self.wfile.write(t)
    def log_message(self, *_): pass
http.server.ThreadingHTTPServer(("{OUTSIDE}", 8000), H).serve_forever()"""
MASQUERADE = """sysctl -w net.ipv4.ip_forward=1; nft add table ip way
nft 'add chain ip way out { type nat hook postrouting priority 100; }'
nft add rule ip way out ip saddr 10.9.0.0/24 ip daddr != 10.9.0.0/24 masquerade; nft list table ip way"""


def tell(what, v):
    print("     ", what + ":", v if isinstance(v, str) else json.dumps(v), flush=True)


def answers(n):
    return check(wait(lambda: n.api("GET", "/networks")[1].get("state") == "ok", 120), n.name, "its networks answer")


def ready(s, those, deb):
    s.install(deb, on=those)
    together(lambda n: n.packages("curl", "nftables", "ethtool", "tcpdump", "iputils-ping"), those)
    s.need("curl", "nft", "ethtool", "tcpdump", "ping", on=those, system=None if many in T.wanted else A.inside)
    for n in those:
        n.sh("systemctl enable --now oxhive-net")
        answers(n)


def images(*those):
    """What the machines of those servers start with."""
    together(lambda n: image(n, A.inside, OBEYS, f"{A.work}/image-{n.name}"), those)


def named(network, addresses=(), any_address=False):
    return {"mode": "named", "network": network, "addresses": list(addresses), "any_address": any_address, "dhcp_server": False}


def data(n):
    return n.api("GET", "/networks")[1]["data"]


def change(n, f, good=True):
    """As the page does: what there is, changed, looked at and kept. Gives what it says if it is not accepted."""
    v = data(n)
    i = v["intent"]
    f(i, v["node"])
    p = n.api("POST", "/networks/preview", {"revision": v["revision"], "intent": i})[1]
    tell("before doing it", {k: p[k] for k in ("error", "steps", "warnings", "risks") if p.get(k)} if isinstance(p, dict) else p)
    e = task(n, "PUT", "/networks", {"revision": v["revision"], "intent": i, "accept_risk": True})
    if good:
        must(e)
    if pending := data(n).get("pending"):
        must(task(n, "POST", "/networks/confirm", {"id": pending["id"]}))
    return e


def local(name, cidr, **more):
    return lambda i, node: i["networks"].append({"name": name, "kind": {"local": {"node": node}}, "cidrs": [cidr], "dhcp": {"names": True}, **more})


# Entries of netplan that are for every card with a name like theirs: some systems come with one for `en*`.
PATTERNS = """import glob, yaml
for f in glob.glob("/etc/netplan/*.yaml"):
    for name, e in ((yaml.safe_load(open(f)) or {}).get("network", {}).get("ethernets") or {}).items():
        if "*" in str((e.get("match") or {}).get("name", "")): print(name)"""


def keeper(n, card):
    return next((c.get("keeper") for c in data(n)["interfaces"] if c["name"] == card), None)


def take_out(n, *cards):
    """Cards that netplan keeps are taken out of its files as the guide says: written, tried, and accepted with Enter while the way in
    still works. The node goes in by other cards, which have entries of their own."""
    tell("who keeps them", {c: keeper(n, c) for c in cards})
    leave_alone(n, *cards)
    check(wait(lambda: not any(keeper(n, c) for c in cards), 60), "nobody keeps them now:", {c: keeper(n, c) for c in cards})


def leave_alone(n, *cards):
    """The part of netplan. A server without Oxhive needs it too, if its cards are joined by hand: the network of systemd puts back
    whatever is done to those that it keeps."""
    tell("netplan, before", "\n" + n.sh("netplan get"))
    for e in [*cards, *n.sh("python3 -", input=PATTERNS).split()]:
        n.sh(f"netplan set ethernets.{e}=null")
    tell("netplan, after", "\n" + n.sh("netplan get"))
    code, text = n.run("(sleep 8; echo) | script -qec 'netplan try --timeout 60' /dev/null", 120)
    check(code == 0 and "accepted" in text, "`netplan try` is accepted:", text.replace("\r", "\n").strip()[-300:])


def cable(name, card, cidr):
    return lambda i, node: i["networks"].append({"name": name, "kind": {"vlan": {"vlan": None, "interfaces": {node: card}}}, "cidrs": [cidr]})


def rules(groups, rules):
    def f(i, _):
        i["groups"] = [{"name": k, "vms": v} for k, v in groups.items()]
        i["rules"] = rules
    return f


def shared(n):
    return (n.api("GET", "/networks/shared")[1].get("networks") or [{}])[0]


def join(a, b, **more):
    """A network between two nodes, accepted. Gives what the first one says, if it does not let."""
    prints = [n.api("GET", "/nodes")[1]["fingerprint"] for n in (a, b)]
    e = task(a, "POST", "/networks/shared", {"name": "red", "cidr": RED, "members": prints, "shares": 4, **more})
    if e:
        return e
    check(wait(lambda: shared(b).get("accepted") is False, 60), "the other server is asked")
    must(task(b, "POST", f"/networks/shared/{shared(b)['id']}/accept"))
    check(wait(lambda: all(contact(n).get("connected") for n in (a, b)), 90), "both have the network, and hear each other")


def linked(a, b, **more):
    """The same with two nodes that have just been linked: it says that it has to wait until the other one is heard."""
    said = []

    def joined():
        e = join(a, b, **more)
        if e and "until it is heard" not in e:
            raise SystemExit(e)
        said.append(e)
        return not e
    check(wait(joined, 90), "the network with names is made", f"after being told {len(said) - 1} times to wait:" if said[1:] else "at once", said[0] or "")


def contact(n):
    return next((m["contact"] or {} for m in shared(n).get("members", []) if not m["me"]), {})


def edit(n, **change):
    v = shared(n)
    d = v["definition"]
    now = {"gateway": d["gateway"], "dns": d["dns"], "members": [m["fingerprint"] for m in d["members"]], "groups": d["groups"], "rules": d["rules"]}
    return task(n, "PUT", f"/networks/shared/{v['id']}", {"revision": v["revision"], "change": {**now, **change}})


class Guest(Inside):
    """With the cards that are said, after the one that is only for the orders."""

    def __init__(self, a, id, name, *cards):
        self.a, self.id, self.name = a, id, name
        machine(a, id, name, [{"mode": "user", "forwards": [{"host": 20000 + id, "guest": 99}]}, *cards])

    def macs(self):
        return self.a.api("GET", f"/vms/{self.id}")[1]["macs"]

    def ready(self):
        return super().ready(patience(300))

    def begins(self):
        self.start()
        if not check(self.ready(), self.name, "has started"):
            print(self.a.run("tail -n 60 /var/lib/oxhive/logs/vm.log")[1])
            raise SystemExit("it cannot go on")
        return self

    def up(self):
        self.begins().serve()
        return self

    def card(self, n):
        return f"$(basename $(dirname $(grep -il {self.macs()[n]} /sys/class/net/*/address)))"

    def address(self, n, ip):
        text = self.run(f"c={self.card(n)}; ip link set $c up; ip addr flush dev $c; ip addr add {ip}/24 dev $c; ip -br addr")[1]
        check(ip in text, self.name, text.replace("\n", " "))

    def pings(self, ip):
        return self.run(f"ping -c 2 -W 2 {ip}")[0] == 0

    def stop(self):
        must(task(self.a, "POST", f"/vms/{self.id}/power/stop"))


# ---- Cables ----

def cables(s):
    a, switch, office = s
    ready(s, [a], A.deb)
    for n, cards in ((switch, ("ox1", "ox2", "ox3")), (office, ("ox1",))):
        n.packages("ethtool", "iputils-ping")
        leave_alone(n, *cards)
    # Virtual cards do not say how fast they are, and LACP does not join those that do not say it.
    fast = lambda n: n.sh("for c in ox1 ox2; do ip link set $c up; ethtool -s $c speed 1000 duplex full; done")
    for n in (a, switch):
        fast(n)
        # What two devices at the ends of a cable say to each other is only passed on by a bridge if it is told to.
        for tap in n.taps[1:3]:
            host("sh", "-c", f"echo 4 >/sys/class/net/{tap}/brport/group_fwd_mask")
    switch.sh("ip link add sw type bridge; ip link set sw up; for c in ox1 ox2 ox3; do ip link set $c up master sw; done")
    office.sh("ip link set ox1 up; ip addr add 192.0.2.50/24 dev ox1")

    print("--- a group with LACP, and the switch without it")

    def group(i, node):
        i["bonds"] = [{"node": node, "name": "main", "cards": ["ox1", "ox2"], "mode": "lacp"}]
        cable("office", "oxn-main", "192.0.2.0/24")(i, node)
    e = change(a, group, good=False)
    check(e and "kept by netplan" in e, "cards that netplan keeps are not put in a group:", e)
    take_out(a, "ox1", "ox2", "ox3")
    a.restart()
    answers(a)
    check(not any(keeper(a, c) for c in ("ox1", "ox2", "ox3")), "nor after the node starts again, with the same names:", sorted(c["name"] for c in data(a)["interfaces"]))
    fast(a)
    change(a, group)
    state = lambda: data(a)["interfaces"]
    said = lambda: [p for c in state() for p in c["problems"]]
    working = lambda: sorted(c["name"] for c in state() if ((c.get("facts") or {}).get("member") or {}).get("working"))
    check(wait(lambda: any("does not answer to LACP" in p for p in said()), 90), "it says that the switch does not answer to LACP:", said(), "and these work:", working())
    print("--- and with it")
    switch.sh("""for c in ox1 ox2; do ip link set $c nomaster; ip link set $c down; done
ip link add agg type bond mode 802.3ad miimon 100 lacp_rate fast
for c in ox1 ox2; do ip link set $c master agg; done; ip link set agg up; ip link set agg master sw""")
    check(switch.sh("ls /sys/class/net/agg/ | grep -c ^lower_") == "2", "the switch has its two ports in the group")
    check(wait(lambda: working() == ["ox1", "ox2"], 90), "both cards work:", working(), said())
    tell("the kernel", a.sh("grep -E 'Mode|Partner Mac|Aggregator ID|MII Status|Number of ports' /proc/net/bonding/oxn-main"))
    images(a)
    web = Guest(a, 100, "web", named("office", ["192.0.2.20"])).up()
    change(a, rules({"web": ["vm-100"]}, [{"name": "ping", "from": {"cidr": "192.0.2.0/24"}, "to": "web", "services": ["icmp"]}]))
    check(wait(lambda: web.pings("192.0.2.50"), 30), "a machine reaches the office")
    print("--- each cable pulled, at the node and at the switch")
    office.sh("nohup ping -i 0.2 -W 1 192.0.2.20 >/root/p 2>&1 & sleep 2")
    for card in (1, 2):
        for at, n in (("node", a), ("switch", switch)):
            n.pull_cable(card)
            time.sleep(6)
            check(working() == [f"ox{3 - card}"], f"cable {card} pulled at the {at}: the other one works:", working(), said())
            check(web.pings("192.0.2.50"), "and the machine reaches the office")
            n.put_cable(card)
            check(wait(lambda: working() == ["ox1", "ox2"], 60), "with it again, both:", working())
            time.sleep(3)
    office.sh("pkill -INT ping; sleep 1")
    sent, came = map(int, re.search(r"(\d+) packets transmitted, (\d+) received", office.sh("tail -n 4 /root/p")).groups())
    check(sent > 100 and came >= sent * 0.9, f"of a ping five times each second, {came} of {sent} were answered")
    for card in (1, 2):
        a.pull_cable(card)
    check(wait(lambda: any("None of its cards has a link" in p for p in said()), 30), "without both, it says so:", said())
    for card in (1, 2):
        a.put_cable(card)
    check(wait(lambda: web.pings("192.0.2.50"), 60), "and it comes back")

    print("--- a switch of the node, outside Oxhive")
    a.sh("ip link add br0 type bridge; ip link set br0 up; ip link set ox3 up master br0")
    web.stop()
    v = a.api("GET", "/vms/100")[1]["settings"]
    start = lambda: task(a, "POST", "/vms/100/power/start")
    made = lambda: [c for c in a.sh("ls /sys/class/net").split() if c.startswith("oxe")]
    # Its address and its size are of whoever made it, and what is joined to it must not change them.
    bridge = lambda: a.sh("cat /sys/class/net/br0/address /sys/class/net/br0/mtu").split()
    v["networks"] = [v["networks"][0], {"mode": "bridge", "bridge": "br9"}]
    must(task(a, "PUT", "/vms/100", v))
    e = start()
    check(e and "br9" in e and not made(), "with one that is not there, the start says which one:", e)
    v["networks"][1]["bridge"] = "br0"
    must(task(a, "PUT", "/vms/100", v))
    was = bridge()
    e = start()
    if check(not e, "the machine starts on a switch of the node", e or "") and check(web.ready(), "and its system too"):
        web.address(1, "192.0.2.21")
        check(wait(lambda: web.pings("192.0.2.50"), 30), "it reaches the office")
        check(office.run("ping -c 2 -W 2 192.0.2.21")[0] == 0, "and the office reaches it, without any rule")
        code, way = a.api("POST", "/networks/explain", {"from": "192.0.2.50", "to": "vm-100", "service": "icmp"})
        tell(f"what Oxhive says of that way ({code})", way)
        check(bridge() == was, "the switch of the node is as it was:", was, bridge(), made())
        web.stop()
        check(wait(lambda: not made(), 90), "with the machine off, its interface is gone:", made())


# ---- Between nodes ----

PING = {"name": "ping", "from": {"group": "near"}, "to": "db", "services": ["icmp", "tcp/5432"]}


# The way out to the Internet of a machine by the card of the orders, which nobody else gives it.
WAY_OUT = """ip route replace default via 10.0.2.2; rm -f /etc/resolv.conf; echo 'nameserver 10.0.2.3' >/etc/resolv.conf"""


def pair_of(b):
    those = Guest(b, 200, "db", named("red")), Guest(b, 201, "near", named("red"))
    begin(those)
    return those


def group(*m):
    return [{"name": n, "macs": [g.macs()[c]]} for n, g, c in m]


def by_dhcp(g, how):
    """Its card on the network between nodes, with the network of systemd. The address that the kernel gave itself stays: it gives it only
    when a card is turned on, and without it there is no IPv6."""
    return g.run(f"""systemctl start systemd-networkd; c={g.card(1)}; ip -4 addr flush dev $c; mkdir -p /run/systemd/network
printf '[Match]\\nName=%s\\n[Network]\\nDHCP={how}\\n[DHCPv4]\\nRouteMetric=50\\n' $c >/run/systemd/network/05-red.network
networkctl reload; networkctl reconfigure $c; sleep 8; ip -br -4 addr; ip route""", 40)[1]


def between(s):
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    images(a, b)
    linked(a, b, names=True, dns=[], gateway=None)
    print("--- the router of the network is a machine")
    host("ip", "addr", "add", f"{OUTSIDE}/24", "dev", "outside")
    threading.Thread(target=host, args=("python3", "-c", OUT), kwargs={"ok": False}, daemon=True).start()
    take_out(a, "ox1")
    change(a, cable("office", "ox1", "203.0.113.0/24"))
    router = Guest(a, 100, "router", named("office", ["203.0.113.20"]), named("red", ["10.9.0.60"], any_address=True)).begins()
    db, near = pair_of(b)

    def turn_on():
        router.address(1, "203.0.113.20")
        router.address(2, "10.9.0.60")
        text = router.run("which nft >/dev/null || (apt-get update -q; apt-get install -qy nftables)\n" + MASQUERADE, 125)[1]
        check("masquerade" in text, "the router is ready", "" if "masquerade" in text else text[-600:])
    turn_on()
    e = edit(a, gateway="10.9.0.254")
    check(e, "the last address cannot be the router:", e)
    groups = group(("router", router, 2), ("db", db, 1), ("near", near, 1))
    must(edit(a, gateway="10.9.0.60", groups=groups, rules=[PING]))
    db.run(f"ip route add 203.0.113.0/24 via 10.9.0.60 dev {db.card(1)}")
    out = lambda: db.run(f"curl -sS -m 5 http://{OUTSIDE}:8000/", 20)
    time.sleep(5)
    r = out()
    check(r[0] != 0, "without a rule nobody goes out by it:", r[1].strip())
    must(edit(a, rules=[PING, {"name": "way-out", "from": {"cidr": RED}, "to": "router", "services": ["tcp/1-65535", "udp/1-65535", "icmp"]}]))
    check(wait(lambda: out()[1].strip() == "you are 203.0.113.20", 40), "with a rule it goes out, and outside it is seen as the router:", out()[1].strip())
    text = by_dhcp(near, "ipv4")
    check("via 10.9.0.60" in text, "a machine is told of the router by its node:", text)

    print("--- the node of the router loses its power")
    a.cut_power()
    check(wait(lambda: out()[0] != 0, 20), "nobody goes out")
    check(near.pings(db.ip) and near.call(db, "tcp", 5432), "and the machines of the other node go on talking")
    check(wait(lambda: contact(b).get("connected") is False, 90), "the other node says that it does not hear it")
    a.start()
    if not check(router.ready(), "the node is back, and its router starts by itself"):
        raise SystemExit("it cannot go on")
    turn_on()
    check(wait(lambda: out()[0] == 0, 120), "and the machines go out again:", out()[1].strip())


def wide(s):
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    images(a, b)
    linked(a, b, names=True, dns=[], gateway=None)
    db, near = pair_of(b)
    groups = group(("db", db, 1), ("near", near, 1))
    must(edit(a, groups=groups, rules=[PING]))
    check(wait(lambda: near.pings(db.ip), 40), "machines of the network reach each other")
    # It is for later. What it needs is brought meanwhile.
    manager = Guest(b, 202, "manager", named("red")).begins()
    manager.run(f"{WAY_OUT}; setsid bash -c 'apt-get update -q; DEBIAN_FRONTEND=noninteractive apt-get install -qy network-manager; echo $? >/root/done' >/root/apt.log 2>&1 &")

    print("--- a tunnel made by hand")
    for n in (a, b):
        def hand(i, node):
            i["nodes"] = [{"name": x.name, "ip": x.ip, "mtu": 1500} for x in (a, b)]
            i["networks"].append({"name": "hand", "kind": {"vxlan": {"vni": 77, "nodes": [a.name, b.name]}}, "cidrs": ["10.87.0.0/24"]})
        change(n, hand)
    begin([one := Guest(a, 300, "one", named("hand", ["10.87.0.1"])), two := Guest(b, 301, "two", named("hand", ["10.87.0.2"]))])
    for n, vm in ((a, "vm-300"), (b, "vm-301")):
        def allow(i, _):
            i["groups"].append({"name": "tunnel", "vms": [vm]})
            i["rules"].append({"name": "hand", "from": {"cidr": "10.87.0.0/24"}, "to": "tunnel", "services": ["icmp", "tcp/5432"]})
        change(n, allow)
    check(wait(lambda: one.pings(two.ip), 30) and one.call(two, "tcp", 5432) and two.call(one, "tcp", 5432), "machines of two nodes reach each other")
    check(not one.call(two, "tcp", 5433), "and only as the rules say")
    two.run(f"setsid ping -c 8 {one.ip} >/dev/null 2>&1 &")
    seen = a.run("timeout 6 tcpdump -c 2 -nni ox0 udp port 14789 2>/dev/null", 20)[1]
    check("14789" in seen, "it goes by the port 14789:", seen)
    one.stop()
    two.stop()

    print("--- large packets do not arrive")
    check(wait(lambda: contact(b).get("large") is True, 90), "before, they do")
    host("nft", "-f", "-", input=f'table bridge narrow {{ chain f {{ type filter hook forward priority 10; oifname {{ "{a.tap}", "{b.tap}" }} meta length > 1400 drop; }}; }}\n')
    since = time.time()
    check(wait(lambda: contact(b).get("large") is False, 180), f"it is said after {time.time() - since:.0f} s:", contact(b))
    check(near.pings(db.ip), "and what is small goes on")
    host("nft", "delete", "table", "bridge", "narrow")
    check(wait(lambda: contact(b).get("large") is True, 180), "and with the way as before, it is said no more")

    print("--- IPv6")
    must(edit(a, ipv6="auto"))
    block = shared(a)["definition"]["ipv6"]
    tell("the block", block)
    six = lambda m: next(iter(re.findall(rf"({block.split('::')[0]}:[0-9a-f:]+)/128", m.run("ip -6 -o addr")[1])), None)
    by_dhcp(near, "yes")
    if not check(wait(lambda: six(near), 120), "a machine with the network of systemd has its address:", near.run("ip -6 -br addr")[1]):
        print(near.run("networkctl status --no-pager -n 30 " + near.card(1))[1])
    ended = wait(lambda: manager.run("cat /root/done 2>/dev/null")[1].strip(), patience(600))
    if ended != "0":
        raise SystemExit("NetworkManager is not installed in the machine: " + manager.run("tail -n 30 /root/apt.log")[1])
    write_plan = f"""cat >/etc/netplan/90-red.yaml <<'END'
network:
  version: 2
  ethernets:
    red:
      renderer: NetworkManager
      match: {{macaddress: "{manager.macs()[1]}"}}
      dhcp4: true
      dhcp4-overrides: {{route-metric: 700}}
      dhcp6: true
END
chmod 600 /etc/netplan/90-red.yaml; setsid netplan apply >/root/plan.log 2>&1 & sleep 15"""
    manager.run(write_plan, 40)
    got = wait(lambda: six(manager), 120)
    check(got, "with NetworkManager it has its address of IPv6 too:", manager.run("nmcli device; ip -br addr; cat /root/plan.log")[1])
    there = six(near)
    if got and there:
        must(edit(a, groups=[*groups, *group(("manager", manager, 1))], rules=[{"name": "six", "from": {"group": "manager"}, "to": "near", "services": ["icmp", "tcp/22"]}]))
        reach = lambda g, ip: g.run(f"ping -6 -c 2 -W 2 {ip}")[0] == 0
        check(wait(lambda: reach(manager, there), 40), "and reaches another machine by it")
        check(not reach(near, got), "which does not reach it without a rule")

    print("--- IPv6 with little room")
    must(edit(a, ipv6="off"))
    for n in (a, b):
        n.sh("ip link set ox0 mtu 1300")
    time.sleep(20)
    tell("the network, on cards of 1300", [{k: shared(n)["definition"].get(k) for k in ("mtu", "ipv6")} for n in (a, b)])
    tell("IPv6 on it", edit(a, ipv6="auto") or "accepted")
    e = change(a, local("small", "10.66.0.0/24", mtu=1200, ipv6={"cidr": "2001:db8:66::/64"}), good=False)
    check(e and "1280" in e, "a network with IPv6 and less than 1280 is not accepted:", e)
    tell("what the page has to say", [shared(n).get("problems") for n in (a, b)])


# ---- From outside ----

def device(n, at):
    """Somebody adds a device, and it connects with the programs of WireGuard: what they say."""
    public = at.sh("umask 77; wg genkey >/root/key; wg pubkey </root/key")
    s, d = n.api("POST", "/account/devices", {"name": "Laptop", "key": public, "proof": {"password": n.password}})
    if not check(s < 300, "a device is added", s, "" if s < 300 else d):
        raise SystemExit("it cannot go on")
    # The same file that the page makes.
    write(at, "/etc/wireguard/ox.conf", f"""[Interface]
PrivateKey = {at.sh("cat /root/key")}
Address = {d['address']}/32

[Peer]
PublicKey = {d['server']}
Endpoint = {d['endpoint']}
AllowedIPs = {", ".join(sorted({c for l in d['networks'].values() for c in l}))}
PersistentKeepalive = 25
""", 600)
    code, text = at.run("wg-quick up ox")
    check(code == 0, "WireGuard begins:", text)


def away(s):
    a, b, home = s
    ready(s, [a, b], A.deb)
    home.packages("wireguard-tools", "iputils-ping")
    s.pair(a, b)
    images(a)
    for n in (a, b):
        change(n, local("inside", "10.87.40.0/24", door="10.87.40.252"))
    begin([web := Guest(a, 100, "web", named("inside")), two := Guest(a, 101, "two", named("inside"))])
    change(a, rules({"all": ["vm-100", "vm-101"]}, [{"name": "ping", "from": {"group": "all"}, "to": "all", "services": ["icmp"]}]))
    check(wait(lambda: two.pings(web.ip), 20), "machines of the network reach each other")
    turn_on = lambda n: must(task(n, "PUT", "/vpn/settings", {"on": True, "address": n.ip, "port": 14794, "range": "10.213.0.0/20"}))
    turn_on(a)
    device(a, home)

    def reaches():
        return home.run(f"ping -c 1 -W 2 {web.ip}", 10)[0] == 0 and "hello" in home.run(f"timeout 4 bash -c 'exec 3<>/dev/tcp/{web.ip}/5432; head -c 6 <&3'", 10)[1]
    check(wait(reaches, 40), "the machine is reached from outside")

    print("--- from a place with the same addresses")
    home.sh("wg-quick down ox; ip link set ox1 up; ip addr add 10.87.40.7/24 dev ox1")
    code, text = home.run("wg-quick up ox")
    tell(f"its program, which ended with {code}", text)
    check(not reaches(), "it does not arrive:", home.run(f"ip route get {web.ip}")[1])
    tell("what the page has of the device", a.api("GET", "/vpn")[1].get("devices"))
    home.run("wg-quick down ox; ip addr flush dev ox1; ip link set ox1 down")
    home.sh("wg-quick up ox")
    check(wait(reaches, 40), "and from another place it does")

    print("--- Docker on the node")
    says = lambda: {k: data(a).get(k) for k in ("warnings", "problems", "crossing")}
    tell("before", says())
    a.packages("docker.io")
    tell("Docker", a.sh("systemctl enable --now docker >/dev/null 2>&1; sleep 8; docker info --format '{{.ServerVersion}}'; sysctl net.ipv4.ip_forward; iptables -S FORWARD | head -3; sysctl net.bridge.bridge-nf-call-iptables 2>&1"))
    tell("after", says())
    both = lambda: {"between machines": two.pings(web.ip), "from outside": bool(wait(reaches, 25))}

    def let_through(when):
        """What it stops is told, and with a line for each thing it arrives. Oxhive never touches the rules of another."""
        got = both()
        tell(when, got)
        if all(got.values()):
            return
        v = says()
        check(v["warnings"] or v["crossing"], "Oxhive says that something else is in the way:", v)
        lines = (v["crossing"] or {}).get("lines") or [f"iptables -I DOCKER-USER {x} -j ACCEPT" for x in ("-i oxw-door", "-o oxw-door", "-i oxb-+ -o oxb-+")]
        for l in lines:
            a.sh(l.removeprefix("sudo "))
        got = both()
        check(all(got.values()), "with these lines both arrive:", lines, got)
    let_through("with Docker")
    a.restart()
    answers(a)
    check(web.ready() and two.ready(), "the node starts again with Docker, and its machines")
    let_through("after the node starts again")
    a.sh("systemctl disable --now docker docker.socket; iptables -P FORWARD ACCEPT; iptables -F FORWARD")
    check(wait(reaches, 40), "with Docker off and what it left taken out, it arrives")

    print("--- the machine is moved to the other node")
    two.stop()
    there = b.api("GET", "/nodes")[1]["fingerprint"]
    tell("before moving it", a.api("POST", "/vms/100/migrate/check", {"node": there, "location": None})[1])
    must(task(a, "POST", "/vms/100/migrate", {"node": there, "location": None}, 900))
    web.a = b
    check(web.ready(), "it goes on there")
    check(not reaches(), "the device does not reach it any more")
    tell("what the first node has", {k: v for k, v in a.api("GET", "/vpn")[1].items() if k not in ("devices", "key", "server")})
    turn_on(b)
    home.sh("wg-quick down ox")
    device(b, home)
    ips = next(p for p in data(b)["ports"] if p["vm"] == "vm-100")["ips"]
    tell("its address before and after", [web.ip, ips])
    if web.ip not in ips:
        web.serve()
    check(wait(reaches, 40), "with remote access on the other node, and the device added there, it does")


# ---- An older version ----

# From one machine to another, until it is told that it is enough: a connection that stays open, and a new one four times a second. It writes
# the longest that no new one could be made, when, and what became of the first.
WATCHES = r"""import json, os, socket, sys, threading, time
at, began = (sys.argv[1], 5432), time.time()
said = {"new": 0, "gap": 0, "gap_at": 0, "held": "never opened"}
def held():
    try:
        s = socket.create_connection(at, 5); s.settimeout(60); s.recv(99)
        said["held"] = "open"
        while True:
            s.sendall(b"x")
            if not s.recv(99): raise OSError("the other side closed it")
            time.sleep(0.25)
    except OSError as e: said["held"] = f"cut after {time.time() - began:.0f} s: {e!r}"
threading.Thread(target=held, daemon=True).start()
last = began
def gap():
    now = time.time()
    if now - last > said["gap"]: said.update(gap=now - last, gap_at=last)
while not os.path.exists("/root/enough"):
    try:
        with socket.create_connection(at, 1) as s:
            s.settimeout(1); assert s.recv(9)
        gap(); last = time.time(); said["new"] += 1
    except (OSError, AssertionError): pass
    time.sleep(0.25)
gap()
open("/root/watched.new", "w").write(json.dumps(said)); os.rename("/root/watched.new", "/root/watched")
"""


def old(s):
    a, b = s
    ready(s, [a], A.deb)
    ready(s, [b], A.old)
    # That version had no button for it. Its page said to write this in its file.
    b.sh(r"""sed -i '/^command = "oxhive-vm"$/,/^args/s/^args = \["serve"\]$/args = ["serve", "--node-listen", "0.0.0.0:8445"]/' /etc/oxhive/oxhive.toml
grep -q node-listen /etc/oxhive/oxhive.toml && systemctl restart oxhive""")
    check(wait(lambda: (v := b.api("GET", "/nodes"))[0] == 200 and v[1].get("listen"), 90), "the older one lets others reach it, as its page said")
    s.pair(a, b)
    time.sleep(10)
    e = join(a, b, names=True, dns=[], gateway=None)
    check(e, "names are not accepted with a node that does not know them:", e)
    must(join(a, b, dns=[], gateway=None))
    for what, more in (("names later", {"names": True}), ("IPv6", {"ipv6": "auto"})):
        e = edit(a, **more)
        check(e, f"nor {what}:", e)
    images(a, b)
    begin([one := Guest(a, 100, "one", named("red")), two := Guest(b, 200, "two", named("red"))])
    must(edit(a, groups=[{"name": "one", "macs": [one.macs()[1]]}, {"name": "two", "macs": [two.macs()[1]]}], rules=[{"name": "sql", "from": {"group": "one"}, "to": "two", "services": ["tcp/5432"]}]))
    check(wait(lambda: one.call(two, "tcp", 5432), 40) and not one.call(two, "tcp", 5433), "machines of the two versions reach each other, and only as the rules say")
    print("--- the older one is updated, with its machine running")
    b.put(A.deb, "/root/new.deb")
    kernel = lambda: two.run("cat /proc/sys/kernel/random/boot_id")[1].strip()
    was = kernel()
    one.run(f"cat >/root/watches.py <<'END'\n{WATCHES}END\nrm -f /root/enough /root/watched; setsid python3 /root/watches.py {two.ip} >/root/watches.log 2>&1 &")
    b.run("setsid timeout 900 ip -ts monitor link </dev/null >/root/links 2>&1 &")
    time.sleep(10)
    began = float(one.run("date +%s.%N")[1])
    # Its file was changed by hand and the new version brings another one: `apt` asks, and the answer is to keep it.
    text = b.sh("echo N | DEBIAN_FRONTEND=noninteractive apt-get install -y /root/new.deb", 600)
    tell("apt", text[-1800:])
    b.cookie = None
    answers(b)
    # What is told to the network in the first seconds of the new version is still of the update.
    time.sleep(30)
    check(was and wait(lambda: kernel() == was, 60), "its machine went on, without starting again")
    one.run("touch /root/enough")
    text = wait(lambda: one.run("cat /root/watched 2>/dev/null")[1], 60)
    seen = json.loads(text) if text else {"new": 0, "gap": 0, "gap_at": 0, "held": "it wrote nothing: " + one.run("cat /root/watches.log")[1]}
    check(seen["held"] == "open", "a connection from the other node that was open goes on:", seen["held"])
    if not check(seen["new"] and seen["gap"] < 3, f"and new ones can be made all the time: {seen['new']} of them, and the longest without any was {seen['gap']:.1f} s, {seen['gap_at'] - began:.0f} s after the update began"):
        print("---- its links meanwhile", b.run("tail -n 120 /root/links; ip -br link")[1], sep="\n")
    check(wait(lambda: one.call(two, "tcp", 5432), 60) and not one.call(two, "tcp", 5433), "and after it, only as the rules say")
    check(wait(lambda: edit(a, names=True) is None, 120), "and now names are accepted:", edit(a, names=True) or "yes")


# ---- Who is in a group ----

def copied(g, id, name):
    """A copy of a machine that is off. It has no way in for the orders until it is given one: a port of the node is not published twice."""
    must(task(g.a, "POST", f"/vms/{g.id}/clone", {"id": id, "name": name}, 900))
    c = Guest.__new__(Guest)
    c.a, c.id, c.name = g.a, id, name
    v = c.a.api("GET", f"/vms/{id}")[1]["settings"]
    v["networks"][0]["forwards"] = [{"host": 20000 + id, "guest": 99}]
    must(task(c.a, "PUT", f"/vms/{id}", v))
    # It has the identity of the original, so nobody on its networks knows of it until a person connects it.
    apart = c.a.api("GET", f"/vms/{id}")[1].get("apart")
    if apart and not apart["joined"]:
        check(not any(p["vm"] == f"vm-{id}" for p in data(c.a)["ports"]), name, "is in no network until somebody connects it")
        s, said = c.a.api("POST", f"/vms/{id}/connect")
        must(None if s < 300 else f"{s} {said}")
    return c


def connected(g):
    """Its address in each network, and what answers there. Gives the addresses."""
    ports = [p for p in data(g.a)["ports"] if p["vm"] == f"vm-{g.id}"]
    for p in ports:
        text = g.run(f"c=$(basename $(dirname $(grep -il {p['mac']} /sys/class/net/*/address))); ip link set $c up; ip addr flush dev $c; ip addr add {p['ips'][0]}/24 dev $c; ip -br addr")[1]
        check(p["ips"][0] in text, g.name, "in", p["network"], text.replace("\n", " "))
    g.run("cat >/root/serves <<'END'\n" + SERVES + "END\nsetsid bash /root/serves >/dev/null 2>&1 & sleep 2")
    at = {p["network"]: p["ips"][0] for p in ports}
    g.ip = at["red"]
    return at


def cards(s):
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    images(a, b)
    linked(a, b, names=True, dns=[], gateway=None)
    change(b, local("inside", "10.87.40.0/24"))
    begin([near := Guest(a, 100, "near", named("red")), by := Guest(b, 202, "by", named("inside"))])
    db = Guest(b, 200, "db", named("red"), named("inside")).begins()
    at = connected(db)
    groups = lambda *m: [{"name": "near", "macs": [near.macs()[1]]}, {"name": "db", "macs": [g.macs()[1] for g in m]}]
    rule = [{"name": "way", "from": {"group": "near"}, "to": "db", "services": ["tcp/5432", "icmp"]}]
    inside = lambda *m: change(b, rules({"db": [f"vm-{g.id}" for g in m]}, [{"name": "ping", "from": {"cidr": "10.87.40.0/24"}, "to": "db", "services": ["icmp"]}]))
    must(edit(b, groups=groups(db), rules=rule))
    inside(db)
    check(wait(lambda: near.call(db, "tcp", 5432), 40), "the one of the group is let in, from the other node")
    check(wait(lambda: by.pings(at["inside"]), 40), "and in a network of its node")
    was = db.macs()

    print("--- the same number, from a copy")
    db.stop()
    copy = copied(db, 201, "copy")
    must(task(b, "DELETE", "/vms/200"))
    gone = time.time()
    new = copied(copy, 200, "new")
    tell("the cards: the first one, its copy, and the one made with its number", [was, copy.macs(), new.macs()])
    check(len({was[1], copy.macs()[1], new.macs()[1]}) == 3, "on the network between nodes no card is the one of another")
    # In a network of its node a card comes from the number of its machine, so the new one has that of the first. What it must not have is
    # what the first one was given there, which is what is tried now.
    check(copy.macs()[2] not in (was[2], new.macs()[2]), "nor on the one of its node, between machines that have different numbers")
    new.begins()
    at = connected(new)
    check(near.run(CALL.format("tcp", at["red"], 5432))[1].strip().startswith("no"), "the new one is not let in from the other node")
    check(not near.pings(at["red"]) and not by.pings(at["inside"]), "by nothing of what the first one had, nor in the network of its node")
    check(new.call(near, "tcp", 5432) is False and new.run("true")[0] == 0, "nor does it reach what was not open to it")
    listed = lambda n: {m for g in shared(n)["definition"]["groups"] for m in g["macs"]}
    check(wait(lambda: not any(was[1] in listed(n) for n in s), 240), f"the card of the first one is in no group of any node, {time.time() - gone:.0f} s after it was deleted")
    check(near.macs()[1] in listed(a) and near.macs()[1] in listed(b), "and the others stay")
    check(all(i["vms"] == [] for i in data(b)["intent"]["groups"] if i["name"] == "db"), "nor is its number in the group of its node")
    said = lambda what: [i["text"] for n in s for i in n.api("GET", f"/audit?action={what}")[1]["items"]]
    check(wait(lambda: said("network.share_left_groups"), 30), "it is written down:", said("network.share_left_groups"), said("vm.left_groups"))
    must(edit(b, groups=groups(new, copy)))
    inside(new)
    check(wait(lambda: near.call(new, "tcp", 5432), 40) and wait(lambda: by.pings(at["inside"]), 40), "put in the groups by a person, it is let in")

    print("--- deleted while the other node is off")
    card = copy.macs()[1]
    a.cut_power()
    must(task(b, "DELETE", "/vms/201"))
    # More than what is waited before a card is taken out.
    rest(100, 5)
    check(card in listed(b) and new.macs()[1] in listed(b), "while a node is missing nothing is taken out")
    a.start()
    check(near.ready(), "the other node is back, and its machine")
    check(wait(lambda: not any(card in listed(n) for n in s), 300), "then the card leaves the group in both")
    check(all({near.macs()[1], new.macs()[1]} <= listed(n) for n in s), "and those of the machines that are there stay")
    check(wait(lambda: near.call(new, "tcp", 5432), 60), "and the way goes on open")


# ---- Many at once ----

def many(s):
    a, = s
    ready(s, [a], A.deb)
    change(a, local("inside", "10.87.40.0/24"))
    ids = range(100, 100 + pace(40, 6))
    for i in ids:
        must(task(a, "POST", "/vms", {"id": i, "settings": {"name": f"m{i}", "cores": 1, "memory_mib": 64, "networks": [named("inside")], "autostart": {}}, "disks": []}))
    change(a, rules({"all": [f"vm-{i}" for i in ids]}, [{"name": "ping", "from": {"cidr": "10.87.40.0/24"}, "to": "all", "services": ["icmp"]}]))

    def on(when):
        count = lambda: sum(v["status"] == "running" for v in a.api("GET", "/vms")[1])
        since = time.time()
        check(wait(lambda: count() == len(ids), 300), f"{when}: {count()} of {len(ids)} run after {time.time() - since:.0f} s")
        used = lambda: sum(p["plugged"] and p["in_use"] for p in data(a)["ports"])
        check(wait(lambda: used() == len(ids), 60), "each one has its card connected:", used())
        ports = data(a)["ports"]
        check(len({ip for p in ports for ip in p["ips"]}) == len(ids), "and an address that no other one has")
        text = a.sh("nft list ruleset")
        check(all(p["mac"] in text for p in ports), "and its rules are loaded")
        tell("memory and load", a.sh("free -m | sed -n 2p; cat /proc/loadavg"))
    began, said = time.time(), []

    def start(i):
        t = time.time()
        said.append((task(a, "POST", f"/vms/{i}/power/start"), time.time() - t))
    together(start, ids)
    check(all(e is None for e, _ in said), f"asked at once, all of them start in {time.time() - began:.0f} s, and the slowest one in {max(t for _, t in said):.0f}:", [e for e, _ in said if e][:3])
    on("asked at once")
    a.cut_power()
    a.start()
    answers(a)
    on("after a power cut")
    check(a.run("journalctl -b --no-pager | grep -i panicked")[0] != 0, "and nothing broke")


PARTS = {
    cables: (["a", "switch", "office"], {"cards": {"a": ["wire1", "wire2", "lan"], "switch": ["wire1", "wire2", "lan"], "office": ["lan"]}, "memory": {"a": 6144, None: 1024}}),
    between: (["a", "b"], {"cards": {"a": ["outside"]}, "memory": 6144}),
    wide: (["a", "b"], {"memory": 6144}),
    cards: (["a", "b"], {"memory": 5120}),
    away: (["a", "b", "home"], {"cards": {"home": ["house"]}, "memory": {"home": 1024, None: 5120}}),
    old: (["a", "b"], {"memory": 5120}),
    many: (["a"], {"memory": 11264, "cpus": 4}),
}


def after(part, those, good):
    if installed.failed or not good:
        for n in those[0]:
            if n.on:
                print(f"==== {n.name}", n.run("journalctl -u oxhive -u oxhive-net --no-pager -n 60; tail -n 40 /var/lib/oxhive/logs/vm.log; nft list ruleset | head -200")[1])


if __name__ == "__main__":
    T = Trial(__doc__, list(PARTS), minutes=30, must={"inside": "the image of Ubuntu, for the machines"}, old="the package of a version from before names and IPv6")
    A = T.options
    if len(T.wanted) != 1:
        sys.exit("One part at a time: each one has servers of its own")
    if old in T.wanted and not A.old:
        sys.exit("The part old needs --old")
    names, how = PARTS[T.wanted[0]]
    with T, Servers(names, image=T.image, work=T.work, **how) as S:
        T.run(S, after=after)
    T.end()
