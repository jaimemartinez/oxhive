#!/usr/bin/env python3
"""Machines that come from an ESXi, with the package installed here (docs/BRING.md). The ESXi is pretended_esxi.py: no real one is used.

    sudo packaging/trial/bring.py --throwaway --image debian-13-generic-amd64.qcow2 --work DIR PART...

`live`: a Debian starts here while its disks arrive by a line of 100 Mbit/s. The line is cut for three minutes, Oxhive restarts, the session ends and the
certificate changes. In the end, with the other side gone, every file is as it was. How long it takes to answer, against bringing it whole first.
`hard`: the node loses its power, the drive is full, it is turned on there meanwhile, it is cancelled.
`several`: many at once, with one that fails, one that is cancelled, and the network and the address of each card.
`other`: a simulator of vCenter that others wrote (vcsim), which has to be in the work folder.

The pretended ESXi has an address of its own, in a network namespace. Needs KVM, root and e2fsprogs. Only for a computer that is thrown away after."""
import argparse, hashlib, json, os, re, shutil, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import cards, installed as t
from agent import Inside
from inside import CONSOLE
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


def prepare(image, work, key):
    """A Debian that is set up by itself, without anything of Oxhive, and a disk with 1 GiB of files. Both know the sums of what they have."""
    raw, root = f"{work}/system.raw", f"{work}/mounted"
    os.makedirs(root, exist_ok=True)
    must("qemu-img", "convert", "-O", "raw", image, raw)
    # By its place: in a container nobody makes the devices of the partitions.
    table = json.loads(must("sfdisk", "-J", raw))["partitiontable"]
    first = next(p for p in table["partitions"] if p["node"].endswith("raw1"))
    must("mount", "-o", f"loop,offset={first['start'] * table['sectorsize']}", raw, root)
    try:
        os.makedirs(f"{root}/root/.ssh", mode=0o700, exist_ok=True)
        shutil.copy(key + ".pub", f"{root}/root/.ssh/authorized_keys")
        for path, text in (("etc/cloud/cloud-init.disabled", ""), ("etc/systemd/network/10-any.network", "[Match]\nName=e*\n[Network]\nDHCP=yes\n"), ("etc/fstab", None)):
            with open(f"{root}/{path}", "a") as f:
                f.write("LABEL=data /srv ext4 defaults,nofail 0 2\n" if text is None else text)
        must("ssh-keygen", "-A", "-f", root)
        must("chroot", root, "systemctl", "enable", "systemd-networkd", "ssh")
        # What a cloud image leaves for the first start.
        must("sh", "-c", f"cd {root} && find usr boot -xdev -type f -print0 | sort -z | xargs -0 sha256sum >root/sums; rm -f etc/machine-id; echo uninitialized >etc/machine-id")
    finally:
        must("umount", root)
    tree = f"{work}/tree"
    os.makedirs(tree, exist_ok=True)
    for n in range(256):
        with open(f"{tree}/file{n:03}", "wb") as f:
            f.write(os.urandom(4 << 20))
    must("sh", "-c", f"cd {tree} && sha256sum file* >sums")
    # Not of whole GiB, as it is there too.
    must("truncate", "-s", "2049M", f"{work}/data.raw")
    must("mkfs.ext4", "-q", "-L", "data", "-d", tree, f"{work}/data.raw")
    shutil.rmtree(tree)
    return raw, f"{work}/data.raw"


def whole(m, work):
    """The same disks as `ExportVm` gives them."""
    for n, d in enumerate(m["disks"]):
        d["whole"] = f"{work}/{m['key']}-{n}.vmdk"
        must("qemu-img", "convert", "-f", "raw", "-O", "vmdk", "-o", "subformat=streamOptimized", d["file"], d["whole"])
        with open(d["whole"], "rb") as f:
            d["sha1"] = hashlib.file_digest(f, "sha1").hexdigest()
    return m


