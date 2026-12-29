#!/usr/bin/env python3
"""The networks of Oxhive between separate servers, with what is around them: switches, cables that are cut, a router that is a
machine, a node of an older version, Docker, and somebody who connects from outside.

    sudo packaging/trial/networks.py --throwaway --part PART --deb DEB --image DEBIAN --inside UBUNTU --work DIR [--old DEB]

    cables    two cards with LACP against a switch that speaks it, each cable cut; and a switch of the node, outside Oxhive
    between   a machine that is the router of a network between nodes, and its node without power; a tunnel made by hand;
              large packets that do not arrive; IPv6 with little room, and a machine with NetworkManager
    away      remote access: from a place with the same addresses, with Docker on the node, and to a machine that is moved
    old       a node with a version from before names and IPv6 between nodes, which also was told in its file where to listen: --old
    kinds     machines with each of the cards that are not VirtIO: its rules, a snapshot with its memory, and moved while it runs
    sizes     with each card, how large a packet may be, how much gets to the other node, and the limit of the page
    cards     which machines are let in by a group: deleted, copied and made again with a number, with the other node away
    map       the map of the networks in the page: two cards, a VLAN, a tunnel, cables that are pulled, and a card that is moved. It needs Node 22
              and Chrome, and leaves its pictures in SHOTS
    draw      the same networks drawn by hand in the map, from an empty node: a group, two VLANs, machines that run, a change that undoes itself,
              two people at once, a step that fails in the middle, and somebody with one machine. It needs what `map` needs
    many      many machines that start at once, by hand and after a power cut

What a machine reaches is asked to the machine. What Oxhive says of it is written too, because the guide repeats it."""
import argparse, json, os, re, secrets, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
from inside import CALL, OBEYS, SERVES, Inside, image, machine, must, task, write
from installed import check, failed, wait
from servers import Servers, host, together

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
    def well():
        # While the service starts nobody answers, and what comes is a text.
        s, v = n.api("GET", "/networks")
        return s == 200 and v.get("state") == "ok"
    return check(wait(well, 120), n.name, "its networks answer")


def ready(s, those, deb):
    s.install(deb, on=those)
    for n in those:
        n.packages("curl", "nftables", "ethtool", "tcpdump", "iputils-ping")
    s.need("curl", "nft", "ethtool", "tcpdump", "ping", on=those, system=None if A.part in ("many", "map", "draw") else A.inside)
    for n in those:
        n.sh("systemctl enable --now oxhive-net")
        answers(n)


def named(network, addresses=(), any_address=False):
    return {"mode": "named", "network": network, "addresses": list(addresses), "any_address": any_address, "dhcp_server": False}


def data(n):
    s, v = n.api("GET", "/networks")
    if "data" not in v:
        raise SystemExit(f"{n.name}: its networks are not told: {s} {str(v)[:300]}")
    return v["data"]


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

    def begins(self):
        self.start()
        since = time.time()
        if not check(self.ready(1800), self.name, f"has started, in {time.time() - since:.0f} s"):
            print(self.a.run("tail -n 60 /var/lib/oxhive/logs/vm.log; uptime")[1])
            print(self.says())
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
    image(a, A.inside, OBEYS, A.work)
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
        tell("what Oxhive says of that way", a.api("POST", "/networks/follow", {"from": "192.0.2.50", "to": "vm-100", "service": "icmp"})[1])
        check(bridge() == was, "the switch of the node is as it was:", was, bridge(), made())
        web.stop()
        check(wait(lambda: not made(), 90), "with the machine off, its interface is gone:", made())


# ---- Between nodes ----

def between(s):
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    for n in (a, b):
        image(n, A.inside, OBEYS, A.work)
    linked(a, b, names=True, dns=[], gateway=None)
    print("--- the router of the network is a machine")
    host("ip", "addr", "add", f"{OUTSIDE}/24", "dev", "outside")
    threading.Thread(target=host, args=("python3", "-c", OUT), kwargs={"ok": False}, daemon=True).start()
    take_out(a, "ox1")
    change(a, cable("office", "ox1", "203.0.113.0/24"))
    router = Guest(a, 100, "router", named("office", ["203.0.113.20"]), named("red", ["10.9.0.60"], any_address=True)).begins()
    db, near = Guest(b, 200, "db", named("red")).up(), Guest(b, 201, "near", named("red")).up()

    def turn_on():
        router.address(1, "203.0.113.20")
        router.address(2, "10.9.0.60")
        text = router.run("which nft >/dev/null || (apt-get update -q; apt-get install -qy nftables)\n" + MASQUERADE, 125)[1]
        check("masquerade" in text, "the router is ready", "" if "masquerade" in text else text[-600:])
    turn_on()
    e = edit(a, gateway="10.9.0.254")
    check(e, "the last address cannot be the router:", e)
    group = lambda *m: [{"name": n, "macs": [g.macs()[c]]} for n, g, c in m]
    groups = group(("router", router, 2), ("db", db, 1), ("near", near, 1))
    ping = {"name": "ping", "from": {"group": "near"}, "to": "db", "services": ["icmp", "tcp/5432"]}
    must(edit(a, gateway="10.9.0.60", groups=groups, rules=[ping]))
    db.run(f"ip route add 203.0.113.0/24 via 10.9.0.60 dev {db.card(1)}")
    out = lambda: db.run(f"curl -sS -m 5 http://{OUTSIDE}:8000/", 20)
    time.sleep(5)
    r = out()
    check(r[0] != 0, "without a rule nobody goes out by it:", r[1].strip())
    must(edit(a, rules=[ping, {"name": "way-out", "from": {"cidr": RED}, "to": "router", "services": ["tcp/1-65535", "udp/1-65535", "icmp"]}]))
    check(wait(lambda: out()[1].strip() == "you are 203.0.113.20", 40), "with a rule it goes out, and outside it is seen as the router:", out()[1].strip())
    # Only what was put by hand: without its own address of the cable (`fe80::`) nobody asks for one of IPv6 later.
    text = near.run(f"""c={near.card(1)}; ip -4 addr flush dev $c; mkdir -p /run/systemd/network
printf '[Match]\\nName=%s\\n[Network]\\nDHCP=ipv4\\n[DHCPv4]\\nRouteMetric=50\\n' $c >/run/systemd/network/05-red.network
networkctl reload; networkctl reconfigure $c; sleep 8; ip -br -4 addr; ip route""", 40)[1]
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

    print("--- a tunnel made by hand")
    for n in (a, b):
        def hand(i, node):
            i["nodes"] = [{"name": x.name, "ip": x.ip, "mtu": 1500} for x in (a, b)]
            i["networks"].append({"name": "hand", "kind": {"vxlan": {"vni": 77, "nodes": [a.name, b.name]}}, "cidrs": ["10.87.0.0/24"]})
        change(n, hand)
    one, two = Guest(a, 300, "one", named("hand", ["10.87.0.1"])).up(), Guest(b, 301, "two", named("hand", ["10.87.0.2"])).up()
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
    near.run(f"c={near.card(1)}; sed -i s/DHCP=ipv4/DHCP=yes/ /run/systemd/network/05-red.network; networkctl reload; ip link set $c down; ip link set $c up; networkctl reconfigure $c")
    if not check(wait(lambda: six(near), 120), "a machine with the network of systemd has its address:", near.run("ip -6 -br addr")[1]):
        tell("its network", near.run(f"networkctl status --no-pager {near.card(1)}; journalctl -u systemd-networkd --no-pager -n 30")[1])
    manager = Guest(b, 202, "manager", named("red")).begins()
    # Nobody gave it a way out nor names: the card of the orders has both. And only the lists that are needed, because it is slow.
    manager.run(f"""ip route replace default via 10.0.2.2 dev {manager.card(0)}; rm -f /etc/resolv.conf /etc/apt/sources.list.d/*; echo nameserver 10.0.2.3 >/etc/resolv.conf
for s in noble noble-updates; do echo "deb http://archive.ubuntu.com/ubuntu $s main"; done >/etc/apt/sources.list
systemctl stop apt-daily.timer apt-daily-upgrade.timer""")
    manager.run("setsid bash -c 'for i in 1 2 3; do apt-get update -q && break; sleep 5; done; DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends network-manager; echo $? >/root/done' >/root/apt.log 2>&1 &")
    if not check(wait(lambda: manager.run("cat /root/done")[0] == 0, 1500) and manager.run("cat /root/done")[1].strip() == "0", "NetworkManager is installed"):
        tell("apt", manager.run("tail -n 30 /root/apt.log; ip route")[1])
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
    must(edit(a, ipv6=""))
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
    image(a, A.inside, OBEYS, A.work)
    for n in (a, b):
        change(n, local("inside", "10.87.40.0/24", door="10.87.40.252"))
    web, two = Guest(a, 100, "web", named("inside")).up(), Guest(a, 101, "two", named("inside")).up()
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
    for n in (a, b):
        image(n, A.inside, OBEYS, A.work)
    one, two = Guest(a, 100, "one", named("red")).up(), Guest(b, 200, "two", named("red")).up()
    must(edit(a, groups=[{"name": "one", "macs": [one.macs()[1]]}, {"name": "two", "macs": [two.macs()[1]]}], rules=[{"name": "sql", "from": {"group": "one"}, "to": "two", "services": ["tcp/5432"]}]))
    check(wait(lambda: one.call(two, "tcp", 5432), 40) and not one.call(two, "tcp", 5433), "machines of the two versions reach each other, and only as the rules say")
    machine(a, 110, "other", [E1000])
    to = {"node": b.api("GET", "/nodes")[1]["fingerprint"]}
    moved = lambda: task(a, "POST", "/vms/110/migrate", to, 900)
    e = moved()
    # One that is older still is refused for that alone, whatever its cards.
    check(e and ("network cards that are not VirtIO" in e or "It has an older version of Oxhive" in e), "a machine with another card does not go to that version:", e)
    check(a.api("GET", "/vms/110")[1]["settings"]["networks"][0].get("model") == "e1000", "and stays as it was")
    print("--- the older one is updated, with its machine running")
    b.put(A.deb, "/root/new.deb")
    one.run("cat >/root/calls <<'END'\nwhile sleep 1; do date +%T; " + CALL.format("tcp", two.ip, 5432) + "; done\nEND\nsetsid bash /root/calls >/root/called 2>&1 &")
    # Its file was changed by hand and the new version brings another one: `apt` asks, and the answer is to keep it.
    text = b.sh("echo N | DEBIAN_FRONTEND=noninteractive apt-get install -y /root/new.deb", 600)
    tell("apt", text[-1800:])
    b.cookie = None
    answers(b)
    code, up = two.run("cat /proc/uptime")
    check(code == 0, "its machine went on:", up.strip())
    check(one.call(two, "tcp", 5432), "and the one of the other node reaches it")
    called = one.run("pkill -f '[/]root/calls$'; cat /root/called")[1].split()
    tell("calls to it during the update, and those without an answer", [sum(x in ("yes", "no") for x in called), [" ".join(called[max(i - 1, 0):i + 2]) for i, x in enumerate(called) if x == "no"]])
    check(wait(lambda: moved() is None, 120), "and now the machine with another card goes there")
    check((b.api("GET", "/vms/110")[1].get("settings") or {}).get("networks", [{}])[0].get("model") == "e1000", "with its card")
    check(wait(lambda: edit(a, names=True) is None, 120), "and now names are accepted:", edit(a, names=True) or "yes")


