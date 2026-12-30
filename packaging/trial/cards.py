#!/usr/bin/env python3
"""The network cards of real systems on their first starts, with the package installed here and a cloud image of Ubuntu.

    sudo packaging/trial/cards.py --throwaway --image noble-server-cloudimg-amd64.img --work DIR

One machine has a card where the node gives the addresses and another with a fixed one, and later a third. Another
machine is as those configured before Oxhive set up every card: what was changed by hand in it has to stay until it is
saved again. In both, what somebody wrote in a file of their own stays. A third one is new, and somebody follows old
notes in it: a file of their own for the second card, by its address (MAC), when it is already set up. netplan then
waits two minutes at each start for a card with the name from before, until that file is deleted.

Each start writes down inside what it sees and shuts down, and it is read from the disk. Needs KVM, nftables and root.
Only for a computer that is thrown away after: it changes its networks and makes machines."""
import argparse, http.client, json, os, re, subprocess, sys

sys.dont_write_bytecode = True
import installed as t
from installed import check, sh, wait

LAN, DB, INSIDE = "10.60.0.", "10.61.0.", "10.62.0."
HAND, OWN = DB + "99", LAN + "77"
NOTED = 9103
MACHINES = "/var/lib/oxhive/vms"

# Inside of the machine, at each start.
GUEST = r"""#!/usr/bin/python3
import glob, json, os, subprocess, time
def sh(*a):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    return r.stdout.strip()
def read(p):
    try:
        return open(p).read()
    except OSError as e:
        return str(e)
FILE = "/etc/netplan/50-cloud-init.yaml"
at = "/var/lib/trial"
os.makedirs(at, exist_ok=True)
n = len(glob.glob(at + "/start-*.json")) + 1
state = sh("cloud-init", "status", "--wait", "--format", "json")
time.sleep(5)
cards = {}
for c in json.loads(sh("ip", "-j", "addr")):
    if c["ifname"] != "lo":
        cards[c["ifname"]] = {"mac": c["address"], "ips": sorted("%s/%s" % (a["local"], a["prefixlen"]) for a in c["addr_info"] if a["family"] == "inet")}
times = dict(l.split("=", 1) for l in sh("systemctl", "show", "systemd-networkd-wait-online.service", "-p", "Result", "-p", "InactiveExitTimestampMonotonic", "-p", "ActiveEnterTimestampMonotonic").splitlines())
seen = {
    "cloud_init": state, "cards": cards, "routes": json.loads(sh("ip", "-j", "-4", "route", "show", "default") or "[]"),
    "instance": read("/var/lib/cloud/data/instance-id").strip(), "file": read(FILE), "own": read("/etc/netplan/60-inside.yaml"),
    "search": sh("resolvectl", "domain"), "waited": times, "asked": sh("systemctl", "cat", "systemd-networkd-wait-online.service"), "user": sh("id", "trial"), "host": sh("hostname"),
}
if n == 1:
    second = next(name for name, c in cards.items() if c["mac"].startswith("52:54:00:10:"))
    own = "    eth0:\n      addresses: [OWN/24]\n"
if n == 1 and seen["host"] == "cards-NOTED":
    own = "    inside:\n      match: {macaddress: \"%s\"}\n      dhcp4: true\n" % cards[second]["mac"]
elif n == 1:
    # Somebody changes the file of cloud-init for the second card, by the name that it has, and writes one of their own.
    seen["by_hand"] = second + " " + sh("netplan", "set", "--origin-hint", "50-cloud-init", "ethernets.%s.addresses=[HAND/24]" % second)
    seen["file_after"] = read(FILE)
if n == 1:
    with open("/etc/netplan/60-inside.yaml", "w") as f:
        f.write("network:\n  version: 2\n  ethernets:\n" + own)
    os.chmod("/etc/netplan/60-inside.yaml", 0o600)
elif n == 2 and seen["host"] == "cards-NOTED":
    os.remove("/etc/netplan/60-inside.yaml")
with open("%s/start-%d.json" % (at, n), "w") as f:
    json.dump(seen, f)
os.sync()
subprocess.run(["systemctl", "poweroff"])
""".replace("HAND", HAND).replace("OWN/", OWN + "/").replace("NOTED", str(NOTED))