class Guest(Inside):
    def __init__(self, port, key):
        super().__init__(port, key)
        self.a[-1] = "root@127.0.0.1"

    def __call__(self, command, seconds=20):
        """One that does not answer may be waiting for its disk."""
        try:
            return super().__call__(command, seconds)
        except subprocess.TimeoutExpired:
            return 255, ""

    def whole(self, *what):
        s, out = self("cd / && sha256sum -c --quiet /root/sums && cd /srv && sha256sum -c --quiet sums && echo whole", 1200)
        check(s == 0 and out.endswith("whole"), *what, out[-400:])

    def well(self, *what):
        out = self("dmesg | grep -iE 'I/O error|EXT4-fs error|remount' ; echo end")[1]
        check(out == "end", *what, out[-600:])


class Trial:
    def __init__(self, a):
        self.work, self.key = a.work, f"{a.work}/key"
        must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", self.key)
        self.api = Node()
        self.api.login()
        self.esxi = Esxi(a.work)
        self.system, self.data = prepare(a.image, a.work, self.key) if a.image else (None, None)
        self.port = 2300

    def connect(self):
        body = {"kind": "vsphere", "address": THERE, "user": "reader", "password": PASSWORD}
        s, v = self.api.call("POST", "/origins", body)
        if not check(s == 200 and "certificate" in v, "its certificate is shown before anything is sent", s, str(v)[:200]):
            raise SystemExit("no connection")
        s, v = self.api.call("POST", "/origins", body | {"fingerprint": v["certificate"]["sha256"]})
        check(s == 200, "and with it accepted it says its machines", s, str(v)[:300])
        self.origin = v["id"]
        return v

    def bring(self, key, id, start=True, **more):
        """The task goes on: it says its number."""
        self.port += 1
        net = more.pop("networks", [{"card": 0, "mode": "user", "forwards": [{"host": self.port, "guest": 22}]}])
        s, v = self.api.call("POST", f"/origins/{self.origin}/machines/{key}", {"id": id, "start": start, "networks": net, **more})
        if s != 202:
            raise SystemExit(f"it is not brought: {s} {v}")
        return v["task"], Guest(self.port, self.key)

    def runs(self, id, ssh, *what, seconds=900):
        """Without it nothing else means anything: what it wrote says why."""
        if not check(wait(lambda: ssh("true")[0] == 0, seconds), *what):
            v = self.api.vm(id)
            print(f"    {id}:", v["status"], v.get("problem"), v.get("arriving"), sh(sys.executable, "-c", CONSOLE, str(id), self.api.cookie)[-6000:], sep="\n", flush=True)
            raise SystemExit(f"nobody can log in to {id}")

    def ended(self, task, seconds=3600):
        return wait(lambda: (lambda x: x if x.get("state") in ("ok", "error") else None)(self.api.call("GET", f"/tasks/{task}")[1]), seconds) or {}

    def arriving(self, id):
        return self.api.vm(id).get("arriving")

    def share(self, id):
        a = self.arriving(id)
        return 100 if not a else round(a["done"] * 100 / a["total"], 1)

    def arrived(self, id, seconds=3600):
        return wait(lambda: not self.arriving(id), seconds)

    def one_way(self):
        asked = self.esxi.asked()
        check(not [x for x in asked if x.startswith("CHANGE")], "nothing was asked for that changes something there", [x for x in asked if x.startswith("CHANGE")][:5])

    def nothing_written(self):
        secret = "a <password>|vmware_soap_session"
        found = sh("sh", "-c", f"find /var/lib/oxhive /var/log /etc/oxhive -type f -size -50M -print0 2>/dev/null | xargs -0 grep -lsaE '{secret}'")
        # Whoever sees the processes sees what they were told to do.
        for p in filter(str.isdigit, os.listdir("/proc")):
            for f in ("cmdline", "environ"):
                try:
                    with open(f"/proc/{p}/{f}", "rb") as d:
                        found += f" process {p} in its {f}" * (b"vmware_soap_session" in d.read())
                except OSError:
                    pass
        logged = sum(bool(re.search(secret, l)) for l in sh("journalctl", "-u", "oxhive", "--no-pager").splitlines())
        check(not found and not logged, "neither the password nor the session is written anywhere", found[-500:], logged, "lines of the journal")

    def alone(self, id, *what):
        """Its disks need nobody, and they are right."""
        for n in range(len(self.api.vm(id)["disks"])):
            path = f"{cards.MACHINES}/{id}/disk-{n}.qcow2"
            seen, r = json.loads(must("qemu-img", "info", "-U", "--output=json", path)), subprocess.run(["qemu-img", "check", "-U", "-q", path])
            check("backing-filename" not in seen, *what, f"disk {n} needs nobody", seen.get("backing-filename"))
            check(r.returncode == 0 or self.api.vm(id)["status"] == "running", *what, f"disk {n} is well inside")


