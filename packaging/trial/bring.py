#!/usr/bin/env python3
"""Machines that come from an ESXi, with the package installed here (docs/BRING.md). The ESXi is pretended_esxi.py: no real one is used.

    sudo packaging/trial/bring.py --throwaway --work DIR PART...

`several`: many at once, with one that fails, one that is cancelled, and the network and the address of each card.
`other`: a simulator of vCenter that others wrote (vcsim), which has to be in the work folder.

The pretended ESXi has an address of its own, in a network namespace. Needs KVM and root. Only for a computer that is thrown away after."""
import argparse, hashlib, json, os, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import cards, installed as t
from cards import must
from installed import check, sh, wait
from machines import Node, title

HERE = os.path.dirname(os.path.realpath(__file__))
THERE, LINE = "10.88.0.10", 100e6 / 8
PASSWORD = 'a <password> & "more"'
PVSCSI = "ParaVirtualSCSIController"


class Esxi:
    def __init__(self, work):
        self.at, self.state = f"{work}/esxi", {"session": 1, "cert": 1, "rate": LINE, "on": [], "ran": [], "closed": False}
        os.makedirs(self.at, exist_ok=True)
        for n in (1, 2):
            must("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=esxi.example.com", "-keyout", f"{self.at}/key", "-out", f"{self.at}/cert")
            with open(f"{self.at}/cert{n}.pem", "w") as f:
                f.write(open(f"{self.at}/key").read() + open(f"{self.at}/cert").read())
        self.now()
        self.machines = []
        self.has()
        for c in ("ip netns add esxi", "ip link add esxi0 type veth peer name eth0 netns esxi", "ip addr add 10.88.0.1/24 dev esxi0", "ip link set esxi0 up",
                  f"ip -n esxi addr add {THERE}/24 dev eth0", "ip -n esxi link set lo up", "ip -n esxi link set eth0 up"):
            must(*c.split())
        self.p = subprocess.Popen(["ip", "netns", "exec", "esxi", sys.executable, f"{HERE}/pretended_esxi.py", self.at, THERE])
        time.sleep(2)

    def write(self, name, what):
        with open(f"{self.at}/{name}.new", "w") as f:
            json.dump(what, f)
        os.replace(f"{self.at}/{name}.new", f"{self.at}/{name}")

    def now(self, **change):
        self.state |= change
        self.write("state.json", self.state)

    def has(self, *more):
        self.machines += more
        self.write("machines.json", self.machines)

    def line(self, on):
        must("ip", "-n", "esxi", "link", "set", "eth0", "up" if on else "down")

    def asked(self):
        with open(f"{self.at}/asked") as f:
            return [l.split(" ", 1)[1].strip() for l in f]


def machine(key, name, disks, firmware="bios", networks=("VM Network",), model="VirtualVmxnet3"):
    return {"key": key, "name": name, "firmware": firmware, "disks": [{"file": f, "controller": c} for f, c in disks],
            "cards": [{"model": model, "network": n, "address": f"00:50:56:00:{int(key):02x}:{i + 1:02x}"} for i, n in enumerate(networks)]}


def whole(m, work):
    """The same disks as `ExportVm` gives them."""
    for n, d in enumerate(m["disks"]):
        d["whole"] = f"{work}/{m['key']}-{n}.vmdk"
        must("qemu-img", "convert", "-f", "raw", "-O", "vmdk", "-o", "subformat=streamOptimized", d["file"], d["whole"])
        with open(d["whole"], "rb") as f:
            d["sha1"] = hashlib.file_digest(f, "sha1").hexdigest()
    return m


class Trial:
    def __init__(self, a):
        self.work = a.work
        self.api = Node()
        self.api.login()
        self.esxi = Esxi(a.work)

    def connect(self):
        body = {"kind": "vsphere", "address": THERE, "user": "reader", "password": PASSWORD}
        s, v = self.api.call("POST", "/origins", body)
        if not check(s == 200 and "certificate" in v, "its certificate is shown before anything is sent", s, str(v)[:200]):
            raise SystemExit("no connection")
        s, v = self.api.call("POST", "/origins", body | {"fingerprint": v["certificate"]["sha256"]})
        check(s == 200, "and with it accepted it says its machines", s, str(v)[:300])
        self.origin = v["id"]
        return v

    def bring(self, key, id, networks):
        """The task goes on: it says its number."""
        s, v = self.api.call("POST", f"/origins/{self.origin}/machines/{key}", {"id": id, "networks": networks})
        if s != 202:
            raise SystemExit(f"it is not brought: {s} {v}")
        return v["task"]

    def ended(self, task, seconds=3600):
        return wait(lambda: (lambda x: x if x.get("state") in ("ok", "error") else None)(self.api.call("GET", f"/tasks/{task}")[1]), seconds) or {}

    def one_way(self):
        asked = self.esxi.asked()
        check(not [x for x in asked if x.startswith("CHANGE")], "nothing was asked for that changes something there", [x for x in asked if x.startswith("CHANGE")][:5])