# ---- The cards that are not VirtIO ----

E1000 = {"mode": "user", "model": "e1000"}
# With the driver that Linux has for each.
OTHERS = {"e1000e": "e1000e", "rtl8139": "8139cp", "vmxnet3": "vmxnet3"}


RULES = [{"name": "sql", "from": {"group": "one"}, "to": "two", "services": ["icmp", "tcp/5432"]}, {"name": "back", "from": {"group": "two"}, "to": "one", "services": ["tcp/5432", "tcp/6000"]}]


def sizes(s):
    """How large a packet may be, how much gets there and the limit of the page, with each card, between two nodes. The node is a machine itself, where
    each word between a card and QEMU costs much more than on a server: how much depends on the computer that GitHub gives, and it is said."""
    print("    ON:", next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), flush=True)
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    for n in (a, b):
        image(n, A.inside, OBEYS, A.work)
    linked(a, b, names=True, dns=[], gateway=None)
    two = Guest(b, 200, "two", named("red")).up()
    for n, model in enumerate(("virtio", "e1000", *OTHERS)):
        print(f"--- {model}")
        one = Guest(a, 120 + n, model, named("red") | {"model": model}).up()
        must(edit(a, groups=[{"name": "one", "macs": [one.macs()[1]]}, {"name": "two", "macs": [two.macs()[1]]}], rules=RULES))
        mtu = lambda: one.run(f"cat /sys/class/net/{one.card(1)}/mtu")[1].strip()
        large = lambda size: one.run(f"ping -M do -s {size - 28} -c 3 -W 2 {two.ip}")[0] == 0
        check(wait(lambda: one.pings(two.ip), 60), model, "reaches the machine of the other node")
        check(mtu() == ("1350" if model == "virtio" else "1500"), model, "without asking, only VirtIO knows how large a packet may be:", mtu())
        check(large(1350) and not large(1500), model, "one of 1350 gets there and one of 1500 does not:", [size for size in (1000, 1300, 1350, 1351, 1400, 1500) if large(size)])
        # What it sends in five seconds, counted where it arrives.
        one.run("setsid python3 -c 'import socket, time\ns = socket.create_server((\"\", 6000))\nwhile True:\n c = s.accept()[0]; end = time.time() + 5\n try:\n  while time.time() < end: c.sendall(bytes(65536))\n except OSError: pass\n c.close()' >/dev/null 2>&1 & sleep 2")

        def speed():
            again = lambda: int(one.run("nstat -asz TcpRetransSegs | tail -1 | awk '{print $2}'")[1].strip() or 0)
            had = again()
            text = two.run(f"python3 -c 'import socket, time\ns = socket.create_connection((\"{one.ip}\", 6000), 5); t = time.time(); n = 0\nwhile d := s.recv(65536): n += len(d)\nprint(round(n * 8 / 1e6 / (time.time() - t), 1))'", 60)[1]
            said = float(text.split()[-1]) if re.fullmatch(r"[\d.]+", (text.split() or [""])[-1]) else text
            print("    ", model, "Mbit/s:", said, "sent again:", again() - had, "largest packet:", mtu(), flush=True)
            return said
        before = [speed() for _ in range(3)]
        if model != "virtio":
            one.run(f"""c={one.card(1)}; ip -4 addr flush dev $c; mkdir -p /run/systemd/network
printf '[Match]\\nName=%s\\n[Network]\\nDHCP=ipv4\\n[DHCPv4]\\nUseMTU=yes\\nUseRoutes=no\\n' $c >/run/systemd/network/05-red.network
networkctl reload; networkctl reconfigure $c; sleep 8""", 40)
            check(wait(lambda: mtu() == "1350", 30), model, "asking by DHCP, it knows it too:", mtu())
            check(wait(lambda: one.pings(two.ip), 30) and large(1350), model, "and one of 1350 gets there")
            after = [speed() for _ in range(3)]
            check(all(isinstance(x, float) and x > 0 for x in after), model, "sends:", before, after)
        v = one.a.api("GET", f"/vms/{one.id}")[1]["settings"]
        free = speed()
        v["resources"] = {**(v.get("resources") or {}), "network_limit": 8}
        must(task(a, "PUT", f"/vms/{one.id}?at=now", v))
        held = speed()
        check(isinstance(free, float) and isinstance(held, float) and held < 13, model, "is held by a limit of 8 Mbit/s while it runs" + ("" if free > 13 else ", but here it does not get to it") + ". Before and after:", free, held)
        one.stop()