def live(x):
    api, esxi = x.api, x.esxi
    esxi.has(whole(machine("1", "Shop & co", [(x.system, PVSCSI), (x.data, PVSCSI)]), x.work))
    x.connect()
    title("what is said before")
    d = api.call("GET", f"/origins/{x.origin}/machines/1")[1]
    print("   ", json.dumps(d)[:3000], flush=True)
    check(d.get("meanwhile") == {"can": True}, "it can start while they arrive")
    esxi.now(closed=True)
    d = api.call("GET", f"/origins/{x.origin}/machines/1")[1]["meanwhile"]
    check(not d["can"] and "Low level file operations" in d["why"], "without the permission it says which one is missing", d)
    esxi.now(closed=False)
    s, room = api.call("POST", f"/origins/{x.origin}/room", {"machines": [{"machine": "1", "start": True}]})
    check(s == 200 and room["fits"], "there is room", room)

    title("it starts while they arrive")
    began = time.monotonic()
    task, ssh = x.bring("1", 9501)
    x.runs(9501, ssh, "somebody can log in")
    first = time.monotonic() - began
    print(f"    MEASURED: it answers {first:.0f} s after it was asked for, with {x.share(9501)} % of its disks here", flush=True)
    check(x.ended(task, 5).get("state") == "ok" and x.arriving(9501), "and its disks are still arriving")
    print(ssh("lsblk -o NAME,SIZE,MODEL,VENDOR; systemd-analyze")[1])
    ssh("dd if=/dev/urandom of=/srv/mine bs=1M count=64 conv=fsync; sha256sum /srv/mine >/root/mine; sync", 300)
    ssh("nohup sh -c 'while :; do date +%s >>/root/beat; sync; sleep 1; done' >/dev/null 2>&1 &")

    title("the line is cut for three minutes")
    before = x.share(9501)
    esxi.line(False)
    end, seen = time.monotonic() + 180, set()
    while time.monotonic() < end:
        v = api.vm(9501)
        seen.add((v["status"], (v.get("problem") or "")[:160], ((v.get("arriving") or {}).get("trouble") or "")[:160]))
        time.sleep(5)
    print("    meanwhile:", *sorted(seen), sep="\n      ", flush=True)
    esxi.line(True)
    check(any("does not" in s[2] or "cut" in s[2] or "connect" in s[2].lower() for s in seen), "it is said that they do not arrive")
    check(wait(lambda: api.vm(9501)["status"] == "running" and not (x.arriving(9501) or {}).get("trouble") and x.share(9501) > before, 120), "it goes on by itself afterwards", before, x.share(9501))
    check(wait(lambda: ssh("true")[0] == 0, 120), "and it answers")
    ssh.well("its system saw no error")

    title("Oxhive restarts in the middle")
    before = x.share(9501)
    must("systemctl", "restart", "oxhive.service")
    api.login()
    check(wait(lambda: x.arriving(9501) and x.share(9501) > before and not x.arriving(9501)["from"]["needs_session"], 120), "they go on arriving, and nobody has to sign in", before, x.share(9501))
    check(ssh("test $(($(date +%s) - $(tail -1 /root/beat))) -lt 10; echo $?")[1] == "0", "the machine did not notice")

    title("the session ends, and its certificate changes")
    esxi.now(session=2, cert=2)
    check(wait(lambda: (x.arriving(9501) or {}).get("from", {}).get("needs_session"), 90), "it says that somebody has to sign in", x.arriving(9501))
    time.sleep(30)
    path = "/vms/9501/arriving/session"
    s, v = api.call("POST", path, {"password": PASSWORD})
    check(s == 200 and "certificate" in v, "the new certificate is shown before anything is sent", s, v)
    s, w = api.call("POST", path, {"password": "wrong", "fingerprint": v["certificate"]["sha256"]})
    check(s == 400, "a wrong password is refused", s, w)
    s, w = api.call("POST", path, {"password": PASSWORD, "fingerprint": v["certificate"]["sha256"]})
    check(s == 200, "and with the right one they go on", s, w)
    check(wait(lambda: not (x.arriving(9501) or {"from": {}})["from"].get("needs_session"), 60) and wait(lambda: ssh("true")[0] == 0, 90), "it answers")

    title("the session ends while its system asks for nothing")
    # Then only the copies stop, and not the machine: nothing but what is remembered of the reader before says that it was not the drive.
    ssh("pkill -f '[r]oot/beat'; sync")
    esxi.now(session=3)
    check(wait(lambda: (x.arriving(9501) or {}).get("from", {}).get("needs_session"), 90), "it says that somebody has to sign in")
    time.sleep(45)
    print("    without a session:", api.vm(9501)["status"], x.share(9501), flush=True)
    s, w = api.call("POST", path, {"password": PASSWORD})
    before = x.share(9501)
    check(s == 200 and wait(lambda: x.share(9501) > before + 2, 120), "its disks go on arriving", before, x.arriving(9501))

    title("until all is here")
    x.nothing_written()
    check(x.arrived(9501), "all arrived")
    print(f"    MEASURED: all is here {time.monotonic() - began:.0f} s after it was asked for, with the three minutes without a line", flush=True)
    x.one_way()
    esxi.line(False)
    ssh.whole("with the other side gone, every file is as it was")
    ssh.well("no error in all this time")
    ssh("pkill -f '[r]oot/beat'; sync")
    api.turn(9501, "reboot")
    time.sleep(10)
    check(wait(lambda: ssh("true")[0] == 0, 300), "it starts again")
    check(ssh("sha256sum -c --quiet /root/mine && echo good", 120)[1] == "good", "what was written here meanwhile is there")
    ssh.whole("and every file after starting again")
    power_off(api, 9501)
    x.alone(9501, "live:")
    x.nothing_written()
    api.do("DELETE", "/vms/9501")
    esxi.line(True)

    title("the same, whole first")
    x.connect()
    began = time.monotonic()
    task, ssh = x.bring("1", 9502, start=False)
    v = x.ended(task)
    check(v.get("state") == "ok", "it is brought whole", v)
    brought = time.monotonic() - began
    api.turn(9502, "start")
    x.runs(9502, ssh, "somebody can log in")
    print(f"    MEASURED: whole first it takes {brought:.0f} s to come and answers after {time.monotonic() - began:.0f} s, against {first:.0f} s", flush=True)
    ssh.whole("whole first: every file is as it was")
    api.remove(9502)
    x.one_way()


