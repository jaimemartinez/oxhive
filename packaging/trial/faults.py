#!/usr/bin/env python3
"""Provokes the faults that the chapter "Find a fault" of the guide tells, sees that Oxhive says what the chapter says, and mends them as it says:
a machine that does not start its system, one that nobody reaches, one that is slow, a node without memory, backups that fail and moves that do not go.

    sudo packaging/trial/faults.py --deb FILE --image DEBIAN [--old OLD] [--only system,reach,...]

In three separate servers of servers.py. The third one is only to run out of memory. The second one has another processor and no virtualization. DEBIAN is the one called `generic`, which is
also what the machines have inside. OLD is an oxhive-vm that says that it knows nothing new, as those of before. What is on the screens is read
with tesseract, and the pictures stay in SHOTS. It ends with 0 if everything was as the chapter says, with 1 if something was not (FAIL), and with 2
if the trial itself broke and proves nothing (BROKE)."""
import argparse, base64, json, os, re, subprocess, sys, time, traceback, urllib.request

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from inside import OBEYS, Inside, bring, image, machine
import installed
from servers import Disk, Servers, check, failed, running, say, until

installed.failed = failed
broke = []

SHOTS = os.environ.get("SHOTS", "shots")
IN = 20000
# A disk that only the old firmware can start: it writes three words, and waits.
HELLO = bytes([0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x18, 0x7C, 0xAC, 0x84, 0xC0, 0x74, 0x09, 0xB4, 0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0xEB, 0xF2, 0xF4, 0xEB, 0xFD]) + b"SYSTEM IS HERE\0"


def screen(s, id, name):
    """What a person reads on the screen of the machine."""
    os.makedirs(SHOTS, exist_ok=True)
    s.api("GET", "/vms")
    file = f"{SHOTS}/{name}.png"
    with urllib.request.urlopen(urllib.request.Request(f"{s.page()}/api/vms/{id}/screen", headers={"cookie": s.cookie, "x-oxhive": "1"}), timeout=30) as r:
        open(file, "wb").write(r.read())
    subprocess.run(["convert", file, "-resize", "200%", "-colorspace", "Gray", "-negate", "/var/tmp/read.png"], check=False)
    return subprocess.run(["tesseract", "/var/tmp/read.png", "-", "--psm", "6"], capture_output=True, text=True).stdout


def shows(s, id, name, words, limit=120):
    seen = [""]

    def there():
        seen[0] = screen(s, id, name)
        return re.search(words, seen[0], re.I)
    try:
        good = until(name, there, limit, 3)
    except Exception:
        good = None
    check(good, f"{name}: the screen says {words!r}", "" if good else seen[0][-600:])


def shot(server, name, *what):
    r = subprocess.run(["node", f"{HERE}/faults.mjs", name, *map(str, what)], env=os.environ | {"PAGE": server.page(), "PASSWORD": server.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "in the page:", name, *what, "" if r.returncode == 0 else "\n" + r.stdout[-2500:])
    for g in re.findall(r"^READ (.*)$", r.stdout, re.M):
        say("    ", json.loads(g).replace("\n", " | ")[:1500])


def order(s, id, command, limit=60):
    """Inside of a machine that `inside.py` prepared, through its published port."""
    s.sh(f"cat >/root/order-{id}", input=command)
    code, said = s.run(f"curl -sS -m {limit} -D /root/head-{id} --data-binary @/root/order-{id} http://127.0.0.1:{IN + id}/ && grep -qi '^x-code: 0' /root/head-{id}", limit + 10)
    return code, said


def tell(s, id, command, limit=60):
    """The same, for what has to be done before there is anything to look at."""
    code, said = order(s, id, command, limit)
    if code:
        raise RuntimeError(f"machine {id} did not do {command[:120]!r}, so what follows proves nothing: {code} {said.strip()[-300:]}")
    return said


def boots(s, id, limit=300):
    try:
        return until(f"machine {id} obeys", lambda: order(s, id, "true", 5)[0] == 0, limit, 2)
    except Exception:
        return False


WAY = lambda id: [{"mode": "user", "forwards": [{"host": IN + id, "guest": 99}]}]


def empty(s, id, name, firmware="bios", **more):
    s.must("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": 256, "firmware": firmware, "networks": [], **more}, "disks": [{"size_gib": 1}]})


def gone(s, *ids):
    for id in ids:
        s.task("POST", f"/vms/{id}/power/stop")
        s.must("DELETE", f"/vms/{id}")


def disk_of(s, id):
    return s.sh(f"find /var/lib/oxhive/vms/{id} -name '*.qcow2'").split()[0]


# ---- 5. It is on and its system does not start ----

def system(s, o):
    empty(s, 120, "nothing-old")
    empty(s, 121, "nothing-new", "uefi")
    for id in (120, 121):
        s.must("POST", f"/vms/{id}/power/start")
    shows(s, 120, "empty-bios", r"No bootable device")
    shows(s, 121, "empty-uefi", r"Shell ?>|No bootable|Boot Failed|not found", 200)
    gone(s, 121)

    s.must("POST", "/vms/120/power/stop")
    s.sh("base64 -d >/tmp/hello && chmod 644 /tmp/hello", input=base64.b64encode(HELLO.ljust(510, b"\0") + b"\x55\xaa").decode())
    s.sh(f"runuser -u oxhive -- qemu-io -f qcow2 -c 'write -s /tmp/hello 0 512' {disk_of(s, 120)}")
    s.must("POST", "/vms/120/power/start")
    shows(s, 120, "old-with-bios", "SYSTEM IS HERE")
    for firmware, words in (("uefi", r"Shell ?>|No bootable|Boot Failed|not found"), ("bios", "SYSTEM IS HERE")):
        s.must("POST", "/vms/120/power/stop")
        x = s.must("GET", "/vms/120")["settings"]
        s.must("PUT", "/vms/120", x | {"firmware": firmware})
        s.must("POST", "/vms/120/power/start")
        shows(s, 120, f"old-changed-to-{firmware}", words, 200)
    gone(s, 120)


