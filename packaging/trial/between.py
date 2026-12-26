#!/usr/bin/env python3
"""Traffic and rules between separate servers: two virtual ones with a kernel, a disk and a network of their own, the package
installed, and in each one machines with an Ubuntu that call each other through a network between nodes.

    sudo packaging/trial/between.py --throwaway --deb DEB --image DEBIAN --inside UBUNTU --work DIR

What each machine can reach is asked to the machines, never to Oxhive, and then it is seen whether Oxhive says the same.
The cable between the servers is cut, one of them loses its power, and its network module is killed."""
import argparse, base64, json, struct, sys, time

sys.dont_write_bytecode = True
from inside import OBEYS, Inside, begin, image, must, task
from installed import check, failed, wait
from servers import Servers

NET = "10.9.0.0/24"
def pcap(data):
    """(from, to, port called) of each TCP packet that begins a connection, and whether anything was carried."""
    magic, _, _, _, _, _, link = struct.unpack("<IHHiIII", data[:24])
    assert magic in (0xA1B2C3D4, 0xA1B23C4D) and link == 1, (hex(magic), link)
    at, out, payload = 24, [], 0
    while at < len(data):
        _, _, have, whole = struct.unpack("<IIII", data[at:at + 16])
        p = data[at + 16:at + 16 + have]
        at += 16 + have
        if p[12:14] != b"\x08\x00" or p[23] != 6:
            continue
        t = 14 + (p[14] & 15) * 4
        if len(p) >= t + 14:
            payload += max(have - t - (p[t + 12] >> 4) * 4, 0)
            if p[t + 13] & 0x12 == 0x02:
                out.append((".".join(map(str, p[26:30])), ".".join(map(str, p[30:34])), int.from_bytes(p[t + 2:t + 4], "big")))
    return out, payload