def power_off(api, id):
    api.said("POST", f"/vms/{id}/power/shutdown")
    if not check(wait(lambda: api.vm(id)["status"] == "stopped", 180), id, "it shuts down when it is asked to"):
        api.said("POST", f"/vms/{id}/power/stop")


def hard(x):
    api, esxi = x.api, x.esxi
    esxi.has(whole(machine("2", "ledger", [(x.system, PVSCSI), (x.data, PVSCSI)]), x.work))
    x.connect()
    title("the node loses its power")
    _, ssh = x.bring("2", 9511)
    x.runs(9511, ssh, "it runs")
    check(ssh("echo kept >/root/kept && sync")[0] == 0, "and writes")
    before = x.share(9511)
    # All at once, without telling anybody. What the system had not written out yet stays, as no drive is cut here: arrive-cut.py does that.
    sh("systemctl", "kill", "-s", "KILL", "oxhive.service")
    sh("sh", "-c", "pkill -9 qemu-system; pkill -9 -f ' feed [{]'")
    sh("systemctl", "reset-failed", "oxhive.service")
    sh("systemctl", "start", "oxhive.service")
    api.login()
    check(wait(lambda: (x.arriving(9511) or {}).get("from", {}).get("needs_session"), 90), "its disks wait for somebody", x.arriving(9511))
    if api.vm(9511)["status"] == "stopped":
        api.turn(9511, "start")
    time.sleep(20)
    print("    without a session:", api.vm(9511)["status"], api.vm(9511).get("problem"), flush=True)
    s, v = api.call("POST", "/vms/9511/arriving/session", {"password": PASSWORD})
    check(s == 200 and v == {}, "somebody signs in", s, v)
    check(wait(lambda: ssh("cat /root/kept")[1] == "kept", 900), "and it runs with what it had written")
    check(x.arrived(9511), "all arrived", before)
    ssh.whole("after the cut every file is as it was")
    ssh.well("no error")
    api.remove(9511)
    x.one_way()


