#!/usr/bin/env python3
"""Another firewall on a node: whether Oxhive says that it stops what goes through the node, and whether the lines that it shows let it through.

    sudo packaging/trial/firewalls.py --throwaway [others|docker|ufw|firewalld|legacy|both]

With the package already installed, real Docker, ufw and firewalld, two containers with NAT and with a network, and a device that comes
in by remote access from a network namespace. With each firewall it is tried what arrives, what Oxhive says of it, its lines are typed as
they are, and it is tried again. One of the ways is a service that both containers give at one address. Only for a computer that is thrown away after."""
import base64, json, os, re, subprocess, sys, time

sys.dont_write_bytecode = True
from installed import Api, check, failed, password, sh, wait

NODE, HOME = "198.51.100.1", "198.51.100.2"
FRONT = "10.87.40.50"
INSIDE = "10.87.40.0/24"
# It gives its name to whoever asks, and says each moment whether it gets out, whether it reaches the other one and whether it reaches the service.
WORKS = """while true; do echo hello | nc -l -p 8000 >/dev/null; done &
while true; do
  wget -T 4 -q -O /dev/null http://deb.debian.org/ && o=yes || o=no
  p=no; for i in 1 2 3; do test "$(nc -w 3 OTHER 8000 </dev/null)" = hello && p=yes && break; done
  s=no; for i in 1 2 3; do test "$(nc -w 3 FRONT 9000 </dev/null)" = hello && s=yes && break; done
  echo "out=$o peer=$p service=$s"; sleep 1
done"""


def do(line, good=True):
    print("$", line, flush=True)
    r = subprocess.run(line, shell=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, executable="/bin/bash")
    if r.stdout.strip():
        print("   ", r.stdout.strip()[-3000:].replace("\n", "\n    "), flush=True)
    if good and r.returncode:
        raise SystemExit(f"it ended with {r.returncode}")
    return r.stdout


class Node:
    def __init__(self):
        self.api = Api()
        first = wait(password)
        s, _ = wait(lambda: (lambda r: r if r[0] == 200 else None)(self.api.call("POST", "/login", {"user": "admin", "password": first}))) or (0, "")
        if s != 200:
            raise SystemExit("the page does not let the administrator in")
        self.password = first

    def do(self, method, path, body=None):
        s, v = self.api.task(method, path, body)
        if s >= 300 or s == 0 or (s == 202 and (not v or v["state"] != "ok")):
            raise SystemExit(f"{method} {path}: {s} {v}")
        return v

    def nets(self):
        v = wait(lambda: (lambda x: x[1] if x[0] == 200 and x[1]["state"] == "ok" else None)(self.api.call("GET", "/networks")), 60)
        if not v:
            raise SystemExit(f"the networks do not answer: {self.api.call('GET', '/networks')}")
        return v["data"]

    def change(self, f):
        v = self.nets()
        f(v["intent"], v["node"], v)
        self.do("PUT", "/networks", {"revision": v["revision"], "intent": v["intent"], "accept_risk": True})
        if p := self.nets().get("pending"):
            self.do("POST", "/networks/confirm", {"id": p["id"]})

    def says(self):
        # Without the warning there is no such word, and that is a failure and not that all is well.
        v = self.nets()
        if "crossing" not in v:
            raise SystemExit("Oxhive says nothing of other firewalls")
        return v["crossing"]

    def box(self, name, other, ports):
        me = f"10.87.40.{11 if name == 'one' else 12}"
        self.do("POST", "/containers", {"image": self.image, "settings": {
            "name": name, "cpu": 100, "memory_mib": 128, "disk_gib": 1, "command": ["sh", "-c", WORKS.replace("OTHER", other).replace("FRONT", FRONT)],
            "networks": [{"mode": "nat", "ports": ports}, {"mode": "named", "network": "inside", "address": me}]}})
        id = next(c for c in self.api.call("GET", "/containers")[1]["data"] if c["settings"]["name"] == name)["id"]
        self.do("POST", f"/containers/{id}/power/start")
        return id

    def heard(self, id):
        """What the container says of the next times that it tries, and not of the ones before. When nothing arrives, each time takes it half
        a minute: it waits for a name, and then three times for the other one and for the service."""
        at, all, until = self.api.call("GET", f"/containers/{id}/logs")[1]["next"], "", time.time() + 240
        while time.time() < until:
            time.sleep(1)
            v = self.api.call("GET", f"/containers/{id}/logs?after={at}")[1]
            at, all = v["next"], all + base64.b64decode(v.get("data") or "").decode(errors="replace")
            lines = re.findall(r"out=(\w+) peer=(\w+) service=(\w+)", all)
            if len(lines) >= 3:
                return {k: v == "yes" for k, v in zip(("out", "peer", "service"), lines[-1])}
        raise SystemExit(f"the container did not try three times in 240 s: {all!r}")