def driver(s, o):
    """A system that only has the drivers of the computer where it was."""
    bring(s, 122, "elsewhere", 768, bus="sata")
    x = s.must("GET", "/vms/122")["settings"]
    s.must("PUT", "/vms/122", x | {"networks": WAY(122)})
    s.must("POST", "/vms/122/power/start")
    if not check(boots(s, 122), "with SATA, it starts"):
        return
    code, said = order(s, 122, "sed -i s/^MODULES=.*/MODULES=dep/ /etc/initramfs-tools/initramfs.conf; rm -f /etc/initramfs-tools/conf.d/driver-policy; printf 'blacklist virtio_blk\\n' >/etc/modprobe.d/none.conf; sed -i 's/console=ttyS0[^ \"]*//g' /etc/default/grub /etc/default/grub.d/*; update-grub 2>/dev/null; update-initramfs -u && lsinitramfs /boot/initrd.img-$(uname -r) | grep -c virtio_blk; sync", 200)
    say("its starting files now have virtio_blk this number of times:", said.strip().split("\n")[-1])
    s.must("POST", "/vms/122/power/stop")
    s.sh(f"qemu-img convert -O qcow2 {disk_of(s, 122)} /root/other.qcow2", 300)
    gone(s, 122)
    for id, bus, fine in ((123, "virtio", False), (124, "sata", True)):
        bring(s, id, f"other-{bus}", 768, "other.qcow2", bus=bus)
        x = s.must("GET", f"/vms/{id}")["settings"]
        s.must("PUT", f"/vms/{id}", x | {"networks": WAY(id)})
        s.must("POST", f"/vms/{id}/power/start")
        if fine:
            check(boots(s, id), "imported again with SATA, it starts")
        else:
            shows(s, id, "without-its-driver", r"does not exist|Dropping to a shell|initramfs|unable to mount", 200)
        gone(s, id)
    check("other.qcow2" not in [i["name"] for i in s.must("GET", "/imports")], "what was imported is no longer in the list")
    s.sh("rm /root/other.qcow2")


def signed(s, o):
    bring(s, 125, "signed", 768, firmware="uefi")
    s.must("PUT", "/vms/125/security", {"secure_boot": True, "tpm": False})
    x = s.must("GET", "/vms/125")["settings"]
    s.must("PUT", "/vms/125", x | {"networks": WAY(125)})
    s.must("POST", "/vms/125/power/start")
    if not check(boots(s, 125, 600), "a signed system starts with Secure Boot"):
        say("its screen:", screen(s, 125, "signed-does-not-start").strip()[-600:])
        return
    # One letter of a text that no computer reads: it works the same, and its signature is no longer good.
    code, said = order(s, 125, """dmesg | grep -i 'secure boot'; for f in $(find /boot/efi -iname 'shim*.efi' -o -iname 'boot*.efi'); do
        python3 - $f <<'END'
import sys
b = open(sys.argv[1], "rb").read(); assert b"DOS mode" in b
open(sys.argv[1], "wb").write(b.replace(b"DOS mode", b"DOS Mode", 1))
END
        echo $f; done; sync""")
    say(said.strip().replace("\n", " | "))
    s.must("POST", "/vms/125/power/stop")
    s.must("POST", "/vms/125/power/start")
    shows(s, 125, "not-signed", r"Access Denied|Security Violation|Secure ?Boot|Shell ?>|No bootable|Boot Failed", 200)
    check(not boots(s, 125, 60), "it does not start")
    s.must("POST", "/vms/125/power/stop")
    s.must("PUT", "/vms/125/security", {"secure_boot": False, "tpm": False})
    s.must("POST", "/vms/125/power/start")
    check(boots(s, 125), "without Secure Boot it starts")
    # Its last backup, beside it.
    s.must("POST", "/vms/125/backups", None, 900)
    order(s, 125, "find /boot -iname '*.efi' -delete; rm -rf /boot/grub /boot/vmlinuz*; sync")
    s.must("POST", "/vms/125/power/stop")
    s.must("POST", "/vms/125/power/start")
    check(not boots(s, 125, 90), "somebody broke it, and it does not start")
    last = max((b for b in s.must("GET", "/backups")["items"] if b["vm"] == 125), key=lambda b: b["created"])
    s.must("POST", f"/backups/{last['id']}/restore", {"id": 126}, 900)
    s.must("POST", "/vms/125/power/stop")
    s.must("POST", "/vms/126/power/start")
    check(boots(s, 126), "another machine from its last backup starts, and the first one was not touched")
    gone(s, 125, 126)


# ---- 6. Nobody reaches the machine ----

class Nets:
    def __init__(self, s):
        self.s = s

    def now(self):
        return self.s.must("GET", "/networks")["data"]

    def change(self, f, keep=True):
        v = self.now()
        f(v["intent"])
        self.s.must("PUT", "/networks", {"revision": v["revision"], "intent": v["intent"], "accept_risk": True})
        if keep and (p := self.now().get("pending")):
            self.s.must("POST", "/networks/confirm", {"id": p["id"]})

    def ask(self, one, other, service, words):
        status, v = self.s.api("POST", "/networks/explain", {"from": one, "to": other, "service": service})
        # The versions of before said VM where the page now says machine.
        check(words in json.dumps(v).replace("this VM may", "this machine may"), f"asked in Networks, {one} to {other} on {service}:", v)


