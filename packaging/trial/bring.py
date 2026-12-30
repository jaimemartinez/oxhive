#!/usr/bin/env python3
"""Machines that come from an ESXi, with the package installed here (docs/BRING.md). The ESXi is pretended_esxi.py: no real one is used.

    sudo packaging/trial/bring.py --throwaway --image debian-13-generic-amd64.qcow2 --work DIR PART...

`live`: a Debian starts here while its disks arrive by a line of 100 Mbit/s. The line is cut for three minutes, Oxhive restarts, the session ends and the
certificate changes. In the end, with the other side gone, every file is as it was. How long it takes to answer, against bringing it whole first.
`hard`: Oxhive, QEMU and the reader are killed at once. `full`: the drive here has no room. `turned`: the original is turned on meanwhile, and one is cancelled.
`backup`: a machine that starts from its backup, which goes away for a minute.
`writes`: whether a pause because of a disk harms who writes meanwhile, on PVSCSI and on SATA, with ext4 and xfs, without a line and without room.
`several`: many at once, with one that fails, one that is cancelled, and the network and the address of each card.
`drivers`: a Debian with its disks on each controller of VMware, with BIOS and with UEFI, and then moved to VirtIO.
`windows`: a Windows Server 2022 installed in QEMU alone, with its disk on PVSCSI, whose driver its disc brings, and never on SATA. Brought with that
controller and, against it, on SATA. Then its first disk goes to VirtIO, as chapter 15 says, and back. It is the copy that Microsoft gives for
evaluation: --licence-accepted says that whoever starts this accepts its licence. Needs genisoimage.
`cuts`: the same Windows writes while its line is cut ten times, some of them with Oxhive stopped or killed. It has to go on by itself after each one.
`other`: a simulator of vCenter that others wrote (vcsim), which has to be in the work folder.

The pretended ESXi has an address of its own, in a network namespace. Needs KVM, root and e2fsprogs. Only for a computer that is thrown away after."""
import argparse, hashlib, http.client, json, os, re, secrets, shutil, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import cards, installed as t
from agent import Inside
from inside import CONSOLE
from cards import must
from installed import check, sh, wait
from machines import Node, title
from servers import Failed, Qmp
import windows_new as new

HERE = os.path.dirname(os.path.realpath(__file__))
THERE, LINE = "10.88.0.10", 100e6 / 8
PASSWORD = 'a <password> & "more"'
PVSCSI, SAS, PARALLEL, NVME, AHCI = "ParaVirtualSCSIController", "VirtualLsiLogicSASController", "VirtualLsiLogicController", "VirtualNVMEController", "VirtualAHCIController"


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
        # On PVSCSI, QEMU says that what waited while the machine was paused ended badly, and Linux only asks again for what it did not read ahead.
        ahead = self("dmesg | grep -c 'I/O error, dev .*(READ) flags 0x80700'")[1]
        if self("grep -l 0x07c0 /sys/bus/pci/devices/*/device")[1] and ahead != "0":
            print(f"    {ahead} times what it read ahead was not given to it", flush=True)
            out = self("dmesg | grep -v '(READ) flags 0x80700' | grep -iE 'I/O error|EXT4-fs error|remount' ; echo end")[1]
        else:
            out = self("dmesg | grep -iE 'I/O error|EXT4-fs error|remount' ; echo end")[1]
        check(out == "end", *what, out[-600:])


class Trial:
    def __init__(self, a):
        self.a, self.work, self.key = a, a.work, f"{a.work}/key"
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
            self.shows(id)
            raise SystemExit(f"nobody can log in to {id}")

    def shows(self, id):
        v = self.api.vm(id)
        print(f"    {id}:", v["status"], v.get("problem"), v.get("arriving"), sh(sys.executable, "-c", CONSOLE, str(id), self.api.cookie)[-6000:], sep="\n", flush=True)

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
    check(d.get("meanwhile") == {"can": True} and [y["bus"] for y in d["disks"]] == ["pvscsi"] * 2, "it can start while they arrive, with the controller that it had")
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


ROOT_DRIVER = "d=$(lsblk -no PKNAME $(findmnt -no SOURCE /)); p=$(readlink -f /sys/block/$d/device | tr / '\\n' | grep -E '^0000:' | tail -1); basename $(readlink /sys/bus/pci/devices/$p/driver)"