def at_home(command):
    return subprocess.run(["ip", "netns", "exec", "home", "sh", "-c", command], capture_output=True, text=True, timeout=30).stdout


def prepare():
    n = Node()
    do("systemctl enable --now oxhive-net oxhive-box; sleep 5; systemctl is-active oxhive-net oxhive-box")
    do(f"""ip netns add home; ip link add home0 type veth peer name eth0 netns home; ip addr add {NODE}/24 dev home0; ip link set home0 up
ip -n home addr add {HOME}/24 dev eth0; ip -n home link set eth0 up; ip -n home link set lo up""")
    n.change(lambda i, node, _: i["networks"].append({"name": "inside", "kind": {"local": {"node": node}}, "cidrs": [INSIDE], "door": "10.87.40.252"}))
    n.do("POST", "/containers/images", {"reference": "docker.io/library/alpine:latest"})
    n.image = n.api.call("GET", "/containers/images")[1][0]["digest"]
    n.one = n.box("one", "10.87.40.12", [{"host": 18000, "guest": 8000, "open": True}])
    n.two = n.box("two", "10.87.40.11", [])

    def rules(i, _, v):
        i["groups"] = [{"name": "all", "vms": sorted({p["vm"] for p in v["ports"]})}]
        i["rules"] = [{"name": "look", "from": {"group": "all"}, "to": "all", "services": ["tcp/8000"]}]
        next(x for x in i["networks"] if x["name"] == "inside")["fronts"] = [{"name": "shared", "address": FRONT, "port": 9000, "to_port": 8000, "to": "all"}]
    n.change(rules)
    n.do("PUT", "/vpn/settings", {"on": True, "address": NODE, "port": 14794, "range": "10.213.0.0/20"})
    public = at_home("umask 77; wg genkey >/root/home.key; wg pubkey </root/home.key").strip()
    s, d = n.api.call("POST", "/account/devices", {"name": "Laptop", "key": public, "proof": {"password": n.password}})
    if s >= 300:
        raise SystemExit(f"the device is not added: {s}")
    allowed = ",".join(sorted({c for l in d["networks"].values() for c in l}))
    at_home(f"""ip link add ox type wireguard; ip addr add {d['address']}/32 dev ox
wg set ox private-key /root/home.key peer {d['server']} endpoint {d['endpoint']} persistent-keepalive 5 allowed-ips {allowed}
ip link set ox up; for c in {allowed.replace(',', ' ')}; do ip route add $c dev ox; done""")
    return n


WAYS = {"out": "the way out of the containers with NAT", "port": "their published ports", "door": "remote access", "peer": "the traffic between the machines of a network",
        "service": "the services of several machines"}


def arrives(n):
    got = n.heard(n.one)
    asks = lambda ip, port: "hello" in at_home(f"for i in 1 2 3; do nc -w 3 {ip} {port} </dev/null && break; sleep 1; done")
    got |= {"port": asks(NODE, 18000), "door": asks("10.87.40.11", 8000)}
    print("      it arrives:", json.dumps(got), flush=True)
    return got


def clean():
    """As if none of them had ever been there."""
    do("""systemctl disable --now docker docker.socket containerd 2>/dev/null; systemctl disable --now firewalld 2>/dev/null
command -v ufw >/dev/null && { ufw --force reset >/dev/null; ufw --force disable; }
rm -rf /etc/systemd/system/docker.service.d; systemctl daemon-reload
for f in ip ip6; do for t in filter nat raw mangle; do nft delete table $f $t 2>/dev/null; done; done; nft delete table inet firewalld 2>/dev/null
iptables-legacy -P FORWARD ACCEPT; iptables-legacy -F; rmmod iptable_filter
sysctl -w net.ipv4.ip_forward=1; modprobe br_netfilter; sysctl -w net.bridge.bridge-nf-call-iptables=0; true""")


def begins(n, what):
    print(f"\n=== {what}", flush=True)
    clean()
    got = arrives(n)
    check(all(got.values()), "without another firewall everything arrives", got)
    # Some clouds leave rules of their own in their servers.
    do("for t in filter mangle raw security; do iptables-save -t $t; done; nft list tables")
    check(n.says() is None, "and Oxhive says nothing", n.says())


def stopped(n, who, sure=True):
    """What does not arrive is what it says, and nothing else."""
    got, c = arrives(n), n.says()
    print("      it says:", json.dumps(c, indent=2), flush=True)
    if not check(c is not None, "Oxhive says it"):
        return None
    check(who in c["text"] and c["sure"] == sure, f"that it is {who}", "and it knows" if sure else "and that it may")
    for k, text in WAYS.items():
        check((text in c["text"]) == (not got[k]), text, "arrives" if got[k] else "does not arrive")
    do(c["look"])
    return c