def reach(s, o):
    s.packages("nftables", "curl")
    s.sh("systemctl enable --now oxhive-net")
    until("its networks", lambda: s.must("GET", "/networks")["state"] == "ok", 90)
    n = Nets(s)
    node = n.now()["node"]
    n.change(lambda i: i["networks"].extend([{"name": "office", "kind": {"local": {"node": node}}, "cidrs": ["10.8.0.0/24"], "dhcp": {}}, {"name": "apart", "kind": {"local": {"node": node}}, "cidrs": ["10.9.0.0/24"]}]))
    web, data, lone = Inside(s, 100, "web", "office"), Inside(s, 101, "data", "office"), Inside(s, 102, "lone", "apart")
    for m in (web, data, lone):
        m.start()
    if not all([check(m.ready(), m.name, "has started") for m in (web, data, lone)]):
        return
    card = "c=$(ls /sys/class/net | grep '^e' | tail -1); ip link set $c up; "
    say("what a machine says of its address in a network that gives none:", lone.run(card + "sleep 20; ip -br address")[1].replace("\n", " | "))
    check("10.9.0." not in lone.run("ip -br address")[1], "nobody gave it one")
    for m in (web, data):
        m.serve()

    # NAT: it goes out, and its published port is only of the server itself.
    check(web.run("getent hosts deb.debian.org && python3 -c \"import urllib.request as u; print(u.urlopen('http://deb.debian.org/', timeout=20).status)\"")[0] == 0, "with NAT it goes out")
    check(s.run(f"curl -sS -m 5 -d true http://127.0.0.1:{IN + 100}/")[0] == 0, "its published port answers in the server")
    check(o.run(f"curl -sS -m 5 -d true http://{s.ip}:{IN + 100}/")[0] != 0, "and not from another computer")

    check(not web.call(data, "tcp", 5432), "without a rule, web does not reach data")
    n.ask("vm-100", "vm-101", "tcp/5432", "No rule allows it and inbound traffic is denied by default")
    n.ask("vm-100", "vm-102", "tcp/5432", "They share no network and Oxhive does not route between networks")
    n.ask("vm-100", "198.51.100.7", "tcp/443", "is not connected to any physical network, so there is no path to the outside")

    def rules(i):
        i["groups"] += [{"name": "callers", "vms": ["vm-100"]}, {"name": "data", "vms": ["vm-101"]}]
        i["rules"] += [{"name": "sql", "from": {"group": "callers"}, "to": "data", "services": ["tcp/5432", "tcp/8000", "tcp/8001", "icmp"]}]
    n.change(rules)
    check(web.call(data, "tcp", 5432), "with a rule it does")
    status, v = s.api("POST", "/networks/explain", {"from": "vm-100", "to": "vm-101", "service": "tcp/5432"})
    say("and it says:", v)

    # A service that only answers to itself, and the wall of the machine.
    data.run("cd /tmp; setsid python3 -m http.server --bind 127.0.0.1 8000 >/dev/null 2>&1 & setsid python3 -m http.server 8001 >/dev/null 2>&1 & sleep 2")
    look = lambda port: web.run(f"python3 -c \"import urllib.request as u; u.urlopen('http://{data.ip}:{port}/', timeout=4)\"")[0] == 0
    check(not look(8000) and look(8001), "a service on 127.0.0.1 answers only to itself:", [l for l in data.run("ss -ltn")[1].split("\n") if ":800" in l])
    data.run("nft 'add table inet own; add chain inet own in { type filter hook input priority 0; }; add rule inet own in tcp dport 8001 drop'")
    check(not look(8001), "the firewall of the machine is another one")
    n.ask("vm-100", "vm-101", "tcp/8001", "sql")
    data.run("nft delete table inet own")
    check(look(8001), "without it, it answers")

    # An address that is not its own.
    ping = lambda extra="": web.run(f"ping {extra} -c 2 -W 2 {data.ip}")[0] == 0
    check(ping(), "they reach each other with ping")
    dev = web.run(f"basename $(dirname $(grep -il {web.mac} /sys/class/net/*/address))")[1].strip()
    web.run(f"ip addr add 10.8.0.200/24 dev {dev}")
    check(not ping("-I 10.8.0.200"), "with an address that is not its own, nothing passes")
    status, v = s.api("POST", "/networks/explain", {"from": "vm-100", "to": "vm-101", "service": "tcp/5432"})
    check('"verdict": "allowed"' in json.dumps(v), "and Networks answers for the address that it should have:", v)
    passes = lambda: web.run(f"python3 -c \"import socket; s = socket.socket(); s.settimeout(4); s.bind(('10.8.0.200', 0)); s.connect(('{data.ip}', 5432)); assert s.recv(9)\"")[0] == 0
    check(not passes(), "the service that has a rule does not answer to that address either")

    # Giving addresses is only for whom may do it, and a router uses those of others.
    def card(**more):
        web_card = s.must("GET", "/vms/100")["settings"]
        web_card["networks"][1] |= more
        s.must("PUT", "/vms/100?at=now", web_card)
    status, v = s.task("PUT", "/vms/100?at=now", (lambda x: x | {"networks": [x["networks"][0], x["networks"][1] | {"dhcp_server": True}]})(s.must("GET", "/vms/100")["settings"]))
    check("On office the addresses are given by Oxhive: turn off serving DHCP on this card" in str(v), "where Oxhive gives the addresses, no machine may:", v)
    card(any_address=True)
    check(until("with the protection off it passes", passes, 30), "a card of a router may use another address")
    card(any_address=False)
    check(until("with the protection on it does not", lambda: not passes(), 30), "and with the protection on again it may not")
    web.run(f"ip addr del 10.8.0.200/24 dev {dev}")
    say("the size that passes:", {size: web.run(f"ping -M do -s {size} -c 1 -W 2 {data.ip}")[0] == 0 for size in (1472, 1372, 1372 + 101)})
    web.run(f"ip link set {dev} mtu 1400")
    big, small = (web.run(f"ping -M do -s {size} -c 1 -W 2 {data.ip}")[0] == 0 for size in (1472, 1372))
    check(small and not big, "with a smaller MTU, 1472 does not pass and 1372 does")
    web.run(f"ip link set {dev} mtu 1500")

    # A rule that covers only one of the addresses that it may use.
    for id, card in ((103, {"any_address": True}), (104, {})):
        empty(s, id, f"some-{id}")
        s.must("PUT", f"/vms/{id}", s.must("GET", f"/vms/{id}")["settings"] | {"networks": [{"mode": "named", "network": "apart", **card}]})
        s.must("POST", f"/vms/{id}/power/start")
    n.change(lambda i: (i["groups"].append({"name": "some", "vms": ["vm-104"]}), i["rules"].append({"name": "one", "from": {"cidr": "10.9.0.77/32"}, "to": "some", "services": ["tcp/5433"]})))
    n.ask("vm-103", "vm-104", "udp/68", "The protection of the card stops it (this machine may not serve DHCP)")
    giver = s.must("GET", "/vms/103")["settings"]
    giver["networks"][0]["dhcp_server"] = True
    s.must("PUT", "/vms/103?at=now", giver)
    n.ask("vm-103", "vm-104", "udp/68", "No rule allows it and inbound traffic is denied by default")
    n.ask("vm-103", "vm-104", "tcp/5433", "covers only some of the IPs the source may use; give it fixed IPs")
    gone(s, 103, 104)

    # A bridge to a cable where there is another computer.
    s.sh("ip link add br8 type bridge; ip link set br8 up; ip link set ox1 up master br8")
    o.sh("ip addr add 10.87.8.2/24 dev ox1; ip link set ox1 up")
    machine(s, 105, "bridged", [*WAY(105), {"mode": "bridge", "bridge": "br8"}], 512)
    status, v = s.task("POST", "/vms/105/power/start")
    if status != 202 or v["state"] != "ok":
        say("a bridge that QEMU was not told that it may use:", v)
        s.sh("mkdir -p /etc/qemu; echo 'allow br8' >>/etc/qemu/bridge.conf; chmod 644 /etc/qemu/bridge.conf; chmod u+s $(ls /usr/lib/qemu/qemu-bridge-helper /usr/libexec/qemu-bridge-helper 2>/dev/null | head -1)")
        s.must("POST", "/vms/105/power/start")
    if check(boots(s, 105), "the one on a bridge has started"):
        order(s, 105, "c=$(ls /sys/class/net | grep '^e' | tail -1); ip link set $c up; ip addr add 10.87.8.5/24 dev $c")
        check(o.run("ping -c 3 -W 2 10.87.8.5")[0] == 0, "with a bridge, another computer reaches it")
        check(order(s, 105, "ping -c 3 -W 2 10.87.8.2")[0] == 0, "and it reaches the other computer")
        check(o.run("curl -sS -m 5 -d true http://10.87.8.5:99/")[0] == 0, "and its services, without any rule")
    gone(s, 105)

    # Somebody changes the node by another way.
    link = s.sh("ls /sys/class/net").split()
    say("cards of the server:", *link)
    table = next(l.split(None, 1)[1] for l in s.sh("nft list tables").split("\n") if "bridge" in l and "oxhive" in l)
    s.sh(f"nft delete table {table}")
    until("it is noticed", lambda: any(x.get("problems") for x in self_problems(n)), 120)
    say("somebody took the rules of the node away:", json.dumps(n.now().get("problems"))[:600])
    shot(s, "repair")
    until("it is as it was decided", lambda: not any(x.get("problems") for x in self_problems(n)), 60)
    check(web.call(data, "tcp", 5432) and not web.call(data, "tcp", 5434), "repaired: what passed passes, and what did not does not")

    # A change that nobody keeps.
    later = {"name": "later", "kind": {"local": {"node": node}}, "cidrs": ["10.7.0.0/24"]}
    names = lambda: [x["name"] for x in n.now()["intent"]["networks"]]
    n.change(lambda i: i["networks"].append(later), keep=False)
    began = time.time()
    check(n.now().get("pending") and "later" in names(), "it waits for somebody to keep it", n.now().get("pending"))
    until("it undoes itself", lambda: not n.now().get("pending") and "later" not in names(), 150)
    say(f"nobody kept the change, and it undid itself after {time.time() - began:.0f} s")
    check(web.call(data, "tcp", 5432), "and web still reaches data")