def drivers(x):
    api, esxi = x.api, x.esxi
    kinds = [("bios", PVSCSI, "pvscsi", "vmw_pvscsi"), ("bios", SAS, "sata", "ahci"), ("bios", PARALLEL, "sata", "ahci"), ("bios", NVME, "sata", "ahci"), ("bios", AHCI, "sata", "ahci"),
             ("efi", PVSCSI, "sata", "ahci")]
    esxi.now(rate=400e6 / 8 * 4)
    for n, (firmware, there, bus, driver) in enumerate(kinds):
        esxi.has(machine(str(31 + n), f"{firmware} {there}", [(x.system, there), (x.data, there)], firmware=firmware, model=("VirtualE1000e", "VirtualVmxnet3")[n % 2]))
    x.connect()
    for n, (firmware, there, bus, driver) in enumerate(kinds):
        id = 9540 + n
        title(f"{there} with {firmware}")
        d = api.call("GET", f"/origins/{x.origin}/machines/{31 + n}")[1]
        second = "pvscsi" if there == PVSCSI else "sata"
        check([y["bus"] for y in d["disks"]] == [bus, second], there, "it is said which one it gets", d["changes"][:2])
        _, ssh = x.bring(str(31 + n), id)
        if not check(wait(lambda: ssh("true")[0] == 0, 600), there, firmware, "it starts the first time, and nobody touched it"):
            x.shows(id)
            api.remove(id)
            continue
        got = ssh(ROOT_DRIVER)[1]
        check(got == driver, there, "its system starts with the driver of", driver, got)
        check(x.arrived(id), "all arrived")
        ssh.whole(there, "every file is as it was")
        if bus != "pvscsi":
            if firmware == "efi":
                print("   ", ssh("lsblk -o NAME,VENDOR,MODEL,MOUNTPOINT")[1])
            api.remove(id)
            continue
        title(f"{bus}: used")
        s, v = api.said("POST", f"/vms/{id}/disks/1/detach", {"sure": False})
        check(s == "error" and "machine off" in v, bus, "its disks are not taken out while it runs", v)
        s, v = api.said("POST", f"/vms/{id}/snapshots", {"name": "before"})
        print("    a snapshot while it runs:", s, v)
        s, v = api.said("POST", f"/vms/{id}/disks", {"size_gib": 1, "bus": bus})
        check(s == "error" and "brings with it" in v, bus, "it is not given to a new disk", v)
        s, v = api.said("POST", "/vms", {"id": 9599, "settings": {"name": "new", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1, "bus": bus}]})
        check(s == "error", bus, "nor to a new machine", v)
        s, v = api.said("POST", f"/vms/{id}/backups")
        check(s == "ok", bus, "it is backed up while it runs", v)
        b = next(iter(api.call("GET", "/backups")[1]["items"]), None) if s == "ok" else None
        if b:
            s, v = api.said("POST", f"/backups/{b['id']}/restore", {"id": 9598, "new_address": True, "locations": []})
            check(s == "ok" and [y["bus"] for y in api.vm(9598)["disks"]] == [bus, bus], bus, "and its copy keeps it", v)
            api.remove(9598)
        power_off(api, id)
        s, v = api.said("POST", f"/vms/{id}/disks/1/detach", {"sure": False})
        check(s == "ok" and len(api.vm(id)["disks"]) == 1, bus, "with the machine off a disk is taken out", v)
        s, v = api.said("POST", f"/vms/{id}/detached/1/attach", {})
        check(s == "ok" and [y["bus"] for y in api.vm(id)["disks"]] == [bus, bus], bus, "and put back as it was", v)
        title(f"from {bus} to VirtIO")
        for disk in (0, 1):
            api.do("POST", f"/vms/{id}/disks/{disk}/bus", {"bus": "virtio"})
        api.turn(id, "start")
        check(wait(lambda: ssh("true")[0] == 0, 300), bus, "it starts with VirtIO")
        got = ssh(ROOT_DRIVER)[1]
        check(got == "virtio-pci" and ssh("findmnt -n /srv")[0] == 0, "and that is its driver", got)
        power_off(api, id)
        s, v = api.said("POST", f"/vms/{id}/disks/0/bus", {"bus": bus})
        check(s == "ok", "it can go back to the one that it brought", v)
        api.turn(id, "start")
        check(wait(lambda: ssh("true")[0] == 0, 300) and ssh(ROOT_DRIVER)[1] == driver, "and it starts with it")
        api.remove(id)
    esxi.now(rate=LINE)
    firmware_alone(x)