UNIT = """[Unit]
Description=Trial of the network cards
[Service]
ExecStart=/usr/local/sbin/trial-cards
[Install]
WantedBy=multi-user.target
"""


def must(*a):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise SystemExit(f"{' '.join(a)}: {r.stdout.strip()}")
    return r.stdout.strip()


class Disk:
    """The first partition of an image, as a folder."""

    def __init__(self, image, work, write=False):
        self.image, self.raw, self.at, self.write = image, f"{work}/disk.raw", f"{work}/mounted", write

    def __enter__(self):
        must("qemu-img", "convert", "-O", "raw", self.image, self.raw)
        self.loop = must("losetup", "-fP", "--show", self.raw)
        must("udevadm", "settle")
        os.makedirs(self.at, exist_ok=True)
        try:
            # One that was stopped by force has changes pending, and a disk that is only read cannot take them.
            must("mount", "-o", "rw" if self.write else "ro,noload", self.loop + "p1", self.at)
        except BaseException:
            self.close()
            raise
        return self.at

    def close(self):
        must("losetup", "-d", self.loop)
        if not self.write:
            os.remove(self.raw)

    def __exit__(self, *_):
        must("umount", self.at)
        self.close()


def prepare(image, work):
    """The cloud image with the program that looks, to be imported."""
    d = Disk(image, work, write=True)
    with d as root:
        for path, text, mode in (("usr/local/sbin/trial-cards", GUEST, 0o755), ("etc/systemd/system/trial-cards.service", UNIT, 0o644)):
            with open(f"{root}/{path}", "w") as f:
                f.write(text)
            os.chmod(f"{root}/{path}", mode)
        wants = f"{root}/etc/systemd/system/multi-user.target.wants"
        os.makedirs(wants, exist_ok=True)
        os.symlink("/etc/systemd/system/trial-cards.service", f"{wants}/trial-cards.service")
    must("qemu-img", "convert", "-O", "qcow2", d.raw, f"{work}/ready.qcow2")
    os.remove(d.raw)
    return f"{work}/ready.qcow2"


class Node(t.Api):
    def login(self):
        first = wait(t.password)
        s = wait(lambda: self.call("POST", "/login", {"user": "admin", "password": first})[0] == 200)
        if not s:
            raise SystemExit("the page does not let the administrator in")

    def do(self, method, path, body=None):
        """A task that has to end well."""
        s, v = self.call(method, path, body)
        if s == 202:
            def ended():
                x = self.call("GET", f"/tasks/{v['task']}")[1]
                return x if isinstance(x, dict) and x.get("state") in ("ok", "error") else None
            v = wait(ended, 600)
        if s not in (200, 202, 204) or (s == 202 and (not v or v["state"] != "ok")):
            raise SystemExit(f"{method} {path}: {s} {v}")
        return v

    def upload(self, name, path):
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=600)
        with open(path, "rb") as f:
            c.request("PUT", f"/api/imports/{name}", f, {"x-oxhive": "1", "cookie": self.cookie, "content-length": str(os.path.getsize(path))})
            r = c.getresponse()
        if r.status >= 300:
            raise SystemExit(f"the image is not taken: {r.status} {r.read()[:500]}")

    def networks(self):
        def there():
            s, v = self.call("GET", "/networks")
            return v["data"] if s == 200 and v["state"] == "ok" else None
        v = wait(there)
        if not v:
            raise SystemExit(f"no networks: {self.call('GET', '/networks')}")
        return v

    def make_networks(self):
        now = self.networks()
        intent, here = now["intent"], {"local": {"node": now["node"]}}
        intent["networks"] = [
            {"name": "lan", "kind": here, "cidrs": [LAN + "0/24"], "gateway": LAN + "1", "dhcp": {"names": True}},
            {"name": "inside", "kind": here, "cidrs": [INSIDE + "0/24"], "gateway": INSIDE + "1", "dhcp": {"names": True}},
            {"name": "db", "kind": here, "cidrs": [DB + "0/24"]},
        ]
        self.do("PUT", "/networks", {"revision": now["revision"], "intent": intent})
        pending = self.networks()["pending"]
        if pending:
            self.do("POST", "/networks/confirm", {"id": pending["id"]})

    def machine(self, id, image, second):
        """Two cards. In the first one the node gives the addresses."""
        name = f"cards-{id}.qcow2"
        self.upload(name, image)
        self.do("POST", f"/imports/{name}", {"id": id, "name": f"cards-{id}", "cores": 2, "memory_mib": 1536, "bus": "virtio", "guest": guest(id)})
        # The slot of the first card is kept: its name comes from it.
        self.settings(id, lambda s: s.update(networks=[{"mode": "named", "network": "lan", "slot": s["networks"][0]["slot"]}, {"mode": "named", **second}]))

    def settings(self, id, change):
        s = self.call("GET", f"/vms/{id}")[1]["settings"]
        change(s)
        self.do("PUT", f"/vms/{id}", s)

    def turn(self, id, n, work):
        """Starts it, waits until it shuts down by itself, and brings what it saw."""
        self.do("POST", f"/vms/{id}/power/start")
        off = wait(lambda: self.call("GET", f"/vms/{id}")[1].get("status") == "stopped", 600)
        if not off:
            self.do("POST", f"/vms/{id}/power/stop")
        with Disk(f"{MACHINES}/{id}/disk-0.qcow2", work) as root:
            try:
                with open(f"{root}/var/lib/trial/start-{n}.json") as f:
                    seen = json.load(f)
            except (OSError, ValueError) as e:
                seen = None
                print(f"nothing of start {n}: {e}")
            if not off or not seen:
                for f in ("cloud-init.log", "cloud-init-output.log"):
                    print(f"--- {f}\n" + sh("tail", "-n", "120", f"{root}/var/log/{f}"))
                print(sh("journalctl", "--no-pager", "-n", "200", "-D", f"{root}/var/log/journal"))
        if not check(off and seen, id, f"start {n} ends by itself"):
            raise SystemExit("it cannot go on")
        print(json.dumps(seen, indent=1))
        return seen