def through(n, c):
    for line in c["lines"]:
        do(line)
    got = arrives(n)
    check(all(got.values()), "with its lines everything arrives", got)
    check(n.says() is None, "and it says nothing more", n.says())


# Docker closes the way through only if it was the one that opened it, as in a node where it was before Oxhive.
DOCKER = "sysctl -w net.ipv4.ip_forward=0; systemctl enable docker; systemctl start docker; sleep 5; systemctl is-active docker || exit 1; sysctl net.ipv4.ip_forward"
BRIDGED = "sysctl -w net.bridge.bridge-nf-call-iptables=1"


def others(n):
    """Rules of whoever runs the node: those for another address or port are nothing to a service, and one for it is."""
    own = ["OUTPUT -t security -d 192.0.2.16/32 -p tcp -m conntrack --ctstate INVALID,NEW -j DROP", "OUTPUT -p tcp --dport 25 -j DROP", "INPUT -s 192.0.2.0/24 -j DROP", "INPUT -d 10.87.40.51/32 -j DROP", "INPUT -p tcp -m multiport --dports 23,9001 -j DROP"]
    try:
        for r in own:
            do(f"iptables -I {r}")
        do("nft 'table inet other { chain c { type filter hook output priority 0; ip daddr { 192.0.2.16, 198.51.100.128/25 } tcp dport 80 drop; }; }'")
        got = arrives(n)
        check(all(got.values()), "with rules for others everything arrives", got)
        check(n.says() is None, "and Oxhive says nothing of them", n.says())
        do(f"iptables -I INPUT -d {FRONT}/32 -p tcp --dport 9000 -j DROP")
        stopped(n, "Another firewall")
    finally:
        do(f"iptables -D INPUT -d {FRONT}/32 -p tcp --dport 9000 -j DROP; nft delete table inet other; " + "; ".join(f"iptables -D {r}" for r in own), good=False)


def docker(n):
    do(DOCKER + "; docker version --format '{{.Server.Version}}'; iptables-save -t filter")
    do(BRIDGED)
    if not (c := stopped(n, "Docker")):
        return
    through(n, c)
    # So that they are there again after the node starts: what the guide says to write.
    rules = "\n".join("ExecStartPost=/bin/sh -c '/usr/sbin/iptables -C {0} 2>/dev/null || /usr/sbin/iptables -I {0}'".format(l.split(" -I ")[1]) for l in c["lines"])
    os.makedirs("/etc/systemd/system/docker.service.d", exist_ok=True)
    open("/etc/systemd/system/docker.service.d/oxhive.conf", "w").write(f"[Service]\n{rules}\n")
    do("cat /etc/systemd/system/docker.service.d/oxhive.conf; systemctl daemon-reload; systemctl stop docker docker.socket; nft delete table ip filter; " + DOCKER + "; iptables -S FORWARD; iptables -S DOCKER-USER")
    got = arrives(n)
    check(all(got.values()) and n.says() is None, "and when Docker starts anew with nothing left of before, too", got)


def ufw(n):
    do("ufw version; ufw allow 14794/udp; ufw --force enable")
    do(BRIDGED)
    if c := stopped(n, "ufw"):
        through(n, c)


def firewalld(n):
    do("systemctl enable --now firewalld; sleep 3; firewall-cmd --version; firewall-cmd --permanent --add-port=14794/udp; firewall-cmd --reload; nft list chain inet firewalld filter_FORWARD")
    do(BRIDGED)
    if c := stopped(n, "firewalld"):
        through(n, c)


def legacy(n):
    do("iptables-legacy -P FORWARD DROP; cat /proc/net/ip_tables_names")
    c, got = n.says(), arrives(n)
    print("      it says:", json.dumps(c, indent=2), flush=True)
    check(not got["out"] and not got["door"], "it stops them", got)
    check(c is not None and "iptables-legacy" in c["text"], "Oxhive says that it is there")
    if c:
        do(c["look"])


def both(n):
    do(DOCKER + "; ufw allow 14794/udp; ufw --force enable; iptables -S FORWARD")
    if c := stopped(n, "Docker"):
        through(n, c)


PARTS = {"others": others, "docker": docker, "ufw": ufw, "firewalld": firewalld, "legacy": legacy, "both": both}

if __name__ == "__main__":
    if sys.argv[1:2] != ["--throwaway"] or os.geteuid() != 0 or not set(sys.argv[2:]) <= set(PARTS):
        sys.exit(__doc__)
    clean()
    n = prepare()
    for name in sys.argv[2:] or PARTS:
        try:
            begins(n, name)
            PARTS[name](n)
        except SystemExit as e:
            check(False, f"{name} broke:", e)
        if failed and name == "others":
            print("what goes wrong without a real firewall goes wrong with all of them, so they are not tried")
            break
    if failed:
        print(sh("journalctl", "--no-pager", "-n", "80", "-u", "oxhive-net", "-u", "oxhive-box", "-u", "oxhive-front"))
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))