def several(x):
    api, esxi = x.api, x.esxi
    small = f"{x.work}/small.raw"
    with open(small, "wb") as f:
        f.write(os.urandom(150 << 20))
        f.truncate(1 << 30)
    all_ = [whole(machine(str(n), f"small {n}", [(small, PVSCSI)], networks=("lan", "Other")), x.work) for n in range(11, 17)]
    all_[2]["disks"][0]["cut"] = True
    esxi.has(*all_)
    must("systemctl", "enable", "--now", "oxhive-net")
    api.make_networks()
    x.connect()
    title("room")
    r = api.call("POST", f"/origins/{x.origin}/room", {"machines": [{"machine": m["key"]} for m in all_]})[1]
    check(r["fits"] and r["at_once"] == 2, "there is room for the six", r)
    title("six at once")
    began, tasks = time.monotonic(), {}
    for n, m in enumerate(all_):
        nets = [{"card": 0, "mode": "named", "network": "lan", "keep_address": n == 0}, {"card": 1, "mode": "user"}]
        tasks[m["key"]] = x.bring(m["key"], 9520 + n, nets)
    most, waited = 0, False
    listed = lambda: {m["key"]: m for m in api.call("GET", f"/origins/{x.origin}")[1]["machines"]}
    v = listed()
    check(sum(bool(m["arriving"]) for m in v.values()) == 6, "each one has its line", {k: m["arriving"] for k, m in v.items()})
    s, w = api.call("POST", f"/origins/{x.origin}/machines/15/cancel")
    check(s == 204, "one that waits is cancelled", s, w)
    while any(m["arriving"] for m in v.values()) and time.monotonic() - began < 1800:
        v = listed()
        at_once = [m for m in v.values() if m["arriving"] and not m["arriving"]["waiting"]]
        most, waited = max(most, len(at_once)), waited or any(m["arriving"] and m["arriving"]["waiting"] for m in v.values())
        time.sleep(1)
    print(f"    MEASURED: {time.monotonic() - began:.0f} s", flush=True)
    check(most == 2 and waited, "two at a time, and the others wait", most)
    how = {k: x.ended(n, 600) for k, n in tasks.items()}
    check([how[k].get("state") for k in ("11", "12", "13", "14", "15", "16")] == ["ok", "ok", "error", "ok", "error", "ok"], "the one that fails and the one that is cancelled do not stop the others", {k: (v.get("state"), v.get("message")) for k, v in how.items()})
    v = listed()
    check("failed" in v["13"] and v["11"]["here"]["id"] == 9520, "and each line says how it ended", v["13"].get("failed"), v["11"].get("here"))
    title("their networks")
    first, second = api.vm(9520), api.vm(9521)
    check(first["macs"][0] == "00:50:56:00:0b:01" and second["macs"][0] != "00:50:56:00:0c:01", "the address is kept only where it was asked for", first["macs"], second["macs"])
    check([c["mode"] for c in first["settings"]["networks"]] == ["named", "user"] and first["settings"]["networks"][0]["network"] == "lan", "each card is where it was chosen")
    for bad, why in (([{"card": 0, "mode": "named", "network": "nowhere"}], "nowhere"), ([{"card": 0, "mode": "user", "keep_address": True}], "00:50:56:00:0b:01")):
        task = x.bring("11", 9530, bad)
        v = x.ended(task)
        check(v.get("state") == "error" and why in v["message"], "it is refused before anything arrives", v.get("message"))
    for id in (9520, 9521, 9523, 9525):
        r = subprocess.run(["qemu-img", "compare", "-U", "-f", "qcow2", "-F", "raw", f"{cards.MACHINES}/{id}/disk-0.qcow2", small], stdout=subprocess.PIPE, text=True)
        check(r.returncode == 0, id, "its disk is as it was", r.stdout.strip())
    api.turn(9520, "start")
    time.sleep(5)
    check(api.vm(9520)["status"] == "running", "it runs with the network and the address that were chosen", api.vm(9520).get("problem"))
    title("more than there is room for")
    big = f"{x.work}/big.raw"
    # Written, for whoever asks how much it takes, without being it.
    must("fallocate", "-l", "8G", big)
    esxi.has(*[machine(str(n), f"big {n}", [(big, PVSCSI)]) for n in range(21, 61)])
    r = api.call("POST", f"/origins/{x.origin}/room", {"machines": [{"machine": str(n)} for n in range(21, 61)]})[1]
    check(r["fits"] is False, "it is said before any of them comes", r)
    x.one_way()
    api.remove(9520, 9521, 9523, 9525)


def other(x):
    """vcsim answers with its own words: whether they are understood does not depend on what whoever wrote bring.py believes."""
    title("vcsim")
    x.esxi.p.kill()
    for mode in (["-esx"], []):
        p = subprocess.Popen(["ip", "netns", "exec", "esxi", f"{x.work}/vcsim", "-l", f"{THERE}:443", "-autostart=false", *mode])
        try:
            time.sleep(4)
            body = {"kind": "vsphere", "address": THERE, "user": "user", "password": "pass"}
            s, v = x.api.call("POST", "/origins", body)
            if s == 200 and "certificate" in v:
                s, v = x.api.call("POST", "/origins", body | {"fingerprint": v["certificate"]["sha256"]})
            print("   ", s, json.dumps(v)[:1500], flush=True)
            if not check(s == 200 and v["machines"], mode, "its machines are read"):
                continue
            for m in v["machines"][:2]:
                s, d = x.api.call("GET", f"/origins/{v['id']}/machines/{m['key']}")
                print("   ", s, json.dumps(d)[:3000], flush=True)
                check(s == 200 and d["disks"] and d["cards"], mode, "and what one has", m["name"])
            x.api.call("DELETE", f"/origins/{v['id']}")
        finally:
            p.kill()
            p.wait()


def main(a):
    os.makedirs(a.work, exist_ok=True)
    x = Trial(a)
    for part in a.parts:
        try:
            PARTS[part](x)
        except (SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.SubprocessError) as e:
            traceback.print_exc()
            check(False, part, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", f"grep -v Password: /var/lib/oxhive/logs/vm.log | tail -80; tail -n 20 {cards.MACHINES}/*/qemu.log; tail -n 15 {a.work}/esxi/asked; df -h; journalctl --no-pager -k | grep -i denied | tail"))


PARTS = {"several": several, "other": other}
if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("parts", nargs="+", choices=PARTS, metavar="PART")
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    main(a)
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:300] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