def full(x):
    api = x.api
    x.esxi.has(whole(machine("2", "ledger", [(x.system, PVSCSI), (x.data, PVSCSI)]), x.work))
    title("the drive is full here")
    must("sh", "-c", "truncate -s 5G /var/tmp/small.img && mkfs.ext4 -q /var/tmp/small.img && mkdir -p /srv/small && mount -o loop /var/tmp/small.img /srv/small && chown oxhive: /srv/small")
    # The service only writes where its unit says.
    must("sh", "-c", "mkdir -p /etc/systemd/system/oxhive.service.d && printf '[Service]\\nReadWritePaths=/srv/small\\n' >/etc/systemd/system/oxhive.service.d/small.conf && systemctl daemon-reload && systemctl restart oxhive")
    api.login()
    api.do("POST", "/storage", {"name": "small", "path": "/srv/small"})
    x.connect()
    _, ssh = x.bring("2", 9512, locations=["small"])
    x.runs(9512, ssh, "it runs")
    must("sh", "-c", "fallocate -l $(($(df -B1 --output=avail /srv/small | tail -1) - 100000000)) /srv/small/fill")
    seen = wait(lambda: (lambda v: v if v["status"] != "running" or (v.get("arriving") or {}).get("trouble") or v.get("problem") else None)(api.vm(9512)), 600)
    check(seen, "it says that there is no room, or it is paused")
    print("    full:", seen and (seen["status"], seen.get("problem"), seen["arriving"]), flush=True)
    os.remove("/srv/small/fill")
    alone = wait(lambda: api.vm(9512)["status"] == "running" and not (x.arriving(9512) or {}).get("trouble"), 90)
    print(f"    MEASURED: with room again it {'goes' if alone else 'does not go'} on by itself:", api.vm(9512)["status"], api.vm(9512).get("problem"), x.arriving(9512), flush=True)
    if api.vm(9512)["status"] != "running":
        api.said("POST", "/vms/9512/power/resume")
    check(x.arrived(9512), "with room again all arrives", x.arriving(9512), api.vm(9512).get("problem"))
    ssh.whole("after the drive was full every file is as it was")
    api.remove(9512)
    x.one_way()


def turned(x):
    api, esxi = x.api, x.esxi
    esxi.has(whole(machine("2", "ledger", [(x.system, PVSCSI), (x.data, PVSCSI)]), x.work))
    title("somebody turns it on there")
    x.connect()
    _, ssh = x.bring("2", 9513)
    x.runs(9513, ssh, "it runs")
    esxi.now(ran=["2"])
    check(wait(lambda: (x.arriving(9513) or {}).get("from", {}).get("broken"), 90), "it is noticed", x.arriving(9513))
    esxi.now(ran=[])
    time.sleep(60)
    v = api.vm(9513)
    check(v["arriving"] and v["arriving"]["from"]["broken"], "and it stays so for ever", v.get("problem"), v["arriving"])
    check(api.call("POST", "/vms/9513/arriving/session", {"password": PASSWORD})[0] == 409, "nobody can go on with it")
    title("it is cancelled")
    api.remove(9513)
    _, ssh = x.bring("2", 9514)
    x.runs(9514, ssh, "another one runs")
    esxi.now(deaf=True)
    many = esxi.asked().count("HttpNfcLeaseProgress")
    check(wait(lambda: esxi.asked().count("HttpNfcLeaseProgress") > many, 60), "what keeps it lent is not answered once")
    esxi.now(deaf=False)
    api.said("POST", "/vms/9514/power/stop")
    api.do("DELETE", "/vms/9514")
    check(wait(lambda: not sh("pgrep", "-f", " feed [{]"), 30) and esxi.asked()[-3:].count("HttpNfcLeaseAbort") >= 1, "deleted, nothing goes on reading and it is given back there", esxi.asked()[-4:])
    x.one_way()