def firmware_alone(x):
    """Which firmware of this Debian starts from which controller, in QEMU alone: what is given above is decided by it."""
    title("the firmware, in QEMU alone")
    code = next(f for f in ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_CODE.fd") if os.path.exists(f))
    for firmware in ("bios", "uefi"):
        for name in ("pvscsi", "mptsas1068", "lsi53c895a", "nvme", "ahci"):
            log = f"{x.work}/{firmware}-{name}.log"
            disk = ["-device", f"{name},id=c", "-device", "scsi-hd,bus=c.0,drive=d,bootindex=0"] if name in ("pvscsi", "mptsas1068", "lsi53c895a") else ["-device", "nvme,serial=1,drive=d,bootindex=0"] if name == "nvme" else ["-device", "ahci,id=c", "-device", "ide-hd,bus=c.0,drive=d,bootindex=0"]
            uefi = ["-drive", f"if=pflash,format=raw,readonly=on,file={code}"] if firmware == "uefi" else []
            q = subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-machine", "q35", "-cpu", "host", "-m", "1024", "-display", "none", "-net", "none", *uefi, "-drive", f"if=none,id=d,format=raw,snapshot=on,file={x.system}", *disk, "-serial", f"file:{log}"])
            good = wait(lambda: os.path.exists(log) and b"login:" in open(log, "rb").read(), 100)
            q.kill()
            q.wait()
            print(f"    MEASURED: {firmware} from {name}: {'it starts' if good else 'it does not start'}", flush=True)
            ours = firmware == "bios" or name == "ahci"
            if name in ("pvscsi", "ahci"):
                check(bool(good) == ours, firmware, name, "as Oxhive takes it for")


# With a disc of its own the installer finds the answers by itself. SSH is all that is added: neither a driver nor an agent.
READY = """Start-Transcript C:\\trial\\ssh.log -Append
if (Test-Path C:\\trial\\ready) { exit }
$p = Start-Process msiexec '/i C:\\trial\\ssh.msi /qn /norestart' -PassThru -Wait; "ssh ended with $($p.ExitCode)"
""" + new.INSTALL[new.INSTALL.index("net user"):]


# Seconds without a line, and what Oxhive does meanwhile: nothing, it is stopped before the machine pauses until after it, or it is killed later on.
CUTS = [(180, None), (60, "stopped"), (60, None), (180, "killed"), (60, "stopped"), (90, None), (180, "stopped"), (60, "killed"), (60, None), (180, None)]


def cuts(x):
    """Whoever does not hear why a machine paused must not leave it paused for ever."""
    windows(x, CUTS)


def one_cut(x, id, w, seconds, what):
    api, began = x.api, time.monotonic()
    x.esxi.line(False)
    if what == "stopped":
        must("systemctl", "stop", "oxhive.service")
        time.sleep(min(45, seconds - 15))
        must("systemctl", "start", "oxhive.service")
        api.login()
    elif what:
        time.sleep(35)
        # Only the server: QEMU and the reader go on, as when it fails by itself.
        sh("sh", "-c", "m=$(systemctl show -P MainPID oxhive.service); kill -9 $m $(pgrep -P $m)")
        time.sleep(5)
        sh("systemctl", "reset-failed", "oxhive.service")
        sh("systemctl", "start", "oxhive.service")
        api.login()
    seen = set()
    while time.monotonic() - began < seconds:
        v = api.vm(id)
        seen.add((v["status"], v["problem_stays"], v["problem_unknown"], (v.get("problem") or "")[:120]))
        time.sleep(3)
    x.esxi.line(True)
    back = time.monotonic()
    good = wait(lambda: api.vm(id)["status"] == "running" and not (x.arriving(id) or {}).get("trouble"), 180)
    print("    MEASURED:", seconds, "s,", what, "- paused:", any(s[0] != "running" for s in seen), "- goes on after", round(time.monotonic() - back), "s", sorted(seen), flush=True)
    if not check(good, id, "it goes on by itself", seconds, what, api.vm(id).get("problem")):
        print(sh("journalctl", "-u", "oxhive", "--no-pager", "-n", "60"), flush=True)
        raise SystemExit(f"{id} stays paused")
    check(wait(lambda: w("hostname")[1].strip().upper() == "TRIAL-WIN", 180), id, "and Windows answers")
    time.sleep(10)


def windows(x, cuts=()):
    api, esxi = x.api, x.esxi
    shots, iso, raw = f"{x.work}/screens", f"{x.work}/windows.iso", f"{x.work}/windows.raw"
    os.makedirs(shots, exist_ok=True)
    title("a Windows installed on PVSCSI, in QEMU alone")
    _, link, index = new.KINDS["server-2022"]
    must("curl", "-fsSL", "--retry", "3", "-o", iso, new.LINK.format(link))
    new.answers(x.work, index, "bios", False, f"Tr-{secrets.token_hex(8)}", x.key)
    at = f"{x.work}/answers"
    shutil.move(f"{at}/answers.xml", f"{at}/Autounattend.xml")
    with open(f"{at}/drivers.ps1", "w", newline="") as f:
        f.write(READY.replace("\n", "\r\n"))
    must("genisoimage", "-quiet", "-J", "-r", "-V", "ANSWERS", "-o", f"{x.work}/answers.iso", at)
    must("truncate", "-s", "40G", raw)
    # Its discs are on IDE: this Windows has never seen SATA.
    discs = [y for n, f in enumerate((iso, f"{x.work}/answers.iso")) for y in ("-drive", f"if=none,id=cd{n},media=cdrom,readonly=on,file={f}", "-device", f"ide-cd,bus=ide.{n},drive=cd{n},bootindex={n + 1}")]

    def alone(*more):
        return subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-machine", "pc", "-cpu", "host", "-smp", "2", "-m", "4096", "-display", "none", "-vga", "std", "-usbdevice", "tablet", "-device", "pvscsi,id=c", "-drive",
                                 f"if=none,id=d,format=raw,cache=unsafe,discard=unmap,file={raw}", "-device", "scsi-hd,bus=c.0,drive=d,bootindex=0", "-nic", f"user,model=e1000e,hostfwd=tcp:127.0.0.1:{x.port}-:22", "-qmp", f"unix:{x.work}/qmp,server=on,wait=off", *more])

    def picture(name):
        shot = f"{x.work}/shot.ppm"
        try:
            q = Qmp(f"{x.work}/qmp")
            q("screendump", filename=shot)
            q.close()
            new.Image.open(shot).convert("RGB").save(f"{shots}/{name}.png")
        except (OSError, Failed) as e:
            print("    no picture:", e)

    grown = lambda: os.stat(raw).st_blocks >> 11
    began, n, q = time.monotonic(), 0, alone(*discs)
    while q.poll() is None and time.monotonic() - began < 80 * 60:
        time.sleep(60)
        n += 1
        if n % 4 == 0:
            picture(f"install-{n:02}")
            print(f"    minute {n}: {grown()} MiB", flush=True)
        if n == 15 and grown() < 200:
            q.kill()
            check(False, "its installer sees a disk on PVSCSI")
            return
    if not check(q.poll() == 0, "it is installed, and switches itself off", grown(), "MiB,", round((time.monotonic() - began) / 60), "minutes"):
        q.kill()
        return
    q, ssh = alone(), Guest(x.port, x.key)
    ssh.a[-1] = "Administrator@127.0.0.1"
    host = lambda s: s("hostname")[1].strip().upper() == "TRIAL-WIN"
    ready = check(wait(lambda: host(ssh), 1500), "somebody can log in")
    picture("alone")
    look = "powershell -NoProfile -Command \"Get-Disk | ? IsBoot | % { 'BOOT ' + $_.BusType + ' ' + $_.FriendlyName }; Get-CimInstance Win32_SystemDriver | ? Name -match '^(lsi_sas|pvscsi|storahci|stornvme)$' | % { $_.Name + ' ' + $_.State + ' ' + $_.StartMode }; Get-PnpDevice -PresentOnly -Class SCSIAdapter | % { $_.FriendlyName }\""
    print(ssh(look, 180)[1], flush=True)
    ssh("shutdown /s /t 0")
    if not check(wait(lambda: q.poll() is not None, 600) and ready, "and it is off"):
        q.kill()
        return
    # Brought as it is, and as if it had been on a controller that has nothing here like it.
    esxi.now(rate=2e8)
    esxi.has(*[machine(key, name, [(raw, c)], model="VirtualE1000e") | {"guest": "windows2019srvNext_64Guest"} for key, name, c in (("71", "as it was", PVSCSI), ("72", "on SATA", PARALLEL))])
    x.connect()
    if not cuts:
        title("on SATA")
        print("   ", json.dumps(api.call("GET", f"/origins/{x.origin}/machines/72")[1])[:2500], flush=True)
        _, w = x.bring("72", 9572)
        w.a[-1] = "Administrator@127.0.0.1"
        good = wait(lambda: host(w), 600)
        print(f"    MEASURED: installed on PVSCSI and brought on SATA, {'it starts' if good else 'it does not start (its screen is in on-sata.png)'}", flush=True)
        with open(f"{shots}/on-sata.png", "wb") as f:
            f.write(screen(api, 9572))
        api.remove(9572)
    title("on PVSCSI")
    print("   ", json.dumps(api.call("GET", f"/origins/{x.origin}/machines/71")[1])[:2500], flush=True)
    began = time.monotonic()
    _, w = x.bring("71", 9571)
    w.a[-1] = "Administrator@127.0.0.1"
    good = check(wait(lambda: host(w), 1200), "installed on PVSCSI and brought with it, it starts the first time, and nobody touched it", round(time.monotonic() - began), "s")
    with open(f"{shots}/on-pvscsi.png", "wb") as f:
        f.write(screen(api, 9571))
    if not good:
        return
    seen = w(look, 180)[1]
    print(seen, flush=True)
    check("BOOT" in seen and "ATA" not in next(l for l in seen.splitlines() if "BOOT" in l).split()[1:2], "and from that controller")
    title("it writes while its disk does not answer")
    esxi.now(rate=2e7)
    windows_writes(x, 9571, w, cuts or (180, 60, 60))
    if cuts:
        x.one_way()
        return api.remove(9571)
    esxi.now(rate=2e8)
    check(x.arrived(9571), "all of its disk arrived")
    check("no problems" in w("chkdsk C: /scan", 900)[1].lower(), "Windows finds its disk well")
    x.one_way()
    title("to VirtIO, as chapter 15 says")
    v = api.do("POST", "/downloads", {"url": new.DRIVERS, "name": "drivers.iso", "unchecked": True})
    check(v["state"] == "ok", "the disc of the drivers")
    api.do("PUT", "/vms/9571/disc", {"iso": "drivers.iso"})
    time.sleep(15)
    print(w("powershell -NoProfile -Command \"$e = Get-Volume | ? DriveType -eq 'CD-ROM' | % { $_.DriveLetter + ':\\virtio-win-guest-tools.exe' } | ? { Test-Path $_ } | Select -First 1; $p = Start-Process $e '/install /quiet /norestart' -PassThru -Wait; 'ended with ' + $p.ExitCode\"", 1200)[1])
    check(wait(lambda: (api.vm(9571).get("agent") or {}).get("state") == "up", 600), "its guest agent answers")
    api.do("PUT", "/vms/9571/disc", {"iso": None})
    r = subprocess.run([sys.executable, f"{HERE}/windows.py", "--vm", "9571", "--ssh", str(x.port), "--key", x.key, "--pictures", shots, "bus"], env=os.environ | {"PASSWORD": t.password()})
    check(r.returncode == 0, "from PVSCSI to VirtIO, and back")
    api.remove(9571)
    title("it writes while the drive here has no room")
    room(x, 60)
    esxi.now(rate=2e8)
    x.connect()
    _, w = x.bring("71", 9573, locations=["room"])
    w.a[-1] = "Administrator@127.0.0.1"
    check(wait(lambda: host(w), 1200), "it starts")
    esxi.now(rate=2e7)
    windows_writes(x, 9573, w, (None, None))