def guest(id):
    return {"hostname": f"cards-{id}", "user": "trial", "agent": False, "network": {"mode": "dhcp"}}


def ips(seen, card):
    return seen["cards"].get(card, {}).get("ips", [])


def in_lan(seen):
    """The addresses that the node gave to the first card."""
    return [a for a in ips(seen, "eth0") if a.startswith(LAN) and a != OWN + "/24"]


def calm(id, seen, n, noted=False):
    """Whatever the start is: cloud-init without errors, and nothing waited for in vain. Only with the old notes there may be a name that no card has."""
    s = json.JSONDecoder().raw_decode(seen["cloud_init"][max(seen["cloud_init"].find("{"), 0):])[0]
    check(s["status"] == "done" and not s["errors"], id, f"start {n}: cloud-init ends well", s["status"], s["errors"], s.get("recoverable_errors"))
    w = seen["waited"]
    began, ended = (int(w[k]) for k in ("InactiveExitTimestampMonotonic", "ActiveEnterTimestampMonotonic"))
    took = (ended - began) / 1e6
    nobody = sorted(set(re.findall(r"-i ([^\s:]+)", seen["asked"])) - set(seen["cards"]))
    if noted and nobody:
        check(w["Result"] == "exit-code" and began and not ended, id, f"start {n}: the network is waited for in vain, for a name that no card has", nobody, w["Result"])
    else:
        check(w["Result"] == "success" and began and 0 <= took < 30, id, f"start {n}: the network is waited for {took:.1f} s", w["Result"], nobody)
    r = seen["routes"]
    check(len(r) == 1 and r[0]["dev"] == "eth0" and r[0].get("gateway") == LAN + "1", id, f"start {n}: one way out, by the first card", r)
    check(len(in_lan(seen)) == 1, id, f"start {n}: the first card has the address that the node gives", ips(seen, "eth0"))