def kinds(s):
    a, b = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    for n in (a, b):
        image(n, A.inside, OBEYS, A.work)
    linked(a, b, names=True, dns=[], gateway=None)
    one = Guest(a, 100, "one", named("red") | {"model": "e1000"}).up()
    two, fast = Guest(b, 200, "two", named("red")).up(), Guest(a, 101, "fast", named("red")).up()
    settings = lambda: one.a.api("GET", "/vms/100")[1]["settings"]
    driver = lambda g: g.run(f"basename $(readlink /sys/class/net/{g.card(1)}/device/driver)")[1].strip()
    check(driver(one) == "e1000" and "virtio" in driver(fast), "each one sees its card:", driver(one), driver(fast))

    must(edit(a, groups=[{"name": "one", "macs": [one.macs()[1]]}, {"name": "two", "macs": [two.macs()[1]]}], rules=RULES))
    good = lambda: one.call(two, "tcp", 5432) and two.call(one, "tcp", 5432) and not one.call(two, "tcp", 5433) and not two.call(one, "tcp", 5433)
    check(wait(good, 60), "only what the rules say goes out of it and gets to it")

    print("--- another one, while it runs")
    v = settings()
    v["networks"].append(E1000)
    said = a.api("POST", "/vms/100/changes/check", v)[1]
    check("for it to be off" in json.dumps(said), "it is said that it waits for the machine to be off:", said)

    print("--- a snapshot with its memory, and back")
    one.run("echo before >/dev/shm/when")
    must(task(a, "POST", "/vms/100/snapshots", {"name": "awake", "memory": True}, 900))
    one.run("echo after >/dev/shm/when")
    must(task(a, "POST", "/vms/100/snapshots/awake/rollback?memory=true", None, 900))
    check(wait(lambda: one.run("cat /dev/shm/when")[1].strip() == "before", 120), "it goes on from that moment")
    check(wait(good, 60) and driver(one) == "e1000", "and its card works, with its rules")
    must(task(a, "DELETE", "/vms/100/snapshots/awake"))

    print("--- moved to the other node while it runs")
    began = one.run("cat /proc/sys/kernel/random/boot_id")[1]
    mac = one.macs()
    must(task(a, "POST", "/vms/100/migrate", {"node": b.api("GET", "/nodes")[1]["fingerprint"]}, 1500))
    one.a = b
    check(wait(lambda: one.run("cat /proc/sys/kernel/random/boot_id")[1] == began, 120), "it is there, and it did not start again")
    check(one.macs() == mac and settings()["networks"][1].get("model") == "e1000" and driver(one) == "e1000", "with the same card:", settings()["networks"])
    check(wait(good, 90), "and it speaks as before, with the same rules")

    print("--- the other card, with the machine off")
    one.stop()
    for model in ("virtio", "e1000"):
        v = settings()
        v["networks"][1]["model"] = model
        must(task(b, "PUT", "/vms/100", v))
        one.begins()
        check((model == "e1000") == (driver(one) == "e1000") and one.macs() == mac, "it has the card", model, "with the same address:", driver(one))
        one.stop()

    for n, (model, its) in enumerate(OTHERS.items()):
        print(f"--- {model}: its rules, its memory in a snapshot, moved while it runs, and on again")
        g = Guest(a, 110 + n, model, named("red") | {"model": model}).up()
        check(driver(g) == its, "it sees its card:", driver(g))
        must(edit(a, groups=[{"name": "one", "macs": [g.macs()[1]]}, {"name": "two", "macs": [two.macs()[1]]}]))
        talks = lambda: g.call(two, "tcp", 5432) and two.call(g, "tcp", 5432) and not g.call(two, "tcp", 5433) and not two.call(g, "tcp", 5433)
        check(wait(talks, 60), model, "only what the rules say goes out of it and gets to it")
        g.run("echo before >/dev/shm/when")
        must(task(a, "POST", f"/vms/{g.id}/snapshots", {"name": "awake", "memory": True}, 900))
        g.run("echo after >/dev/shm/when")
        must(task(a, "POST", f"/vms/{g.id}/snapshots/awake/rollback?memory=true", None, 900))
        check(wait(lambda: g.run("cat /dev/shm/when")[1].strip() == "before", 120) and wait(talks, 60), model, "goes on from a snapshot with its memory, and its card works")
        must(task(a, "DELETE", f"/vms/{g.id}/snapshots/awake"))
        for to in (b, a, b):
            began = g.run("cat /proc/sys/kernel/random/boot_id")[1]
            must(task(g.a, "POST", f"/vms/{g.id}/migrate", {"node": to.api("GET", "/nodes")[1]["fingerprint"]}, 1500))
            g.a = to
            check(wait(lambda: g.run("cat /proc/sys/kernel/random/boot_id")[1] == began, 120) and wait(talks, 90), model, "is moved while it runs, and speaks as before")
        check(driver(g) == its and g.a.api("GET", f"/vms/{g.id}")[1]["settings"]["networks"][1].get("model") == model, model, "is still its card")
        g.run("dmesg | grep -iE 'hang|timeout|watchdog|reset adapter' | tail -5")
        g.stop()
        g.begins()
        check(wait(talks, 120), model, "starts again in the other node, and speaks")
        g.stop()


# ---- Many at once ----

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
    for n in (a, b):
        image(n, A.inside, OBEYS, A.work)
    linked(a, b, names=True, dns=[], gateway=None)
    change(b, local("inside", "10.87.40.0/24"))
    near, by = Guest(a, 100, "near", named("red")).up(), Guest(b, 202, "by", named("inside")).up()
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
    let_in = lambda: {r for r in ("way", "ping") if f'"rule {r}"' in b.sh("nft list ruleset")}
    check(let_in() == {"way", "ping"}, "both rules are loaded in its node:", let_in())

    print("--- the same number, from a copy")
    db.stop()
    copy = copied(db, 201, "copy")
    must(task(b, "DELETE", "/vms/200"))
    gone = time.time()
    new = copied(copy, 200, "new")
    tell("the cards: the first one, its copy, and the one made with its number", [was, copy.macs(), new.macs()])
    check(len({m[1] for m in (was, copy.macs(), new.macs())}) == 3, "between nodes, where a group has cards, no card is the one of another, nor of one that is gone")
    # On a network of the node a group has numbers, and the card comes from the number. That the new one is let in by neither is tried below.
    check(new.macs()[2] != copy.macs()[2], "and in the network of the node, the two that are there have different ones")
    new.start()
    text = b.sh("nft list ruleset")
    check(all(m in text for m in new.macs()[1:]) and not let_in(), "as soon as it starts its cards are there, and none of the rules that let the first one in:", let_in())
    # On some AMD processors each start of a system inside of a virtual server takes longer than the one before, until that server starts
    # again. This one, the third, did not end in 40 minutes. What the new one has was looked at before, in case the start puts it right.
    b.cut_power()
    b.start()
    answers(b)
    check(by.ready(), "its node starts again, and the other machine")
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
    time.sleep(100)
    check(card in listed(b) and new.macs()[1] in listed(b), "while a node is missing nothing is taken out")
    a.start()
    check(near.ready(), "the other node is back, and its machine")
    check(wait(lambda: not any(card in listed(n) for n in s), 300), "then the card leaves the group in both")
    check(all({near.macs()[1], new.macs()[1]} <= listed(n) for n in s), "and those of the machines that are there stay")
    check(wait(lambda: near.call(new, "tcp", 5432), 60), "and the way goes on open")