KINDS = ("ext4", "xfs")


def stopped(x, id, how):
    """A pause because of a disk, and that it goes on. `how`: the seconds without a line, or None for a drive without room."""
    api = x.api
    if how:
        x.esxi.line(False)
        was = wait(lambda: api.vm(id)["status"] != "running", how)
        time.sleep(how - 20)
        x.esxi.line(True)
    else:
        fill = "/srv/room/fill"
        must("sh", "-c", f"fallocate -l $(($(df -B1 --output=avail /srv/room | tail -1) - 60000000)) {fill}")
        was = wait(lambda: api.vm(id)["status"] != "running", 300)
        time.sleep(20)
        os.remove(fill)
        api.said("POST", f"/vms/{id}/power/resume")
    check(was, id, "it was paused, so this tries something", how or "without room")
    if not check(wait(lambda: api.vm(id)["status"] == "running" and not (x.arriving(id) or {}).get("trouble"), 180), id, "and goes on", api.vm(id).get("problem")):
        # After it nothing else says anything.
        print(sh("journalctl", "-u", "oxhive", "--no-pager", "-n", "40"), flush=True)
        raise SystemExit(f"{id} stays paused")
    time.sleep(20)


def room(x, gib):
    if not os.path.exists("/srv/room"):
        must("sh", "-c", f"truncate -s {gib}G /var/tmp/room.img && mkfs.ext4 -q /var/tmp/room.img && mkdir -p /srv/room && mount -o loop /var/tmp/room.img /srv/room && chown oxhive: /srv/room")
        must("sh", "-c", "mkdir -p /etc/systemd/system/oxhive.service.d && printf '[Service]\\nReadWritePaths=/srv/room\\n' >/etc/systemd/system/oxhive.service.d/room.conf && systemctl daemon-reload && systemctl restart oxhive")
        x.api.login()
        x.api.do("POST", "/storage", {"name": "room", "path": "/srv/room"})