def main(a):
    os.makedirs(a.work, exist_ok=True)
    ready = prepare(a.image, a.work)
    api = Node()
    api.login()
    api.make_networks()

    new, fixed = 9101, DB + "5"
    api.machine(new, ready, {"network": "db", "addresses": [fixed]})
    one = api.turn(new, 1, a.work)
    calm(new, one, 1)
    check(ips(one, "eth1") == [fixed + "/24"], new, "the second card has its fixed address", one["cards"])
    check("lan.internal" in one["search"], new, "it looks for the names of its network", one["search"])
    check("trial" in one["user"] and "sudo" in one["user"] and one["host"] == f"cards-{new}", new, "the user and the name", one["user"], one["host"])
    check(HAND in one["file_after"], new, "the file of cloud-init was changed by hand", one["by_hand"])

    api.settings(new, lambda s: s["networks"].append({"mode": "user"}))
    two = api.turn(new, 2, a.work)
    calm(new, two, 2)
    check(len(ips(two, "eth2")) == 1, new, "the card that was added is set up on the next start", two["cards"])
    check(ips(two, "eth1") == [fixed + "/24"] and HAND not in two["file"], new, "what was changed in the file of cloud-init is gone, as the page says", ips(two, "eth1"))
    check(OWN in two["own"] and OWN + "/24" in ips(two, "eth0"), new, "the file of their own stays, and counts", ips(two, "eth0"))
    check(in_lan(one) == in_lan(two) and one["instance"] == two["instance"], new, "it is the same system with the same address", one["instance"], two["instance"])

    # As a version before kept it: without saying that it follows its cards.
    old, fixed = 9102, DB + "6"
    api.machine(old, ready, {"network": "db", "addresses": [fixed]})
    sh("systemctl", "stop", "oxhive.service")
    at = f"{MACHINES}/{old}/config.json"
    with open(at) as f:
        v = json.load(f)
    check(v["guest"].pop("follows", None) is True, old, "the mark of the new ones is where this trial takes it from")
    v["guest"].pop("cards", None)
    with open(at, "w") as f:
        json.dump(v, f)
    sh("systemctl", "start", "oxhive.service")
    api.login()
    one = api.turn(old, 1, a.work)
    calm(old, one, 1)
    name = one["by_hand"].split()[0]
    check(name != "eth1" and not ips(one, name), old, "only the first card is set up, as then", one["cards"])
    check(HAND in one["file_after"], old, "its second card is set up by hand in the file of cloud-init", one["by_hand"])

    two = api.turn(old, 2, a.work)
    calm(old, two, 2)
    check(two["file"] == one["file_after"], old, "nobody touches that file")
    check(ips(two, name) == [HAND + "/24"], old, "the second card keeps its name and what was written for it", two["cards"])
    check(OWN + "/24" in ips(two, "eth0"), old, "and the file of their own counts", ips(two, "eth0"))

    api.do("PUT", f"/vms/{old}/guest", guest(old))
    three = api.turn(old, 3, a.work)
    calm(old, three, 3)
    check(three["instance"] != two["instance"] and ips(three, "eth1") == [fixed + "/24"], old, "saved again, all its cards are set up", three["cards"])
    check(HAND not in three["file"] and OWN + "/24" in ips(three, "eth0"), old, "only the file of cloud-init is written again", three["file"])

    api.machine(NOTED, ready, {"network": "inside"})
    one = api.turn(NOTED, 1, a.work)
    calm(NOTED, one, 1)
    mine = ips(one, "eth1")
    check(len(mine) == 1 and mine[0].startswith(INSIDE), NOTED, "the second card has the address that the node gives", one["cards"])
    two = api.turn(NOTED, 2, a.work)
    # The network of that card has a way out too, and the file of their own does not say that it is not to be used.
    calm(NOTED, two, 2, noted=True)
    check("inside:" in two["own"] and ips(two, "eth1") == mine, NOTED, "with the old notes followed, it goes on the same", two["cards"], two["own"])
    three = api.turn(NOTED, 3, a.work)
    calm(NOTED, three, 3)
    check("inside:" not in three["own"] and ips(three, "eth1") == mine, NOTED, "without that file nothing is waited for, and its address is the same", three["cards"])
    for id in (new, old, NOTED):
        api.do("DELETE", f"/vms/{id}")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--work", required=True)
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    try:
        main(a)
    except SystemExit as e:
        check(False, e)
    if t.failed:
        print(sh("journalctl", "--no-pager", "-n", "150", "-u", "oxhive.service", "-u", "oxhive-net.service").replace(t.password() or "\0", "(hidden)"))
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60"))
    print(f"{len(t.failed)} failed")
    sys.exit(bool(t.failed))