def many(s):
    a, = s
    print("    ON:", next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), flush=True)
    ready(s, [a], A.deb)
    change(a, local("inside", "10.87.40.0/24"))
    ids = range(100, 100 + A.machines)
    for i in ids:
        must(task(a, "POST", "/vms", {"id": i, "settings": {"name": f"m{i}", "cores": 1, "memory_mib": 64, "networks": [named("inside")], "autostart": {}}, "disks": []}))
    change(a, rules({"all": [f"vm-{i}" for i in ids]}, [{"name": "ping", "from": {"cidr": "10.87.40.0/24"}, "to": "all", "services": ["icmp"]}]))

    def on(when):
        # On a node without a free processor, one that runs may not answer the question of the moment.
        since, seen, now = time.time(), set(), {}

        def all_run():
            now.update({v["id"]: v["status"] for v in a.api("GET", "/vms")[1]})
            seen.update(i for i, s in now.items() if s == "running")
            return seen >= set(ids) and not {"stopped", "starting"} & set(now.values())
        check(wait(all_run, 300), f"{when}: {len(seen)} of {len(ids)} run after {time.time() - since:.0f} s", sorted(set(now.values())))
        used = lambda: sum(p["plugged"] and p["in_use"] for p in data(a)["ports"])
        check(wait(lambda: used() == len(ids), 60), "each one has its card connected:", used())
        ports = data(a)["ports"]
        check(len({ip for p in ports for ip in p["ips"]}) == len(ids), "and an address that no other one has")
        text = a.sh("nft list ruleset")
        check(all(p["mac"] in text for p in ports), "and its rules are loaded")
        tell("memory and load", a.sh("free -m | sed -n 2p; cat /proc/loadavg"))
    # As a person who chooses all of them in the page: one program asks how they go, and not forty.
    began, said, asked = time.time(), {}, {}

    def ask(i):
        s, v = a.api("POST", f"/vms/{i}/power/start")
        asked[i] = v["task"] if s == 202 else said.setdefault(i, (f"{s} {v}", 0)) and None

    def ended():
        s, v = a.api("GET", "/tasks")
        for t in v if s == 200 else []:
            if t["state"] in ("ok", "error"):
                said.update({i: (t["message"] if t["state"] == "error" else None, time.time() - began) for i, n in asked.items() if n == t["id"] and i not in said})
        return len(said) == len(ids)
    together(ask, ids)
    until = time.time() + 300
    while not ended() and time.time() < until:
        time.sleep(3)
    said.update({i: ("it did not end in 300 s", 300) for i in ids if i not in said})
    said = list(said.values())
    check(all(e is None for e, _ in said), f"asked at once, all of them start in {time.time() - began:.0f} s, and the slowest one in {max(t for _, t in said):.0f}:", [e for e, _ in said if e][:3])
    tell("which end when", sorted(round(t) for _, t in said))
    on("asked at once")
    a.cut_power()
    a.start()
    answers(a)
    on("after a power cut")
    check(a.run("journalctl -b --no-pager | grep -i panicked")[0] != 0, "and nothing broke")


IDLE = r"""
t() { cat /proc/$(pgrep -f "$1" | head -1)/stat | awk '{print $14 + $15}'; }
mount -t debugfs none /sys/kernel/debug 2>/dev/null
declare -A was; for p in $(pgrep qemu-system); do was[$p]=$(awk '{print $14 + $15}' /proc/$p/stat); done
cd /sys/kernel/debug/kvm; before=$(grep -H . exits halt_exits io_exits mmio_exits irq_exits irq_window_exits signal_exits insn_emulation hypercalls 2>/dev/null)
sleep 10
for p in ${!was[@]}; do echo "$(tr '\0' '\n' </proc/$p/cmdline | grep -A1 -x -- -name | tail -1) uses $(( ($(awk '{print $14 + $15}' /proc/$p/stat) - ${was[$p]}) / 10 ))% of a core"; done
for l in $before; do f=${l%%:*}; echo "$f $(( ($(cat $f) - ${l#*:}) / 10 )) a second"; done
"""


PIO = r"""
cd /sys/kernel/tracing || exit 0; echo 16384 >buffer_size_kb; echo >trace; echo 1 >events/kvm/kvm_pio/enable; echo 1 >events/kvm/kvm_exit/enable; echo 1 >tracing_on; sleep 5; echo 0 >tracing_on
echo 0 >events/kvm/kvm_pio/enable; echo 0 >events/kvm/kvm_exit/enable
echo "ports in 5 s: $(grep -oE 'pio_(read|write) at 0x[0-9a-f]+' trace | sort | uniq -c | sort -rn | head -5 | tr '\n' ';')"
echo "exits in 5 s: $(grep -oE 'reason [A-Za-z_0-9]+' trace | sort | uniq -c | sort -rn | head -8 | tr '\n' ';')"; echo >trace
"""


def idle(s):
    """One system at rest with Oxhive, with QEMU alone, and with QEMU and each part of the line of Oxhive by itself."""
    a, = s
    ready(s, [a], A.deb)
    image(a, A.inside, OBEYS, A.work)
    change(a, local("inside", "10.87.40.0/24"))
    g = Guest(a, 100, "m100", named("inside"))

    def rest(how, run):
        for after in (60, 120):
            time.sleep(after)
            tell(f"{how}, at rest", "\n" + a.run(IDLE, 60)[1] + a.run(PIO, 60)[1] + "jobs: " + run("systemctl list-jobs --no-pager | head -4; uptime").replace("\n", "; "))

    def oxhive(how):
        g.start()
        since = time.time()
        check(g.ready(1200), how, f"1: {time.time() - since:.0f} s")
        rest(how, lambda o: g.run(o)[1])
    oxhive("with Oxhive")
    line = a.sh("tr '\\0' '\\n' </proc/$(pgrep qemu-system | head -1)/cmdline").splitlines()
    g.stop()
    parts = {
        "nothing": "",
        "serial": "-chardev socket,id=text,path=/root/text,server=on,wait=off -serial chardev:text",
        "usb": "-device qemu-xhci -device usb-tablet",
        "cdrom": "-device ide-cd,bus=ide.5",
        "balloon": "-device virtio-balloon-pci,free-page-reporting=on,deflate-on-oom=on",
        "agent": "-chardev socket,id=agent,path=/root/agent,server=on,wait=off -device virtio-serial-pci,id=serial,max_ports=2 -device virtserialport,bus=serial.0,chardev=agent,name=org.qemu.guest_agent.0",
        "card": "-netdev user,id=m -device virtio-net-pci,netdev=m",
        "memory": "-object memory-backend-ram,id=more,size=4352M,reserve=off -device virtio-mem-pci,memdev=more,block-size=2M,requested-size=0M,unplugged-inaccessible=auto"}
    parts["all of them"] = " ".join(parts.values())
    parts["all but the serial"] = parts["all of them"].replace(parts["serial"], "")
    for n, (name, more) in enumerate(parts.items()):
        how, port = f"QEMU alone with {name}", 21000 + n
        size = "512M,maxmem=4864M" if "virtio-mem" in more else "512M"
        a.sh(f"cd /root; rm -f text agent bare.qcow2; qemu-img create -q -f qcow2 -F qcow2 -b /root/ready.qcow2 bare.qcow2; systemd-run -q --unit bare{n} --collect qemu-system-x86_64 -name bare -nodefaults -machine q35,vmport=off -accel kvm -cpu '{line[line.index('-cpu') + 1]}' "
             f"-m {size} -smp 1,maxcpus=2 -display none -vga std -drive file=/root/bare.qcow2,if=virtio -netdev user,id=n,hostfwd=tcp:127.0.0.1:{port}-:99 -device virtio-net-pci,netdev=n {more}")
        run = lambda o: a.run(f"curl -sS -m 20 --data-binary '{o}' http://127.0.0.1:{port}/", 30)[1]
        since = time.time()
        check(wait(lambda: a.run(f"curl -sS -m 5 --data-binary true http://127.0.0.1:{port}/", 10)[0] == 0, 1500), how, f"1: {time.time() - since:.0f} s")
        rest(how, run)
        a.sh(f"systemctl stop bare{n}; sleep 2")
    oxhive("with Oxhive again")