def backup(x):
    """The reader of a backup and that of another platform answer in the same way when they cannot read now: a machine goes on by itself from both."""
    api, kept = x.api, "/var/lib/oxhive/backups/chunks"
    x.esxi.has(whole(machine("3", "from a backup", [(x.system, PVSCSI), (x.data, PVSCSI)]), x.work))
    x.connect()
    title("a machine that starts from its backup, and the backup goes away for a minute")
    task, ssh = x.bring("3", 9541, start=False)
    v = x.ended(task)
    check(v.get("state") == "ok", "it is brought whole", v)
    api.do("POST", "/vms/9541/backups", {})
    made = [b["id"] for b in api.call("GET", "/backups")[1]["items"]]
    check(len(made) == 1, "it has a backup", made)
    api.do("DELETE", "/vms/9541")
    api.do("POST", f"/backups/{made[0]}/run", {"id": 9542})
    os.rename(kept, kept + "-away")
    try:
        end, seen = time.monotonic() + 60, set()
        while time.monotonic() < end:
            v = api.vm(9542)
            seen.add((v["status"], (v.get("problem") or "")[:160], ((v.get("arriving") or {}).get("trouble") or "")[:160]))
            time.sleep(2)
        print("    meanwhile:", *sorted(seen), sep="\n      ", flush=True)
        check(any(s[0] == "paused" for s in seen), "it was paused, so this tries something")
        check(any(s[2] for s in seen), "and it is said why")
    finally:
        os.rename(kept + "-away", kept)
    check(wait(lambda: api.vm(9542)["status"] == "running", 120), "it goes on by itself", api.vm(9542).get("problem"))
    x.runs(9542, ssh, "its system starts")
    check(x.arrived(9542), "all arrived")
    ssh.whole("every file is as it was")
    ssh.well("its system saw no error")
    api.said("POST", "/vms/9542/power/stop")
    x.alone(9542, "from a backup:")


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
    ask = lambda **more: api.call("POST", f"/origins/{x.origin}/room", {"machines": [{"machine": m["key"], **more} for m in all_]})[1]
    r = ask()
    check(r["fits"] and r["at_once"] == 2, "there is room for the six", r)
    title("six at once")
    began, tasks = time.monotonic(), {}
    for n, m in enumerate(all_):
        nets = [{"card": 0, "mode": "named", "network": "lan", "keep_address": n == 0}, {"card": 1, "mode": "user"}]
        tasks[m["key"]], _ = x.bring(m["key"], 9520 + n, start=n == 5, networks=nets)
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
        task, _ = x.bring("11", 9530, start=False, networks=bad)
        v = x.ended(task)
        check(v.get("state") == "error" and why in v["message"], "it is refused before anything arrives", v.get("message"))
    check(x.arrived(9525, 900), "the one that started has its disk")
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
    r = api.call("POST", f"/origins/{x.origin}/room", {"machines": [{"machine": str(n), "start": True} for n in range(21, 61)]})[1]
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
                check("meanwhile" in d, mode, "and whether it can start while they arrive", d.get("meanwhile"))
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
        print(sh("sh", "-c", f"grep -v Password: /var/lib/oxhive/logs/vm.log | tail -80; tail -n 20 {cards.MACHINES}/*/arrive.log {cards.MACHINES}/*/qemu.log; tail -n 15 {a.work}/esxi/asked; df -h; journalctl --no-pager -k | grep -i denied | tail"))


PARTS = {"live": live, "hard": hard, "full": full, "turned": turned, "backup": backup, "several": several, "other": other}
if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image")
    p.add_argument("--work", required=True)
    p.add_argument("parts", nargs="+", choices=PARTS, metavar="PART")
    a = p.parse_args()
    if os.geteuid() != 0 or (not a.image and set(a.parts) & {"live", "hard", "full", "turned", "backup"}):
        sys.exit(__doc__)
    main(a)
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:300] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