def self_problems(n):
    v = n.now()
    return [{"problems": v.get("problems")}, *[x for x in v.get("networks", []) if isinstance(x, dict)]]


# ---- 7. It is slow ----

def slow(s, o):
    for id in (100, 101, 102):
        if s.api("GET", f"/vms/{id}")[0] == 200:
            gone(s, id)
    for id, name in ((110, "heavy"), (111, "light")):
        machine(s, id, name, WAY(id), 768)
        x = s.must("GET", f"/vms/{id}")["settings"]
        s.must("PUT", f"/vms/{id}", x | {"cores": 4})
        s.must("POST", f"/vms/{id}/power/start")
    if not check(all(boots(s, id) for id in (110, 111)), "both have started"):
        return
    share = lambda id: s.must("GET", f"/vms/{id}").get("share") or {}
    resources = lambda id, **r: s.must("PUT", f"/vms/{id}", s.must("GET", f"/vms/{id}")["settings"] | {"resources": {"importance": "normal", **r}})
    spin = "for i in 1 2 3 4; do setsid timeout 900 sh -c 'while :; do :; done' >/dev/null 2>&1 & done"
    say("quiet:", share(110))
    resources(110, cpu_limit=50)
    order(s, 110, spin)
    time.sleep(45)
    say("with a limit of half a core, and busy:", share(110))
    check((share(110).get("cpu_held") or 0) > 20, "it says that it is at its limit")
    shot(s, "panel", 110, "At its limit")
    resources(110)
    time.sleep(45)
    say("without the limit:", share(110))
    check(not (share(110).get("cpu_held") or 0) > 1, "and it is no longer held")
    order(s, 111, spin)
    time.sleep(45)
    before = share(111)
    say("two that want the whole node:", share(110), before)
    check((before.get("cpu_waited") or 0) > 20, "it says that it waits for the processor")
    shot(s, "panel", 111, "Waiting for the processor")
    resources(111, importance="critical")
    time.sleep(45)
    say("with more importance:", share(110), share(111))
    check(share(111)["cpu_waited"] < before["cpu_waited"], "with more importance it waits less")
    resources(111)
    for id in (110, 111):
        order(s, id, "pkill timeout; true")

    # The memory that Linux takes for its caches, and the one that is missing.
    free = lambda: [int(x) for x in order(s, 110, "free -m | sed -n 2p")[1].split()[1:]]
    a = free()
    order(s, 110, "head -c 400M /dev/zero >/root/big; cat /root/big >/dev/null")
    b = free()
    check(b[4] - a[4] > 150 and b[5] > a[5] / 2, "a file that is read fills the caches, and there is as much available (total, used, free, shared, cache, available):", a, b)
    order(s, 110, "fallocate -l 1G /swap; chmod 600 /swap; mkswap /swap; swapon /swap; setsid timeout 300 python3 -c \"b = bytearray(700 << 20)\nimport time\nwhile 1:\n for i in range(0, len(b), 4096): b[i] = 1\" >/dev/null 2>&1 &", 60)
    time.sleep(40)
    say("a program that wants more than there is:", order(s, 110, "free -m; vmstat 1 3")[1].replace("\n", " | "))

    order(s, 110, "pkill -f bytearray; sleep 1; swapoff -a; rm -f /swap /root/big; true", 120)
    def latency(id):
        """The highest wait of each of the last points that were measured, in ms."""
        v = s.must("GET", f"/vms/{id}/metrics?range=hour")["series"]["write_ms"]
        return [x for x in ((v or {}).get("highest") or []) if x is not None][-3:]
    write = "setsid timeout 150 sh -c 'while :; do dd if=/dev/zero of=/root/w bs=4k count=50 oflag=direct,dsync 2>/dev/null; done' >/dev/null 2>&1 &"
    for id in (110, 111):
        order(s, id, write)
    time.sleep(70)
    say("the latency of both with a drive that is well:", latency(110), latency(111))
    s.slow_disk("root", writes=40)
    time.sleep(75)
    say("and with one that can do no more than 40 writes each second:", latency(110), latency(111))
    shot(s, "usage", 110)
    s.slow_disk("root")

    # Without virtualization.
    check(o.run("ls -l /dev/kvm")[0] != 0, "the other server has no /dev/kvm")
    empty(o, 130, "imitated")
    began = time.time()
    o.must("POST", "/vms/130/power/start")
    shows(o, 130, "without-kvm", r"No bootable device")
    say(f"its machines start all the same, after {time.time() - began:.0f} s")
    gone(o, 130)