# ---- The map of the networks ----

# The image of Debian has no ping, and the server where it is prepared, which is the same system, has it.
PING = """install -m 755 $(readlink -f /usr/bin/ping) m/usr/bin/ping
for f in $(ldd /usr/bin/ping | awk '/=>/ {print $3}'); do [ -e m$f ] || install -D -m 644 $(readlink -f $f) m$f; done"""


class Page:
    """map_page.mjs, which does one thing each time that it is told."""

    def __init__(self, a, who="admin", word=None):
        env = {**os.environ, "WHO": who, "PASSWORD": word or a.password, "PAGE": a.page()}
        self.p = subprocess.Popen(["node", os.path.join(os.path.dirname(os.path.abspath(__file__)), "map_page.mjs")], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.until("READY")

    def until(self, what):
        good = True
        for line in self.p.stdout:
            if line.strip() == what:
                return good
            good = good and "FAILED" not in line
            print("      page:", line.rstrip(), flush=True)
        raise SystemExit("the page ended before its time")

    def does(self, what, /, **more):
        print(what, json.dumps(more), file=self.p.stdin, flush=True)
        return check(self.until("DONE"), f"in the page: {what}", {k: v for k, v in more.items() if k in ("key", "sees", "hides", "from", "to", "a", "b", "what", "on", "ends")})

    def ends(self):
        self.p.stdin.close()
        rest = self.p.stdout.read()
        check("FAILED" not in rest, "the page ends well", rest.strip()[-600:])
        self.p.wait(30)


def drawn(s):
    a, b, switch, office = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    linked(a, b, names=True, dns=[], gateway=None)
    for n, cards in ((switch, ("ox1", "ox2", "ox3")), (office, ("ox1",))):
        n.packages("ethtool", "iputils-ping")
        leave_alone(n, *cards)
    fast = lambda n: n.sh("for c in ox1 ox2; do ip link set $c up; ethtool -s $c speed 1000 duplex full; done")
    for n in (a, switch):
        fast(n)
        for tap in n.taps[1:3]:
            host("sh", "-c", f"echo 4 >/sys/class/net/{tap}/brport/group_fwd_mask")
    switch.sh("ip link add sw type bridge; ip link set sw up; for c in ox1 ox2 ox3; do ip link set $c up master sw; done")
    # The office without a number, and the cameras on VLAN 20 of the same cable.
    office.sh("ip link set ox1 up; ip addr add 192.0.2.50/24 dev ox1; ip link add link ox1 name cams type vlan id 20; ip link set cams up; ip addr add 10.30.0.50/24 dev cams")
    take_out(a, "ox1", "ox2")
    a.restart()
    answers(a)
    fast(a)

    def networks(i, node):
        i["bonds"] = [{"node": node, "name": "main", "cards": ["ox1", "ox2"], "mode": "lacp"}]
        cable("office", "oxn-main", "192.0.2.0/24")(i, node)
        i["networks"].append({"name": "cams", "kind": {"vlan": {"vlan": 20, "interfaces": {node: "oxn-main"}}}, "cidrs": ["10.30.0.0/24"]})
        local("inner", "10.40.0.0/24")(i, node)
    change(a, networks)
    seen = lambda: a.api("GET", "/networks/map")[1]
    faults = lambda: [(f["what"], f["name"], f["text"]) for f in seen()["faults"]]
    began = time.time()
    a.api("GET", "/networks/map")
    tell("the summary, asked for from the computer outside", f"{(time.time() - began) * 1000:.0f} ms, {len(json.dumps(seen()))} bytes")

    print("--- the switch does not speak LACP yet")
    page = Page(a)
    page.does("at", key="", sees=["The switch does not answer to LACP", "cams", "VLAN 20", "red"], seconds=120, shot="lacp")
    switch.sh("""for c in ox1 ox2; do ip link set $c nomaster; ip link set $c down; done
ip link add agg type bond mode 802.3ad miimon 100 lacp_rate fast
for c in ox1 ox2; do ip link set $c master agg; done; ip link set agg up; ip link set agg master sw""")
    page.does("at", key="", hides=["does not answer to LACP"], seconds=120)

    print("--- machines")
    image(a, A.inside, OBEYS, A.work, PING)
    web, rec = Guest(a, 100, "web", named("office", ["192.0.2.20"])).up(), Guest(a, 101, "recorder", named("cams", ["10.30.0.20"])).up()
    machine(a, 102, "db", [named("office", ["192.0.2.30"])])
    change(a, rules({"webs": ["vm-100"], "recs": ["vm-101"]}, [{"name": "ping", "from": {"cidr": "192.0.2.0/24"}, "to": "webs", "services": ["icmp"]}, {"name": "cams", "from": {"cidr": "10.30.0.0/24"}, "to": "recs", "services": ["icmp"]}]))
    check(wait(lambda: web.pings("192.0.2.50") and rec.pings("10.30.0.50"), 60), "both reach what is on the other side of their cable")
    ways = {tuple(w["on"]): (w["machines"], w["running"]) for w in seen()["ways"]}
    check(ways == {("nat", "net:cams"): (1, 1), ("nat", "net:office"): (1, 1), ("net:office",): (1, 0)}, "how many machines there are on each set of networks:", ways)
    check(not faults(), "nothing fails:", faults())
    page.does("pictures", key="", name="good")
    page.does("at", key="port/a/ox1", sees=["Nobody is left without network: main goes on with ox2"], shot="card")
    # What it says before, and what happens after. Two have NAT too, which goes out by another card.
    page.does("at", key="port/a/oxn-main", sees=["3 machines lose cams and office", "2 have another way out", "1 reaches only what is on the same node"], shot="group")

    print("--- one cable pulled, and then the other")
    a.pull_cable(1)
    page.does("at", key="", sees=["1 fault in sight", "It has no link, so the group main has one card less: look at its cable"], seconds=40, shot="one-cable")
    page.does("at", key="port/a/ox2", sees=["3 machines lose cams and office"])
    check(web.pings("192.0.2.50") and rec.pings("10.30.0.50"), "both machines go on reaching the other side")
    page.does("pictures", key="port/a/oxn-main", name="cable")
    a.pull_cable(2)
    page.does("at", key="", sees=["None of its cards has a link"], seconds=40, shot="two-cables")
    page.does("at", key="port/a/oxn-main", sees=["3 machines have lost cams and office"], shot="two-cables-group")
    check(not web.pings("192.0.2.50") and not rec.pings("10.30.0.50"), "neither of them reaches the other side")
    check(web.pings("10.0.2.2"), "and the other way that it said is there: NAT")
    for card in (1, 2):
        a.put_cable(card)
    page.does("at", key="", hides=["no link", "has a link"], seconds=90)
    check(wait(lambda: web.pings("192.0.2.50"), 60) and not faults(), "with the cables again, all is well:", faults())

    print("--- the nodes do not hear each other")
    s.cut_between(a, b)
    page.does("at", key="", sees=["It does not answer through the tunnel"], seconds=420, shot="tunnel")
    page.does("at", key="tunnel/a/b", sees=["does not reach each other by red"], shot="tunnel-path")
    s.mend_between(a, b)
    page.does("at", key="", hides=["through the tunnel"], seconds=240)

    print("--- do these two see each other")
    page.does("see", **{"from": "192.0.2.50", "to": "web (a)", "service": "icmp"}, sees=["reaches web on icmp", "Rule ping"], shot="see")
    check(office.run("ping -c 2 -W 2 192.0.2.20")[0] == 0, "and it is so")
    page.does("see", **{"from": "192.0.2.50", "to": "web (a)", "service": "tcp/5432"}, sees=["does not reach web on tcp/5432"], shot="see-not")
    check(office.run("timeout 4 bash -c '</dev/tcp/192.0.2.20/5432'")[0] != 0, "and it is so")

    print("--- whoever sees only one machine")
    word = secrets.token_urlsafe(18)
    must(task(a, "POST", "/users", {"name": "eva", "password": word, "access": {"role": "viewer", "vms": [101]}}))
    mine = json.loads(a.sh("""python3 -c '
import json, sys, urllib.request as u
o = u.build_opener(u.HTTPCookieProcessor()); w = json.load(sys.stdin)
ask = lambda p, b=None: o.open(u.Request("http://127.0.0.1:8080/api" + p, None if b is None else json.dumps(b).encode(), dict([("x-oxhive", "1"), ("content-type", "application/json")]))).read().decode()
ask("/login", dict(user="eva", password=w)); print(json.dumps([ask("/networks/map"), ask("/networks/map/machines"), ask("/networks")]))'""", input=json.dumps(word)))
    tell("she gets", mine)
    hers, theirs, told = map(json.loads, mine)
    check([m["name"] for m in theirs["machines"]] == ["recorder"] and theirs["total"] == 1 and hers["ways"] == [{"machines": 1, "on": ["nat", "net:cams"], "running": 1}], "only that machine, and its own count")
    # The networks that they may choose for a machine are in the list of today, with name and addresses, and the map says no more.
    known = {n["name"]: n["cidrs"] for n in told["data"]["intent"]["networks"] + told["data"]["shared"]}
    check(all(set(n) <= {"name", "cidrs"} and n.get("cidrs") == known.get(n["name"]) for n in hers["networks"]), "of each network, what the list says to them and no more:", known)
    check(not any(w in "".join(mine[:2]) for w in ("ox1", "oxn-main", "ctl0", "web", "vlan", "tunnel", "pieces", "\"db\"")), "nothing of the cards of the node nor of other machines")

    print("--- a card goes to another network")
    page.does("move", key="machine/a/100", card="Card 2", to="cams", says=["A card goes from office to cams", "192.0.2.20", "10.30.0.0/24", "webs", "What is cut"])
    there = lambda: any(p["vm"] == "vm-100" and p["network"] == "cams" and p.get("plugged") for p in data(a)["ports"])
    if not wait(there, 60):
        tell("it waits for its next start", a.api("GET", "/vms/100")[1].get("next") is not None)
        web.stop()
        web.begins()
    check(wait(there, 60), "its card is on cams")
    web.address(1, "10.30.0.21")
    check(wait(lambda: web.pings("10.30.0.50"), 60), "and it reaches the cameras")
    check(wait(lambda: not faults(), 30), "nothing fails:", faults())
    print("--- who speaks with whom")
    web.run("nohup ping -i 0.5 10.30.0.20 >/dev/null 2>&1 &")
    page.does("talk", key="network/cams~20", sees=["web calls recorder"], seconds=90, shot="talk")

    print("--- a container on the same network")
    a.packages("runc", "xz-utils", "dmsetup")
    a.sh("systemctl enable --now oxhive-box")
    check(wait(lambda: a.api("GET", "/containers")[1].get("state") == "ok", 60), "containers answer")
    a.must("POST", "/containers/images", {"reference": "alpine:3.21"})
    picture = next(i["digest"] for i in a.api("GET", "/containers/images")[1] if "alpine" in i["name"])
    a.must("POST", "/containers", {"image": picture, "settings": {"name": "reader", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": [{"mode": "named", "network": "cams", "address": "10.30.0.40"}], "command": ["/bin/sh", "-c", "sleep 100000"]}})
    box = next(c["id"] for c in a.api("GET", "/containers")[1]["data"] if c["settings"]["name"] == "reader")
    a.must("POST", f"/containers/{box}/power/start")
    check(wait(lambda: not faults(), 60), "nothing fails with it:", faults())
    page.does("at", key="network/cams~20", sees=["reader", "10.30.0.40"], seconds=60, shot="container")

    print("--- the module of networks does not answer")
    page.does("keep")
    a.sh("systemctl stop oxhive-net")
    page.does("at", key="", sees=["The network module is not running"], hides=["VLAN 20"], seconds=60, shot="module")
    tell("it says", seen())
    a.sh("systemctl start oxhive-net")
    page.does("at", key="", sees=["VLAN 20"], seconds=90)
    page.ends()



# ---- Drawing them ----

# On the node: as soon as that network is made nobody reaches the node, and for as long as it says. `more` is done meanwhile.
LOST = """cat >/root/lost.sh <<'END'
until ip link show oxb-{net} >/dev/null 2>&1; do sleep .05; done
nft 'add table inet lost; add chain inet lost in {{ type filter hook input priority -400; }}; add rule inet lost in iifname ctl0 drop'
date +%s.%N >/root/lost-from
{more}
sleep {seconds}
nft delete table inet lost
END
setsid bash /root/lost.sh >/root/lost.log 2>&1 </dev/null &"""


def by_hand(s):
    a, b, switch, office = s
    ready(s, [a, b], A.deb)
    s.pair(a, b)
    for n, cards in ((switch, ("ox1", "ox2", "ox3")), (office, ("ox1",))):
        n.packages("ethtool", "iputils-ping")
        leave_alone(n, *cards)
    switch.sh("ip link add sw type bridge; ip link set sw up; for c in ox1 ox2 ox3; do ip link set $c up master sw; done")
    office.sh("ip link set ox1 up; for v in 10 20; do ip link add link ox1 name v$v type vlan id $v; ip link set v$v up; ip addr add 10.$v.0.50/24 dev v$v; done")
    take_out(a, "ox1", "ox2")
    a.restart()
    answers(a)
    a.sh("for c in ox1 ox2; do ip link set $c up; done")
    image(a, A.inside, OBEYS, A.work, PING)
    web, rec, db = (Guest(a, 100 + i, name).begins() for i, name in enumerate(("web", "recorder", "db")))
    guests = (web, rec, db)
    way_in = {g.id: a.api("GET", f"/vms/{g.id}")[1]["settings"]["networks"] for g in guests}
    names = lambda: sorted(n["name"] for n in data(a)["intent"]["networks"])
    ports = lambda: {(p["vm"], p["network"]): p for p in data(a)["ports"]}
    settings = lambda id: (lambda v: (v.get("next") or v["settings"]))(a.api("GET", f"/vms/{id}")[1])
    on = lambda id: [c.get("network", "NAT") for c in settings(id)["networks"]]

    def answer(g, net, other):
        """Its card on that network, with an address there, and whether the other side answers."""
        key = (f"vm-{g.id}", net)
        if not wait(lambda: ports().get(key, {}).get("plugged"), 30):
            tell(f"{g.name} waits for its next start", a.api("GET", f"/vms/{g.id}")[1].get("next") is not None)
            g.stop()
            g.begins()
        p = check(wait(lambda: (lambda x: x if x and x.get("plugged") else None)(ports().get(key)), 60), g.name, f"has its card on {net}") and ports()[key]
        # On a network that goes by a cable the node gives none, and any that nobody has fixed is good.
        ip = p["ips"][0] if p["ips"] else f"{other.rsplit('.', 1)[0]}.{g.id}"
        g.run(f"c=$(basename $(dirname $(grep -il {p['mac']} /sys/class/net/*/address))); ip link set $c up; ip addr flush dev $c; ip addr add {ip}/24 dev $c")
        check(wait(lambda: g.pings(other), 60), g.name, f"({ip}) reaches {other} by {net}")
        return ip

    def office_works():
        answer(web, "office", "10.10.0.50")
        answer(rec, "cams", "10.20.0.50")
        # Nobody else is on this one, and the node itself is not there: that its card is on the switch of the network is what there is to see.
        check(wait(lambda: ports().get(("vm-102", "lab"), {}).get("plugged"), 30), "db has its card on lab")

    print("--- a small office with the forms of always")
    page = Page(a)
    page.does("count")
    page.does("form_group", cards=["ox1", "ox2"], fields={"Name": "main"})
    page.does("form_network", fields={"Name": "office", "Reaches": "A physical network", "Interface": "Group main", "VLAN": "10", "Addresses": "10.10.0.0/24"})
    page.does("form_network", fields={"Name": "cams", "Reaches": "A physical network", "Interface": "Group main", "VLAN": "20", "Addresses": "10.20.0.0/24"})
    page.does("form_network", fields={"Name": "lab", "Addresses": "10.50.0.0/24"})
    for g, net in ((web, "office"), (rec, "cams"), (db, "lab")):
        page.does("form_card", id=g.id, network=net)
    page.does("count", what="the forms")
    office_works()
    print("--- all of it away")
    for g in guests:
        v = settings(g.id)
        v["networks"] = way_in[g.id]
        must(task(a, "PUT", f"/vms/{g.id}?at=now", v))
    if not wait(lambda: not data(a)["ports"], 20):
        for g in guests:
            g.stop()
            g.begins()
    change(a, lambda i, _: i.update(networks=[], bonds=[]))
    check(names() == [] and not data(a)["intent"].get("bonds"), "the node is empty again")

    print("--- the same, drawn")
    page.does("edit")
    page.does("count")
    page.does("group", card="ox2", on="ox1", fields={"Name": "main"})
    page.does("piece", what="card", on="main", fields={"Name": "office", "VLAN": "10", "Addresses": "10.10.0.0/24"})
    page.does("piece", what="card", on="main", fields={"Name": "cams", "VLAN": "20", "Addresses": "10.20.0.0/24"})
    page.does("piece", what="inside", on="a", fields={"Name": "lab", "Addresses": "10.50.0.0/24"})
    page.does("pull", **{"from": "web", "to": "office"}, says="Connects web to office")
    page.does("pull", **{"from": "recorder", "to": "cams"})
    page.does("pull", **{"from": "db", "to": "lab"})
    page.does("drawn", sees=["7 changes, not applied yet", "Connect web to office"], shot="draw-office")
    check(names() == [] and on(100) == ["NAT"], "and meanwhile nothing has changed on the node:", names(), on(100))
    page.does("apply", says=["Change the networks of this node", "Connect web to office", "Connect recorder to cams", "Connect db to lab"], shot="draw-applied")
    page.does("count", what="the drawing")
    check(names() == ["cams", "lab", "office"], "the networks are there:", names())
    office_works()

    alive, page_of = threading.Event(), [page]

    def part(title):
        """Each by itself: one that breaks is written down, and the next one begins with a page without a draft."""
        def now(does):
            print("---", title)
            try:
                does(page_of[0])
            except (Exception, SystemExit) as e:
                traceback.print_exc()
                check(False, title, "broke:", repr(e)[:300])
            else:
                return
            page_of[0].p.kill()
            page_of[0] = Page(a)
            page_of[0].does("edit")
        return now

    @part("moved and cut while they run")
    def _(page):
        page.does("end", a="office", b="web", to="cams")
        page.does("drawn", sees=["web moves from office to cams"], shot="draw-move")
        page.does("end", a="cams", b="recorder")
        page.does("drawn", sees=["Disconnect recorder from cams"])
        page.does("apply", says=["Move web from office to cams", "Disconnect recorder from cams"])
        check(on(100) == ["NAT", "cams"] and on(101) == ["NAT"], "in the settings:", on(100), on(101))
        answer(web, "cams", "10.20.0.50")
        check(web.a.api("GET", "/vms/100")[1]["status"] == "running" and db.run("true")[0] == 0, "nobody was stopped for it")

    @part("what a network needs from outside, given to one that exists")
    def _(page):
        page.does("pull", **{"from": "lab", "to": "main"}, fields={"VLAN": "30"})
        page.does("drawn", sees=["goes by the group main, VLAN 30"])
        page.does("press", name="Undo")
        page.does("drawn", sees=["No changes"])

    @part("a change that leaves the node out of reach")
    def _(page):
        was = data(a)["intent"]
        page.does("piece", what="inside", on="a", fields={"Name": "lost1", "Addresses": "10.51.0.0/24"})
        page.does("pull", **{"from": "recorder", "to": "lost1"})
        a.sh(LOST.format(net="lost1", more="", seconds=80))
        def keep_way():
            while not alive.wait(5):
                a.page()
        threading.Thread(target=keep_way, daemon=True).start()
        page.does("apply", ends="It stopped", seconds=240, shot="draw-undone")
        page.does("drawn", sees=["was undone", "Nothing was changed", "lost1. New"], seconds=30)
        check(wait(lambda: a.api("GET", "/networks")[0] == 200, 120) and data(a)["intent"] == was and on(101) == ["NAT"], "the node is as it was, and the card was not touched:", names(), on(101))
        page.does("press", name="Leave it so")
        page.does("press", name="Discard")
        page.does("press", name="Discard", dialog=True)

    @part("two people at once")
    def _(page):
        page.does("pull", **{"from": "db", "to": "office"})
        page.does("pull", **{"from": "recorder", "to": "office"})
        change(a, local("theirs", "10.70.0.0/24"))
        page.does("drawn", sees=["theirs", "Connect recorder to office"], seconds=60)
        v = settings(101)
        v["networks"].append({"mode": "named", "network": "theirs"})
        must(task(a, "PUT", "/vms/101?at=now", v))
        page.does("drawn", sees=["and somebody else changed", "Keep mine", "Take theirs"], seconds=60, shot="draw-two")
        page.does("press", name="Take theirs")
        page.does("apply", says=["Connect db to office"])
        check("theirs" in on(101) and "office" not in on(101) and "office" in on(102) and "theirs" in names(), "both have what they did:", on(101), on(102), names())

    @part("a step that fails in the middle")
    def _(page):
        machine(a, 103, "spare", [{"mode": "user", "forwards": []}])
        page.does("edit")
        page.does("piece", what="inside", on="a", fields={"Name": "half", "Addresses": "10.52.0.0/24"})
        page.does("pull", **{"from": "spare", "to": "half"})
        # Somebody deletes the machine while the change of the networks waits to be kept.
        gone = f"curl -sS -X DELETE -H 'x-oxhive: 1' -H 'cookie: {a.cookie}' http://127.0.0.1:8080/api/vms/103"
        a.sh(LOST.format(net="half", more=gone, seconds=12))
        page.does("apply", ends="It stopped", seconds=120, shot="draw-half")
        page.does("drawn", sees=["1 of 2 steps done", "What is done stays done", "Go on with the rest", "Go back to how it was"], hides=["Applied"])
        check("half" in names() and a.api("GET", "/vms/103")[0] == 404, "what it says is what there is:", names())
        page.does("press", name="Go back to how it was")
        page.does("apply", already=True, submit="Go back")
        check(wait(lambda: "half" not in names(), 30), "and it goes back:", names())

    @part("between two nodes")
    def _(page):
        page.does("piece", what="between", on="b", fields={"Name": "red", "Addresses": RED}, submit="Create")
        page.does("drawn", sees=["Create red between b and a"])
        page.does("apply", shot="draw-between", seconds=180)
        check(wait(lambda: shared(a).get("accepted") and shared(b).get("accepted"), 60), "both nodes have it, and nobody had to go to the other one to accept it")

    @part("somebody with one machine")
    def _(page):
        word = secrets.token_urlsafe(18)
        must(task(a, "POST", "/users", {"name": "eva", "password": word, "access": {"role": "administrator", "vms": [101]}}))
        eva = Page(a, "eva", word)
        eva.does("edit")
        eva.does("drawn", sees=["recorder"], hides=["web", "db", "ox1", "Network inside a node", "Group of cards", "Network between nodes"], shot="draw-eva")
        eva.does("pull", **{"from": "recorder", "to": "cams"})
        eva.does("apply", says=["Connect recorder to cams"])
        check("cams" in on(101), "that machine is on it:", on(101))
        eva.ends()
        for body, what in (({"guests": [{"id": 100, "had": settings(100)["networks"], "networks": []}]}, "a machine that they do not see"),
                           ({"networks": {"revision": data(a)["revision"], "intent": data(a)["intent"]}}, "the networks")):
            code = a.sh("""python3 -c '
import json, sys, urllib.request as u, urllib.error
o = u.build_opener(u.HTTPCookieProcessor()); w, b = json.load(sys.stdin)
ask = lambda p, b: o.open(u.Request("http://127.0.0.1:8080/api" + p, json.dumps(b).encode(), dict([("x-oxhive", "1"), ("content-type", "application/json")]))).status
ask("/login", dict(user="eva", password=w))
for p in ("/networks/drawing/check", "/networks/drawing"):
    try: print(ask(p, b))
    except urllib.error.HTTPError as e: print(e.code, e.read().decode())'""", input=json.dumps([word, body]))
            check(len(re.findall(r"^40[34] ", code, re.M)) == 2, f"and by hand, {what}: no", code)

    @part("what is written of it")
    def _(page):
        log = a.api("GET", "/audit?action=network.draw&limit=50")[1]["items"]
        tell("the audit log", [i["text"] for i in log][:4])
        tell("one of them, whole", log[-1])
        # The office, the moves, the one that undid itself, that of two people, the one that failed, its way back, red, and that of eva with the two that were refused.
        check(any("eva" in json.dumps(i) for i in log) and len(log) >= 7, "each order is one entry, also that of eva:", len(log))
        page.does("at", key="", sees=["office", "cams"], seconds=60)

    alive.set()
    page_of[0].ends()


PARTS = {
    "cables": (cables, ["a", "switch", "office"], {"cards": {"a": ["wire1", "wire2", "lan"], "switch": ["wire1", "wire2", "lan"], "office": ["lan"]}, "memory": {"a": 6144, None: 1024}}),
    "between": (between, ["a", "b"], {"cards": {"a": ["outside"]}, "memory": 6144}),
    "away": (away, ["a", "b", "home"], {"cards": {"home": ["house"]}, "memory": {"home": 1024, None: 5120}}),
    "old": (old, ["a", "b"], {"memory": 5120}),
    "kinds": (kinds, ["a", "b"], {"memory": 5120}),
    "sizes": (sizes, ["a", "b"], {"memory": 5120}),
    "cards": (cards, ["a", "b"], {"memory": 5120}),
    "map": (drawn, ["a", "b", "switch", "office"], {"cards": {"a": ["wire1", "wire2"], "switch": ["wire1", "wire2", "lan"], "office": ["lan"]}, "memory": {"a": 6144, "b": 3072, None: 1024}}),
    "draw": (by_hand, ["a", "b", "switch", "office"], {"cards": {"a": ["wire1", "wire2"], "switch": ["wire1", "wire2", "lan"], "office": ["lan"]}, "memory": {"a": 6144, "b": 3072, None: 1024}}),
    "idle": (idle, ["a"], {"memory": 5120, "cpus": 2}),
    "many": (many, ["a"], {"memory": 11264, "cpus": 4}),
}

LOOK = r"""
s=$(date +%s%N); python3 -c 'n = 0
for i in range(3000000): n += i'; e=$(date +%s%N)
echo "a fixed sum takes $(( (e - s) / 1000000 )) ms; load $(cut -d' ' -f1-4 /proc/loadavg); up $(cut -d. -f1 /proc/uptime) s; memory $(free -m | awk 'NR==2 {print $3 " used " $7 " free"}'); ksm $(cat /sys/kernel/mm/ksm/run)"
grep -h some /proc/pressure/cpu
kvm() { cat /sys/kernel/debug/kvm/exits 2>/dev/null || echo 0; }
mount -t debugfs none /sys/kernel/debug 2>/dev/null; x=$(kvm)
top -b -w 150 -d 5 -n 2 | awk '/^top/ {n++} n == 2' | grep -a 'Cpu\|^ *[0-9]' | head -9
echo "exits each second: $(( ($(kvm) - x) / 5 ))"
"""


def looks(s):
    """Every 30 s, on each node and on the computer below, who has the processor: whether it is slower with time, and because of whom."""
    grep = next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip()
    print("    ON:", grep, flush=True)
    while True:
        said = []
        for name, run in [(n.name, lambda n=n: n.run(LOOK, 60)[1]) for n in s] + [("below", lambda: subprocess.run(["bash", "-c", LOOK], capture_output=True, text=True).stdout)]:
            try:
                said.append(f"~~ {name} {time.strftime('%T')} " + run().strip().replace("\n", "\n~  "))
            except BaseException as e:
                said.append(f"~~ {name} {time.strftime('%T')} nothing: {str(e)[:80]}")
        print("\n".join(said), flush=True)
        time.sleep(30)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--part", choices=PARTS, required=True)
    for n in ("deb", "image", "inside", "work"):
        p.add_argument(f"--{n}", required=True)
    p.add_argument("--old")
    p.add_argument("--machines", type=int, default=40)
    A = p.parse_args()
    run, names, how = PARTS[A.part]
    with Servers(names, image=A.image, **how) as S:
        threading.Thread(target=looks, args=(S,), daemon=True).start()
        run(S)
        if failed:
            for n in S:
                print(f"==== {n.name}", n.run("journalctl -u oxhive -u oxhive-net --no-pager -n 60; nft list ruleset | head -200")[1])
    print(f"{len(failed)} failed", *[" ".join(map(str, f))[:300] for f in failed], sep="\n  ")
    sys.exit(bool(failed))