class Trial:
    def __init__(self, s):
        self.s, self.a, self.b = s, s["a"], s["b"]

    def shared(self, n):
        return (n.api("GET", "/networks/shared")[1].get("networks") or [{}])[0]

    def join(self):
        s, a, b = self.s, self.a, self.b
        s.install(A.deb)
        for n in (a, b):
            n.run("DEBIAN_FRONTEND=noninteractive apt-get install -y nftables curl", limit=600)
            n.sh("systemctl enable --now oxhive-net")
            check(wait(lambda: n.api("GET", "/networks")[1].get("state") == "ok", 90), "its networks answer")
        print(a.sh(". /etc/os-release; echo $PRETTY_NAME; uname -r; nft --version; ls -l /dev/kvm"))
        s.pair(a, b)
        must(task(a, "POST", "/networks/shared", {"name": "red", "cidr": NET, "members": [b.api("GET", "/nodes")[1]["fingerprint"]]}))
        check(wait(lambda: self.shared(b).get("accepted") is False, 60), "the other server is asked")
        self.id = self.shared(b)["id"]
        must(task(b, "POST", f"/networks/shared/{self.id}/accept"))
        both = lambda n: [m["accepted"] for m in self.shared(n).get("members", [])] == [True, True]
        check(wait(lambda: both(a) and both(b), 60), "both have the network")

    def rules(self, rules, exits=(), on=None):
        n = on or self.a
        v = self.shared(n)
        d = v["definition"]
        groups = [{"name": g, "macs": [self.mac[m]]} for g, m in (("web", "web"), ("db", "db"), ("other", "other"))]
        change = {"gateway": d["gateway"], "dns": d["dns"], "members": [m["fingerprint"] for m in d["members"]], "groups": groups, "rules": rules, "exits": list(exits)}
        must(task(n, "PUT", f"/networks/shared/{self.id}", {"revision": v["revision"], "change": change}))
        version = self.shared(n)["definition"]["version"]
        check(wait(lambda: all(self.shared(x)["definition"]["version"] == version for x in (self.a, self.b)), 60), "both servers have the rules")
        time.sleep(3)

    def machines(self):
        # On the server that has all of them, so that the image travels once to each one.
        for n in (self.a, self.b):
            image(n, A.inside, OBEYS, A.work)
        self.web, self.db, self.other = Inside(self.a, 100, "web", "red"), Inside(self.b, 200, "db", "red"), Inside(self.b, 201, "other", "red")
        self.all = {"web": self.web, "db": self.db, "other": self.other}
        begin(self.all.values())
        self.mac, self.ip = {n: m.mac for n, m in self.all.items()}, {n: m.ip for n, m in self.all.items()}

    def call(self, who, to, kind, port):
        return self.all[who].call(self.all[to], kind, port)

    def ping(self, who, to):
        return self.all[who].run(f"ping -c 2 -W 2 {self.ip[to]}")[0] == 0

    def told(self, who, to, service):
        """Of both servers: the one of whoever calls, and the one of whoever is called."""
        return [n.api("POST", "/networks/follow", {"from": f, "to": t, "service": service})[1] for n, f, t in (
            (self.all[who].a, f"vm-{self.all[who].id}", self.ip[to]), (self.all[to].a, self.ip[who], f"vm-{self.all[to].id}"))]

    def agrees(self, who, to, service, good):
        told = self.told(who, to, service)
        states = [t.get("state") for t in told]
        # Each server knows its part. If it arrives none may say that it stops, and if it does not, one of them knows why.
        last = [(w.get("steps") or [{}])[-1].get("detail") for t in told for w in t.get("ways", [])]
        check(("stops" in states) != good and len(states) == 2 and None not in states, f"Oxhive says of {who} to {to} by {service}:", states, last)
        # By the network, and not by the card for the orders of the trial, which goes out by NAT.
        check([w.get("network") for w in told[0].get("ways", [])] == ["red"], "and only by its network")

    def flows(self, what, want):
        for (who, to, service), good in want.items():
            kind, _, port = service.partition("/")
            got = self.ping(who, to) if kind == "icmp" else self.call(who, to, kind, int(port))
            check(got == good, f"{what}: {who} to {to} by {service}", "answers" if got else "does not answer")
            self.agrees(who, to, service, good)

    def enters(self):
        print("--- what may enter")
        w = ("web", "db", "tcp/5432")
        self.flows("without rules", {w: False, ("web", "db", "icmp"): False, ("other", "db", "tcp/5432"): False})
        self.open = {"name": "sql", "from": {"group": "web"}, "to": "db", "services": ["tcp/5432", "tcp/5433", "udp/5430", "icmp"]}
        self.rules([self.open])
        self.flows("with a rule", {w: True, ("web", "db", "tcp/5433"): True, ("web", "db", "udp/5430"): True, ("web", "db", "icmp"): True, ("other", "db", "tcp/5432"): False, ("db", "web", "tcp/5432"): False})

    def leaves(self):
        print("--- what may leave, decided at the server of whoever calls")
        # One that is open before the rule that would not let it begin.
        self.web.run(f"""cat >/root/open.py <<'END'
import socket, time
s = socket.create_connection(("{self.ip['db']}", 5433), 5); s.settimeout(5); s.recv(9)
n = 0
while True:
    s.sendall(b"x"); assert s.recv(9); n += 1
    open("/root/open", "w").write(str(n)); time.sleep(0.5)
END
rm -f /root/open; setsid python3 /root/open.py >/root/open.log 2>&1 & sleep 2""")
        count = lambda: int(self.web.run("cat /root/open")[1] or 0)
        check(count() > 0, "a connection is open")
        self.exit = {"name": "only-sql", "from": "web", "to": {"group": "db"}, "services": ["tcp/5432"]}
        self.rules([self.open], [self.exit])
        self.flows("with a rule for what leaves", {("web", "db", "tcp/5432"): True, ("web", "db", "tcp/5433"): False, ("web", "db", "udp/5430"): False, ("web", "db", "icmp"): False})
        n = count()
        time.sleep(4)
        check(count() > n, "the one that was open goes on:", n, "to", count())
        told = self.told("web", "db", "tcp/5433")[0]
        check(told["state"] == "stops" and told["ways"][0]["steps"][-1]["what"] == "leaving", "and the server of whoever calls says that it is what may leave:", told["ways"][0]["steps"][-1])
        self.rules([self.open], [{"name": "none", "from": "web", "to": "nowhere"}])
        self.flows("to nowhere", {("web", "db", "tcp/5432"): False})
        self.rules([self.open], [self.exit], on=self.b)
        self.flows("changed at the other server", {("web", "db", "tcp/5432"): True, ("web", "db", "tcp/5433"): False})

    def follows(self):
        print("--- a real packet, followed at each server")
        def trying(service):
            port = service.split("/")[1]
            self.web.run(f"setsid bash -c 'for i in $(seq 25); do timeout 1 bash -c \"</dev/tcp/{self.ip['db']}/{port}\"; sleep 0.3; done' >/dev/null 2>&1 &")
        for service, n, f, t, want in (
            ("tcp/5432", self.a, "vm-100", self.ip["db"], "passes"), ("tcp/5432", self.b, self.ip["web"], "vm-200", "passes"),
            ("tcp/5433", self.a, "vm-100", self.ip["db"], "stops"), ("tcp/5433", self.b, self.ip["web"], "vm-200", "unknown")):
            trying(service)
            s, v = n.api("POST", "/networks/try", {"from": f, "to": t, "service": service})
            check(s == 200 and v["state"] == want, f"{service} at the server of {'web' if n is self.a else 'db'}:", s, v)

        print("--- a capture")
        s, v = self.b.api("POST", "/networks/captures", {"machine": 200, "network": "red", "seconds": 20, "mib": 5})
        if not check(s == 200, "it begins", s, v):
            return
        for _ in range(3):
            self.call("web", "db", "tcp", 5432)
        self.call("other", "db", "tcp", 5432)
        time.sleep(1)
        id = v["id"]
        s, _ = self.b.api("POST", f"/networks/captures/{id}/stop")
        check(s == 204, "and is ended before its time")
        file = wait(lambda: self.b.run(f"f=$(ls /var/lib/oxhive/captures/{id}*); stat -c %a $f; base64 -w0 $f")[1].split(), 10)
        began, payload = pcap(base64.b64decode(file[1]))
        check(file[0] == "600", "only its owner reads the file:", file[0])
        check((self.ip["web"], self.ip["db"], 5432) in began, "whoever called is in it:", sorted(set(began)))
        check(payload == 0, "and nothing of what they said:", payload, "bytes")
        s, _ = self.b.api("DELETE", f"/networks/captures/{id}")
        check(s == 204 and not self.b.run(f"ls /var/lib/oxhive/captures/{id}*")[1].startswith("/var"), "deleted")

    def seen(self):
        print("--- what is seen, for more than its five minutes")
        for n in (self.a, self.b):
            check(n.api("GET", "/networks/seen/red")[1].get("lines") in ([], None), "nothing is kept before it is asked for")
            s, v = n.api("PUT", "/networks/seen/red", {"on": True})
            check(s == 200, "turned on", s, v)
        time.sleep(15)
        for _ in range(3):
            for port in (5432, 5433):
                self.call("web", "db", "tcp", port)
            self.call("other", "db", "tcp", 5432)
            time.sleep(2)
        def lines(n, key):
            v = n.api("GET", "/networks/seen/red")[1]
            return {(l["from"]["ip"], l["to"]["ip"], l["service"]) for l in v.get(key) or []}
        call = (self.ip["web"], self.ip["db"], "tcp/5432")
        closed = (self.ip["web"], self.ip["db"], "tcp/5433")
        other = (self.ip["other"], self.ip["db"], "tcp/5432")
        check(wait(lambda: call in lines(self.a, "lines") and call in lines(self.b, "lines"), 420), "both servers saw the call:", lines(self.a, "lines"), lines(self.b, "lines"))
        check(wait(lambda: closed in lines(self.a, "refused"), 60), "the server of whoever calls has the one that did not leave:", lines(self.a, "refused"))
        # One of before the rule is open since then, and is known as such: nothing new got in.
        old = lambda n: [(l["before"], l["times"]) for l in n.api("GET", "/networks/seen/red")[1]["lines"] if (l["from"]["ip"], l["to"]["ip"], l["service"]) == closed]
        check(closed not in lines(self.b, "refused") and old(self.a) == old(self.b) == [(True, 1)], "and the other one never saw it, only the one that was open from before:", old(self.a), old(self.b))
        check(other in lines(self.b, "refused") and other not in lines(self.b, "lines"), "the one that did not enter is where it was stopped:", lines(self.b, "refused"))

    def cut(self):
        print("--- the cable between the servers is cut")
        self.s.cut_between(self.a, self.b)
        check(wait(lambda: not self.call("web", "db", "tcp", 5432), 30), "nothing arrives")
        told = lambda: self.told("web", "db", "tcp/5432")
        check(wait(lambda: all("do not hear each other" in json.dumps(t) and t["state"] == "unknown" for t in told()), 90), "and both say that they do not hear each other:", told())
        check(self.ping("db", "other") is False and self.db.run("true")[0] == 0, "the machines go on, and the rules too")
        self.s.mend_between(self.a, self.b)
        since = time.time()
        check(wait(lambda: self.call("web", "db", "tcp", 5432), 120), f"mended, it comes back by itself in {time.time() - since:.0f} s")
        self.flows("after the cut", {("web", "db", "tcp/5433"): False, ("other", "db", "tcp/5432"): False})

    def killed(self):
        print("--- the network module is killed")
        # First stopped for longer than the eight seconds in which the other one still counts on it.
        self.a.sh("systemctl stop oxhive-net")
        time.sleep(12)
        told = self.told("web", "db", "tcp/5432")[1]
        check(self.call("web", "db", "tcp", 5432) and told["state"] == "unknown" and "do not hear each other" in json.dumps(told), "with it stopped the call arrives, and the other server does not say that it does not:", told)
        check(not self.call("web", "db", "tcp", 5433), "nor does what may not leave")
        self.a.sh("systemctl start oxhive-net")
        check(wait(lambda: self.a.run("nft list table bridge oxhive_seen")[0] == 0, 90), "started again, it looks again")
        self.a.sh("kill -9 $(systemctl show -p MainPID --value oxhive-net)")
        check(not self.call("web", "db", "tcp", 5433) and self.call("web", "db", "tcp", 5432), "the rules stay")
        check(wait(lambda: self.a.api("GET", "/networks")[1].get("state") == "ok", 60), "it comes back by itself")
        check(wait(lambda: self.a.run("nft list table bridge oxhive_seen")[0] == 0, 90), "and goes on noting what is seen")
        self.flows("after it", {("web", "db", "tcp/5432"): True, ("web", "db", "tcp/5433"): False})

    def power(self):
        print("--- the server of whoever calls loses its power")
        # Before anything else, the machine tries what it may not, all the time.
        self.web.run(f"""cat >>/root/at-start <<'END'
rm -f /root/got; while true; do for p in 5432 5433; do timeout 1 bash -c "</dev/tcp/{self.ip['db']}/$p" 2>/dev/null && echo $p >>/root/got; done; sleep 0.2; done &
END
sync""")
        cut = int(self.a.sh("date +%s"))
        self.a.cut_power()
        check(self.db.run("true")[0] == 0, "the machines of the other one go on")
        self.a.start()
        check(self.web.ready(), "its machine starts by itself")
        check(wait(lambda: "5432" in self.web.run("cat /root/got")[1], 180), "and calls again")
        got = self.web.run("sort /root/got | uniq -c")[1]
        check("5433" not in got, "what may not leave never left, from the first moment:", got)
        v = self.a.api("GET", "/networks/seen/red")[1]
        check(any(l["service"] == "tcp/5432" for l in v.get("lines") or []), "what was seen before the cut is there:", len(v.get("lines") or []))
        # It is known when it writes again what it saw, every five minutes.
        on = int(self.a.sh("echo $(($(date +%s) - $(cut -d. -f1 /proc/uptime)))"))
        gaps = lambda: [g for d in self.a.api("GET", "/networks/seen/red")[1].get("days") or [] for g in d["gaps"]]
        check(wait(lambda: any(g[0] <= cut and g[1] >= on for g in gaps()), 420), f"and the time without power, from {cut} to {on}, is told as not seen:", gaps())


def main():
    # They are not close to any limit: with 4 GiB each one has room for its machines.
    with Servers(["a", "b"], image=A.image, memory=4096, cpus=2) as s:
        t = Trial(s)
        t.join()
        t.machines()
        for part in (t.enters, t.leaves, t.follows, t.seen, t.cut, t.killed, t.power):
            part()
        if failed:
            for n in (t.a, t.b):
                print(n.run("journalctl -u oxhive-net -u oxhive-trace --no-pager -n 80; nft list ruleset | head -300")[1])


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--throwaway", action="store_true", required=True)
    for n in ("deb", "image", "inside", "work"):
        p.add_argument(f"--{n}", required=True)
    A = p.parse_args()
    main()
    sys.exit(bool(failed))