# ---- 3. The system ended it ----

GROUP = "/sys/fs/cgroup/system.slice/oxhive.service"
OOMD = """fallocate -l 1G /swap; chmod 600 /swap; mkswap -q /swap; swapon /swap
mkdir -p /etc/systemd/oomd.conf.d /etc/systemd/system/system.slice.d
printf '[OOM]\nDefaultMemoryPressureDurationSec=2s\n' >/etc/systemd/oomd.conf.d/trial.conf
printf '[Slice]\nManagedOOMMemoryPressure=kill\nManagedOOMMemoryPressureLimit=10%%\n' >/etc/systemd/system/system.slice.d/trial.conf
systemctl daemon-reload; systemctl restart systemd-oomd; sleep 3; oomctl dump"""
# It writes on all its memory again and again, as something of Oxhive that went wrong would.
GREEDY = "m = bytearray(2600 << 20)\nwhile True:\n    for i in range(0, len(m), 4096): m[i] = (m[i] + 1) % 256"


def short(_s, _o):
    """A server of its own, which really has no memory left. Its size and the one of the machine are those of exhaust.py."""
    s = S["short"]
    if "vm_memory" not in {r["name"] for r in s.must("GET", "/alerts")["data"]["rules"]}:
        say("SKIPPED", "this version has no alert for the memory")
        return
    image(s, A.image, OBEYS, f"{A.work}/inside")
    machine(s, 150, "hungry", WAY(150), 2560)
    empty(s, 151, "quiet")
    s.must("POST", "/vms/151/power/start")
    pid = lambda id: json.loads(s.sh(f"cat /var/lib/oxhive/vms/{id}/runtime.json"))["pid"]
    main = lambda: s.sh("systemctl show -P MainPID oxhive").strip()

    def there(p):
        """While there is no memory the server may not answer: that is not that the machine ended."""
        try:
            code, said = s.run(f"test -e /proc/{p} && echo it is there || echo it is gone", 20)
        except Exception:
            return True
        return "it is gone" not in said

    def page(since, limit=240):
        until("the page", lambda: s.api("GET", "/modules", None, 10)[0] == 200, limit, 1)
        return time.time() - since

    def uses_it_all():
        s.task("POST", "/vms/150/power/start")
        if not boots(s, 150):
            raise RuntimeError("the machine that has to use the memory does not start")
        time.sleep(5)
        p, others = pid(150), (pid(151), main())
        order(s, 150, "mkdir -p /mnt/x; mount -t tmpfs -o size=2400m x /mnt/x; setsid sh -c 'dd if=/dev/zero of=/mnt/x/a bs=1M count=2230; while :; do cat /mnt/x/a /usr/bin/* >/dev/null; done' >/dev/null 2>&1 &", 20)
        began = time.time()
        until("the system ends it", lambda: not there(p), 500, 2)
        page(began)
        say(f"it was ended {time.time() - began:.0f} s after it began to take memory")
        check((pid(151), main()) == others and running(s, 151) == 1, "the other machine and Oxhive are the same processes")

    def told(by, words):
        v = until("its page says it", lambda: (lambda v: v if v.get("ended_by") else None)(s.must("GET", "/vms/150")), 40)
        check(v["ended_by"]["by"] == by and v["ended"] == words, "it says:", v["ended"], json.dumps(v["ended_by"])[:600])
        shot(s, "ended", 150, words)
        a = until("its alert", lambda: next((a for a in s.must("GET", "/alerts")["data"]["alerts"] if a["key"] == "vm_memory:150"), None), 60)
        check(a["critical"] and words in a["detail"], "and its alert:", a["title"], "|", a["detail"])

    uses_it_all()
    told("node", "The node ran out of memory and the system stopped this machine.")
    check("Out of memory" in s.sh("journalctl -k --no-pager | grep 'Killed process' || true"), "and so does the log of the kernel")
    s.must("POST", "/vms/150/power/start")
    time.sleep(45)
    check(any(a["key"] == "vm_memory:150" for a in s.must("GET", "/alerts")["data"]["alerts"]), "the machine is back, and the alert stays")
    r = subprocess.run(["node", f"{HERE}/alerts.mjs", "press", "machine hungry", "I have seen it"], env=os.environ | {"PAGE": s.page(), "PASSWORD": s.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "it ends when somebody has seen it", "" if r.returncode == 0 else r.stdout[-2000:])
    s.must("POST", "/vms/150/power/stop")

    # The same, with the service that does not wait for the kernel.
    s.packages("systemd-oomd")
    say(s.sh(OOMD)[-800:])
    oomd = lambda: s.sh("journalctl -u systemd-oomd -o cat --no-pager | grep '^Killed ' || true").strip().splitlines()
    uses_it_all()
    if not any("/machine-150 " in l for l in oomd()):
        raise RuntimeError(f"systemd-oomd did not end it, so this proves nothing: {oomd()}")
    say("its log:", *oomd())
    told("early", "The node was running out of memory and the system (systemd-oomd) stopped this machine.")

    # And when what it chooses is Oxhive.
    before, old, cookie = pid(151), main(), s.cookie
    n = len(oomd())
    s.sh(f"cat >/root/greedy.py; systemd-run -q --unit=of-trial-greedy --collect sh -c 'echo $$ >{GROUP}/manager/cgroup.procs && exec python3 /root/greedy.py'", input=GREEDY)
    until("systemd-oomd ends the group of Oxhive", lambda: len(oomd()) > n, 400, 1)
    began, chosen = time.time(), oomd()[n:]
    if "/manager " not in chosen[0]:
        raise RuntimeError(f"it chose something else, so this proves nothing: {chosen}")
    say("its log:", *chosen)
    until("the page", lambda: s.run("curl -sf -m 3 http://127.0.0.1:8080/healthz", 10)[0] == 0, 240, 0.5)
    say(f"the page is back {time.time() - began:.0f} s after")
    s.cookie = cookie
    check(s._call("GET", "/vms", None, 30)[0] == 401, "whoever was in has to log in again")
    s.cookie = None
    page(began)
    until("all its services", lambda: all(m["state"] == "running" for m in s.must("GET", "/modules")["data"]["modules"]), 180)
    time.sleep(30)
    check(main() != old and pid(151) == before and running(s, 151) == 1 and s.must("GET", "/vms/151")["status"] == "running", "Oxhive is another process, and the machine is the same one")
    check(not any(a["key"] == "vm_memory:151" for a in s.must("GET", "/alerts")["data"]["alerts"]), "and nothing is said of the machine")


# ---- 9. Backups ----

def backups(s, o):
    heavy = 110
    if s.api("GET", f"/vms/{heavy}")[0] != 200:
        machine(s, heavy, "heavy", WAY(heavy), 768)
    if not running(s, heavy):
        s.must("POST", f"/vms/{heavy}/power/start")
    if not check(boots(s, heavy), "it has started"):
        return
    tell(s, heavy, "head -c 700M /dev/urandom >/root/data; sync", 200)
    s.must("POST", f"/vms/{heavy}/backups", None, 900)
    said = lambda: next(t for t in sorted(s.must("GET", "/tasks"), key=lambda t: -t["id"]) if "Consistent" in str(t.get("message")))["message"]
    check("there is no guest agent" in said(), "a backup without an agent inside:", said())
    code, text = order(s, heavy, "DEBIAN_FRONTEND=noninteractive; apt-get update -q && apt-get install -qy qemu-guest-agent && systemctl start qemu-guest-agent", 110)
    if code:
        broke.append("the agent could not be installed: " + text[-300:])
    else:
        until("the agent answers", lambda: (s.must("GET", f"/vms/{heavy}").get("agent") or {}).get("state") == "up", 120)
        s.must("POST", f"/vms/{heavy}/backups", None, 900)
        check("after a power cut" not in str(max(s.must("GET", "/tasks"), key=lambda t: t["id"])["message"]), "a backup with an agent:", max(s.must("GET", "/tasks"), key=lambda t: t["id"])["message"])
        order(s, heavy, "kill -STOP $(pidof qemu-ga)")
        s.must("POST", f"/vms/{heavy}/backups", None, 900)
        check("the guest agent does not answer" in said(), "a backup with an agent that hangs:", said())
        order(s, heavy, "kill -CONT $(pidof qemu-ga)")

    # Two things at once with the same disk.
    s.must("POST", "/storage", {"name": "second", "path": "/mnt/second"})
    s.slow_disk("second", bytes=10 << 20)
    status, moving = s.api("POST", f"/vms/{heavy}/disks/0/move", {"location": "second"})
    time.sleep(5)
    status, v = s.task("POST", f"/vms/{heavy}/backups")
    check("A disk of this machine is being moved: wait for it or cancel it" in str(v), "a backup while its disk is moved:", v)
    s.api("POST", f"/vms/{heavy}/move/cancel")
    s.slow_disk("second")
    until("the move ends", lambda: s.must("GET", f"/tasks/{moving['task']}")["state"] != "running", 200)

    # It overwrites more than there is room to set aside.
    tell(s, heavy, "head -c 700M /dev/urandom >/root/data; sync", 200)
    free = int(s.sh("df --output=avail -B1 /var/lib/oxhive | tail -1"))
    s.sh(f"fallocate -l {free - (500 << 20)} /var/tmp/ballast")
    s.slow_disk("second", bytes=8 << 20)
    tell(s, heavy, "setsid timeout 240 sh -c 'while :; do dd if=/dev/urandom of=/root/data bs=1M count=700 conv=notrunc oflag=direct 2>/dev/null; done' >/dev/null 2>&1 &")
    status, v = s.task("POST", f"/vms/{heavy}/backups", None, 900)
    check("The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup" in str(v), "a backup without room to set aside what is overwritten:", v)
    check(running(s, heavy) == 1, "the machine goes on")
    s.slow_disk("second")
    s.sh("rm -f /var/tmp/ballast")
    order(s, heavy, "pkill timeout; true")
    check(boots(s, heavy, 200), "and it lost nothing: it obeys")

    # What an attack does: files that could be read become something that nobody can. Only the automatic ones are looked at.
    alerts = lambda: json.dumps((s.must("GET", "/alerts").get("data") or {}).get("alerts"))
    tell(s, heavy, "rm -f /root/data /root/big; mkdir -p /root/papers; for i in $(seq 400); do yes \"invoice $i of the year\" | head -c 1M >/root/papers/$i.txt; done; sync", 200)
    v = s.must("GET", "/backups")
    s.must("PUT", "/backups/policy", v["policy"] | {"every_hours": 1})
    auto = lambda: [b for b in s.must("GET", "/backups")["items"] if b["vm"] == heavy and b["automatic"]]
    s.sh("date -s '+61 minutes'")
    many = len(until("an automatic backup", auto, 900, 5))
    check("looks like an attack" not in alerts(), "nobody speaks of an attack before there is one")
    tell(s, heavy, "cd /root/papers; for f in *.txt; do head -c 1M /dev/urandom >$f; mv $f $f.locked; done; sync", 200)
    s.sh("date -s '+61 minutes'")
    until("another one", lambda: len(auto()) > many, 900, 5)
    try:
        until("the alert", lambda: "looks like an attack" in alerts(), 300, 3)
    except Exception:
        pass
    check("The last backup of machine heavy looks like an attack" in alerts(), "after it:", alerts()[:1500])
    say("what is kept, and why:", s.must("GET", "/backups")["held"])

    # And they fail for longer than one and a half intervals.
    folder = v["location"]
    s.sh(f"mv {folder} {folder}.away")
    s.sh("date -s '+3 hours'")
    try:
        until("the alert", lambda: "has no recent backup" in alerts(), 1500, 5)
    except Exception:
        check(False, "nobody says that it has no recent backup:", alerts()[:1500])
    say("without its place, three hours later:", alerts()[:1500])
    check("is that drive connected?" in json.dumps(s.must("GET", "/backups")), "and Backups asks whether its drive is connected")
    s.sh(f"rm -rf {folder}; mv {folder}.away {folder}")
    until("they are back", lambda: s.must("GET", "/backups")["items"], 60)
    s.must("PUT", "/backups/policy", v["policy"] | {"every_hours": None})


# ---- 10. A move that does not go ----

def journey(s, o):
    # The clock of the first one was moved with its backups.
    o.sh(f"date -s @{s.sh('date +%s').strip()}")
    s.all.pair(s, o)
    to = o.must("GET", "/nodes")["fingerprint"]

    def why(id, words, **more):
        status, v = s.api("POST", f"/vms/{id}/migrate/check", {"node": to, **more}, 90)
        check(status == 200 and words in " ".join(v["reasons"]), f"it cannot move, {words!r}:", v["reasons"] if status == 200 else v)
    empty(s, 140, "runs")
    s.must("POST", "/vms/140/power/start")
    why(140, "The processors are different")
    s.must("POST", "/vms/140/power/stop")
    status, v = s.api("POST", "/vms/140/migrate/check", {"node": to}, 90)
    check(status == 200 and not v["reasons"], "and switched off it can:", v["reasons"])
    s.must("POST", "/vms/140/snapshots", {"name": "before"})
    why(140, "It has snapshots, which would be lost: before")
    s.must("DELETE", "/vms/140/snapshots/before")
    machine(s, 141, "large", [], 3000)
    s.must("POST", "/vms/141/power/start")
    why(141, "Not enough memory: the machine has")
    gone(s, 141)
    if A.old:
        o.sh("systemctl stop oxhive; cp -a /usr/lib/oxhive/oxhive-vm /root/new")
        o.put(A.old, "/usr/lib/oxhive/oxhive-vm")
        o.sh("chmod 755 /usr/lib/oxhive/oxhive-vm; systemctl start oxhive")
        until("the other node is back", lambda: o.api("GET", "/nodes")[0] == 200, 120)
        why(140, "It has an older version of Oxhive")
        o.sh("systemctl stop oxhive; cp -a /root/new /usr/lib/oxhive/oxhive-vm; systemctl start oxhive")
        until("the other node is back", lambda: o.api("GET", "/nodes")[0] == 200, 120)
    else:
        broke.append("without --old, nobody knows what is said of an older version")
    x = s.must("GET", "/vms/140")["settings"]
    s.sh("ip link add br7 type bridge; ip link set br7 up; truncate -s 1M /var/lib/oxhive/iso/tools.iso; chown oxhive /var/lib/oxhive/iso/tools.iso")
    s.must("PUT", "/vms/140", x | {"networks": [{"mode": "bridge", "bridge": "br7"}], "iso": "tools.iso"})
    why(140, "Bridge br7 does not exist")
    why(140, "tools.iso is missing")
    s.must("PUT", "/vms/140", x | {"memory_mib": 65536})
    say("a machine of 64 GiB, off:", s.api("POST", "/vms/140/migrate/check", {"node": to}, 90))
    s.must("PUT", "/vms/140", x)
    room = int(o.sh("df --output=avail -B1 /var/lib/oxhive | tail -1"))
    s.sh(f"runuser -u oxhive -- qemu-io -f qcow2 -c 'write -P 7 0 900M' {disk_of(s, 140)}", 200)
    o.sh(f"fallocate -l {room - (300 << 20)} /var/tmp/ballast")
    why(140, "Not enough space")
    o.sh("rm /var/tmp/ballast")
    t = s.must("POST", "/vms/140/migrate", {"node": to}, 600)
    check(not s.run("test -e /var/lib/oxhive/vms/140")[0] == 0, "without obstacles it goes:", t["message"])

    # 11, the first question: the page of a node does not answer, and its machines do.
    if s.api("GET", "/vms/110")[0] == 200 and running(s, 110):
        # One that did not answer before says nothing of what happens without Oxhive.
        tell(s, 110, "true", 20)
        s.sh("systemctl stop oxhive")
        check(running(s, 110) == 1 and boots(s, 110, 60), "without Oxhive, its machines work")
        s.sh("systemctl start oxhive")


PARTS = [system, driver, signed, reach, slow, short, backups, journey]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--old")
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    with Servers(["home", "other", "short"], image=A.image, disks={"home": [Disk("12G", name="second")]}, cards={"home": ["oxlan"], "other": ["oxlan"]}, memory={"home": 8192, "short": 2816, None: 2560}, cpus={"home": 4, None: 2}, root_size="30G",
                 qemu={"other": ["-cpu", "host,vmx=off,svm=off,model-id=Another processor"]}, work=A.work) as S:
        home, other, _ = S
        S.install(A.deb)
        S.need("ping", "ss", "python3", "pkill", "fallocate", "mkfs.ext4", "qemu-io", "qemu-img", on=list(S), system=A.image)
        home.sh("mkfs.ext4 -q /dev/disk/by-id/virtio-second; mkdir -p /mnt/second; mount /dev/disk/by-id/virtio-second /mnt/second; chown oxhive /mnt/second")
        # The backups in the other drive, as the guide advises.
        home.sh("""sed -i '0,/^args = \\["serve"\\]$/s||args = ["serve", "--backup-dir", "/mnt/second/backups"]|' /etc/oxhive/oxhive.toml; grep -B4 backup-dir /etc/oxhive/oxhive.toml
            install -d -o oxhive -g oxhive /mnt/second/backups; mkdir -p /etc/systemd/system/oxhive.service.d
            printf '[Service]\\nReadWritePaths=/mnt/second\\n' >/etc/systemd/system/oxhive.service.d/second.conf; systemctl daemon-reload; systemctl restart oxhive""")
        until("Oxhive with its backups there", lambda: home.must("GET", "/backups")["location"] == "/mnt/second/backups", 120)
        say("three servers with Oxhive; machines have KVM:", *(x.kvm for x in S))
        image(home, A.image, OBEYS, f"{A.work}/inside")
        for part in PARTS:
            if part.__name__ not in only:
                continue
            say(f"== {part.__name__}")
            try:
                part(home, other)
            except (Exception, SystemExit):
                broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                say("BROKE", broke[-1])
                for d in ("root", "second"):
                    home.slow_disk(d)
                home.run("rm -f /var/tmp/ballast")
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