def writes(x):
    """After a pause because of a disk, QEMU tells PVSCSI that what was waiting ended badly although it did not. Whether that harms who writes."""
    api, esxi, at = x.api, x.esxi, f"{x.work}/tree-w"
    folders, disks = " ".join(f"/w/{k}" for k in KINDS), []
    os.makedirs(at, exist_ok=True)
    for k in KINDS:
        raw = f"{x.work}/{k}.raw"
        must("truncate", "-s", "1200M", raw)
        must(f"mkfs.{k}", "-q", "-L", f"w-{k}", raw)
        must("mount", "-o", "loop", raw, at)
        must(sys.executable, f"{HERE}/writer.py", "make", at, "768")
        must("umount", at)
        disks.append(raw)
    mount = "; ".join(f"mkdir -p /w/{k}; mount LABEL=w-{k} /w/{k}" for k in KINDS)
    errors = "cat /sys/block/sd?/device/ioerr_cnt | tr '\\n' ' '"
    room(x, 9)
    for n, (there, full) in enumerate(((PVSCSI, False), (AHCI, False), (PVSCSI, True), (AHCI, True))):
        id, key = 9580 + n, str(80 + n)
        title(f"{there}, {'a drive without room' if full else 'without a line'}")
        esxi.line(True)
        esxi.now(rate=LINE)
        esxi.has(machine(key, f"w{n}", [(f, there) for f in (x.system, *disks)]))
        x.connect()
        _, ssh = x.bring(key, id, **({"locations": ["room"] * 3} if full else {}))
        x.runs(id, ssh, "it runs")
        with open(f"{HERE}/writer.py", "rb") as f:
            subprocess.run([*ssh.a, "cat >/root/writer.py"], input=f.read(), timeout=60)
        print("   ", ssh(f"{mount}; mount | grep ' /w/'; cat /sys/block/sd?/device/vendor; cd /sys/kernel/tracing && echo 'result != 0' >events/scsi/scsi_dispatch_cmd_done/filter && echo 1 >events/scsi/scsi_dispatch_cmd_done/enable; {errors}", 120)[1])
        ssh(f"nohup python3 /root/writer.py write {folders} >/root/writer.log 2>&1 &")
        time.sleep(15)
        for how in (None, None) if full else (180, 60, 60):
            stopped(x, id, how)
        ssh("touch /run/stop")
        check(wait(lambda: ssh("test -e /root/kept.json")[0] == 0, 300), id, "it ends writing", ssh("cat /root/writer.log")[1][-500:])
        print("    MEASURED: answers that were an error, for each disk:", ssh(errors)[1], flush=True)
        print(ssh("grep -v '^#' /sys/kernel/tracing/trace | sed 's/.*cmnd=(//' | cut -d' ' -f1 | sort | uniq -c; grep -v '^#' /sys/kernel/tracing/trace | head -8; dmesg | grep -E 'FAILED Result|CDB: |I/O error|EXT4-fs|XFS|JBD2|emount' | tail -40", 60)[1][-6000:], flush=True)
        said = ssh("dmesg | grep -E 'I/O error.*[(]WRITE[)]|EXT4-fs (error|warning)|JBD2: |Aborting journal|Buffer I/O error|XFS .*([Ee]rror|[Ss]hut|orrupt)|Remounting filesystem read-only' ; echo end")[1]
        check(said == "end", id, "no write failed for its system, and no file system complains", said[-800:])
        check(ssh("grep -c ' /w/[a-z0-9]* [a-z0-9]* rw' /proc/mounts")[1] == str(len(KINDS)), id, "both can still be written")
        esxi.now(rate=1e9)
        check(x.arrived(id), id, "all arrived")
        esxi.line(False)
        api.said("POST", f"/vms/{id}/power/shutdown")
        check(wait(lambda: api.vm(id)["status"] == "stopped", 180), id, "it is off")
        for i, k in enumerate(KINDS, 1):
            seen, place = f"{x.work}/seen.raw", api.vm(id)["disks"][i].get("place")
            path = must("find", "/srv/room", "-path", f"*/{place['file']}") if place else f"{cards.MACHINES}/{id}/disk-{i}.qcow2"
            must("qemu-img", "convert", "-O", "raw", path, seen)
            r = subprocess.run(["e2fsck", "-fn", seen] if k == "ext4" else ["xfs_repair", "-n", seen], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            check(r.returncode == 0, id, k, "is well for its own tool", r.returncode, r.stdout[-600:])
            os.remove(seen)
        api.turn(id, "start")
        x.runs(id, ssh, "it starts again")
        ssh(mount, 60)
        s, out = ssh(f"python3 /root/writer.py check {folders}", 900)
        v = json.loads(out.splitlines()[-1]) if s == 0 else {}
        check(v.get("how many lost") == 0 and v["errors"] == 0 and v["written"] > 100, id, "all that it was told was kept is there, and nothing else changed", out[-900:])
        s, out = ssh("cd / && sha256sum -c --quiet /root/sums && echo whole", 1200)
        check(s == 0 and out.endswith("whole"), id, "every file of the system is as it was", out[-400:])
        api.remove(id)


# What Windows writes: small new files, each one waited for, and meanwhile it reads its own.
WRITER = r"""
$ErrorActionPreference = 'Stop'
New-Item -Force -ItemType Directory C:\w\f | Out-Null
$sha = [Security.Cryptography.SHA256]::Create()
function Piece($n) { $h = $sha.ComputeHash([Text.Encoding]::ASCII.GetBytes("n $n")); $b = New-Object byte[] (4096 * (1 + $n % 5)); for ($i = 0; $i -lt $b.Length; $i += 32) { [Buffer]::BlockCopy($h, 0, $b, $i, 32) }; ,$b }
if ($args[0] -eq 'check') {
    $lost = @(); $read = @(); $new = @()
    foreach ($n in [IO.File]::ReadAllLines('C:\w\kept.txt')) {
        try { if ([Convert]::ToBase64String([IO.File]::ReadAllBytes("C:\w\f\$n")) -ne [Convert]::ToBase64String((Piece ([int]$n)))) { $lost += $n } } catch { $lost += $n }
    }
    foreach ($l in [IO.File]::ReadAllLines('C:\w\read.txt')) { $h, $t, $p = $l -split ' ', 3; if ("$([IO.File]::GetLastWriteTimeUtc($p).Ticks)" -ne $t) { $new += "$p $([IO.File]::GetLastWriteTimeUtc($p))" } elseif ((Get-FileHash $p).Hash -ne $h) { $read += $p } }
    $wrong = [IO.File]::ReadAllLines('C:\w\wrong.txt')
    "RESULT written $([IO.File]::ReadAllLines('C:\w\kept.txt').Count) lost $($lost.Count) read $([IO.File]::ReadAllLines('C:\w\read.txt').Count) other $($read.Count) errors $($wrong.Count)"
    $new | % { "Windows wrote it again: $_" }; $lost | Select -First 5; $read | Select -First 5; $wrong | Select -First 5
    exit
}
$own = Get-ChildItem C:\Windows\System32 -File | ? Length -gt 100000 | ? { try { [IO.File]::OpenRead($_.FullName).Close(); $true } catch { $false } } | Get-Random -Count 1500
$kept = @(); $wrong = @(); $read = @(); $n = 0
while (-not (Test-Path C:\w\stop)) {
    $n++
    try {
        $b = Piece $n
        $f = New-Object IO.FileStream "C:\w\f\$n", 'Create', 'Write', 'None', 4096, 'WriteThrough'
        try { $f.Write($b, 0, $b.Length); $f.Flush($true) } finally { $f.Close() }
        $kept += $n
    } catch { $wrong += "write $n $_" }
    if ($n % 4 -eq 0 -and $read.Count -lt $own.Count) {
        $p = $own[$read.Count].FullName
        try { $t = [IO.File]::GetLastWriteTimeUtc($p).Ticks; $read += "$((Get-FileHash $p).Hash) $t $p" } catch { $wrong += "read $p $_"; $read += "failed $t $p" }
    }
}
[IO.File]::WriteAllLines('C:\w\kept.txt', [string[]]$kept); [IO.File]::WriteAllLines('C:\w\read.txt', [string[]]$read); [IO.File]::WriteAllLines('C:\w\wrong.txt', [string[]]$wrong)
Set-Content C:\w\done yes
"""
EVENTS = ("powershell -NoProfile -Command \"Get-WinEvent -EA SilentlyContinue -FilterHashtable @{LogName='System';StartTime=(Get-Date).AddHours(-3)} | ? { $_.Level -in 1,2,3 -or $_.ProviderName -match 'disk|ntfs|pvscsi|stor|volmgr' } | "
          "% { 'EVENT ' + $_.ProviderName + ' ' + $_.Id + ' ' + $_.TimeCreated.ToString('HH:mm:ss') + ' ' + ($_.Message -replace '\\s+',' ').Substring(0,[Math]::Min(150,($_.Message -replace '\\s+',' ').Length)) }\"")


def windows_writes(x, id, w, hows):
    """What it was told of its writes, what its log says and what there is in the end."""
    subprocess.run([*w.a, "powershell -NoProfile -Command \"[IO.File]::WriteAllText('C:\\w.ps1',[Console]::In.ReadToEnd())\""], input=WRITER, text=True, timeout=120)
    print(w("rmdir /s /q C:\\w & schtasks /create /f /tn w /ru SYSTEM /sc once /st 00:00 /tr \"powershell -NoProfile -ep bypass -File C:\\w.ps1\" & schtasks /run /tn w", 120)[1][-300:])
    check(wait(lambda: w("dir /b C:\\w\\f | find /c /v \"\"", 30)[1].isdigit() and int(w("dir /b C:\\w\\f | find /c /v \"\"", 30)[1]) > 20, 300), id, "it writes")
    if isinstance(hows[0], tuple):
        # So slow that its disk is still arriving at the last cut.
        x.esxi.now(rate=8e6)
    for how in hows:
        one_cut(x, id, w, *how) if isinstance(how, tuple) else stopped(x, id, how)
    check(x.arriving(id), id, "its disk was still arriving")
    w("echo yes > C:\\w\\stop")
    check(wait(lambda: w("if exist C:\\w\\done echo yes")[1] == "yes", 600), id, "it ends writing")
    x.esxi.now(rate=1e9)
    check(x.arrived(id), id, "all arrived")

    def look(when):
        out = w("powershell -NoProfile -ep bypass -File C:\\w.ps1 check", 1500)[1]
        r = re.search(r"RESULT written (\d+) lost (\d+) read (\d+) other (\d+) errors (\d+)", out)
        check(r and int(r[1]) > 100 and r.groups()[1::2] == ("0", "0") and r[5] == "0" and out.count("wrote it again") < 10, id, when, "what it was told was kept is there, and what it read was right", out[-900:])
        check("no problems" in w("chkdsk C: /scan", 900)[1].lower(), id, when, "chkdsk finds nothing")

    look("running")
    said = w(EVENTS, 300)[1]
    print("    its log:", *sorted(l for l in said.splitlines() if l.startswith("EVENT")), sep="\n      ", flush=True)
    # A write that was lost, a file system that is damaged, a volume that could not be written, a bad block.
    harm = [l for l in said.splitlines() if re.match(r"EVENT \S*(disk|ntfs|volmgr)\S* (7|50|55|57|98|137|140) ", l, re.I) and not re.search(r"ntfs\S* 98 .*healthy", l, re.I)]
    check(not harm, id, "its log tells of no harm", harm[:5])
    w("shutdown /r /t 0")
    time.sleep(60)
    check(wait(lambda: w("hostname")[1].strip().upper() == "TRIAL-WIN", 900), id, "it starts again")
    look("after starting again")


def screen(api, id):
    c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=60)
    c.request("GET", f"/api/vms/{id}/screen", headers={"x-oxhive": "1", "cookie": api.cookie})
    return c.getresponse().read()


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


PARTS = {"live": live, "hard": hard, "full": full, "turned": turned, "backup": backup, "several": several, "drivers": drivers, "writes": writes, "windows": windows, "cuts": cuts, "other": other}
if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image")
    p.add_argument("--licence-accepted", action="store_true")
    p.add_argument("--work", required=True)
    p.add_argument("parts", nargs="+", choices=PARTS, metavar="PART")
    a = p.parse_args()
    if os.geteuid() != 0 or (not a.image and set(a.parts) & {"live", "hard", "full", "turned", "backup", "drivers", "writes"}) or ({"windows", "cuts"} & set(a.parts) and not a.licence_accepted):
        sys.exit(__doc__)
    main(a)
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:300] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
