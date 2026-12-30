#!/usr/bin/env python3
"""Does what the guide says of storage and protection (docs/guide/20 to 35) in servers that are made for it, with the commands and the
page that a person would use, and with a Linux at work inside the machines.

    packaging/trial/storage.py --image CLOUD.img --deb OXHIVE.deb --work DIR [--rehearse] PART...

Parts: node (a second drive, fstab, restarts, a drive that is missing), pools (LVM and ZFS), containers, database (restoring in every way), copies (NFS, SMB, S3 and another
server, with the line slow and cut), network (disks of machines on NFS, SMB, iSCSI and NVMe over TCP), sites (a machine that goes on in another node), clean (a program of ours that encrypts the files of the machine). See nodes.py for what it needs.

With `--rehearse`, every part with shorter waits and less data: to see in less than an hour that the trial itself is right. Its figures are not for the guide."""
import argparse, base64, json, os, re, time

import nodes
from nodes import Browser, Node, check, run_parts, say, show, wait

P = argparse.ArgumentParser()
P.add_argument("--image", required=True)
P.add_argument("--deb", required=True)
P.add_argument("--work", required=True)
P.add_argument("--rehearse", action="store_true")
P.add_argument("parts", nargs="+", choices=["node", "pools", "containers", "database", "copies", "network", "sites", "clean"])
A = P.parse_args()
if A.rehearse:
    nodes.most = 900
W = os.path.abspath(A.work)
os.makedirs(W)


def of(whole, rehearsed):
    """Seconds, or how much: what the trial needs, and what is enough to see that its steps are right."""
    return rehearsed if A.rehearse else whole


def node(name="shop", number=1, **k):
    n = Node(name, number, A.image, W, **k).on()
    n.install(A.deb)
    check(n.login(), name, "the page lets the administrator in")
    return n


def zfs(n):
    """Debian gives its source, and it is built in the node."""
    here = os.path.dirname(os.path.abspath(__file__))
    with open(f"{here}/../debian/zfs.sh") as script, open(f"{here}/../iso/day") as day:
        # The servers of guide-storage.yml are still Ubuntu, which has it ready made.
        ready = "if grep -q '^ID=ubuntu' /etc/os-release; then sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy zfsutils-linux >/tmp/zfs.log 2>&1 || { tail -20 /tmp/zfs.log; exit 1; }; exit 0; fi\n"
        n.ok(ready + f"export DAY={day.read().strip()}\n" + script.read(), timeout=2400, quiet=True)


def unit(n, text):
    """`sudo systemctl edit oxhive`: what was there stays, and this is added where the editor says."""
    n.edit("sudo systemctl edit oxhive", "python3 - \"$1\" <<'PY'\nimport sys\np = sys.argv[1]; t = open(p).read().splitlines()\ni = next((i for i, l in enumerate(t) if l.startswith('### Anything between here')), -1)\n"
           f"t[i + 1:i + 1] = {text.splitlines()!r}\nopen(p, 'w').write('\\n'.join(t) + '\\n')\nPY")


def follow(n, blocks):
    """The commands that the page gives, in their order, as they are written there."""
    show("the page gives:", blocks)
    for i, b in enumerate(blocks):
        if b == "systemctl edit oxhive":
            unit(n, blocks[i + 1])
        elif b.startswith("nano "):
            n.add_args(blocks[i + 1])
        elif b.startswith("install ") and "/dev/stdin" in b:
            n.ok(f"openssl rand -base64 24 | sudo {b}")
        elif b.startswith(("systemctl ", "install ")):
            n.ok(f"sudo {b}")
    wait(lambda: n.call("GET", "/me")[0] in (200, 401), 90)
    check(n.login(), "Oxhive is back after its restart")


def fstab(n, serial, at):
    n.ok(f"sudo mkfs.ext4 -q /dev/disk/by-id/virtio-{serial}\nsudo mkdir -p {at}\n"
         f"echo \"UUID=$(sudo blkid -s UUID -o value /dev/disk/by-id/virtio-{serial})  {at}  ext4  defaults,nofail  0  2\" | sudo tee -a /etc/fstab\nsudo systemctl daemon-reload\nsudo mount -a\nfindmnt {at}")


class Guest:
    """A Linux in a machine of a node."""

    def __init__(self, n, name="shop", port=2201, disk=0, memory=1024, id=None):
        self.n, self.port, self.name = n, port, name
        if not n.run("test -f ~/key", quiet=True)[0] == 0:
            n.write("/home/ana/key", open(n.key).read(), sudo=False)
            n.ok("chmod 600 ~/key", quiet=True)
        n.upload(f"/imports/{name}.qcow2", A.image)
        n.do("POST", f"/imports/{name}.qcow2", {"name": name, "cores": 2, "memory_mib": memory, "bus": "virtio", "firmware": "uefi", "guest": {"hostname": name, "user": "ana", "ssh_keys": [open(n.key + ".pub").read().strip()], "network": {"mode": "dhcp"}, "agent": False}})
        self.id = next(v["id"] for v in n.get("/vms") if v["settings"]["name"] == name)
        n.do("POST", f"/vms/{self.id}/disks/0/resize", {"size_gib": 10})
        if disk:
            n.do("POST", f"/vms/{self.id}/disks", {"size_gib": disk, "bus": "virtio"})
        self.forward(self.id, port)

    def forward(self, id, port):
        s = self.n.get(f"/vms/{id}")["settings"]
        s["networks"][0]["forwards"] = [{"host": port, "guest": 22}]
        self.n.do("PUT", f"/vms/{id}", s)

    def status(self, id=None):
        return self.n.get(f"/vms/{id or self.id}")["status"]

    def power(self, what, id=None):
        if what != "shutdown":
            self.n.do("POST", f"/vms/{id or self.id}/power/{what}")
            return
        # Oxhive waits a minute and says it. A system inside a node that is itself a machine can take more, but it has to end by itself.
        # What is asked while it still starts is lost, so it is asked again, as a person does.
        begun = time.time()
        while self.status(id) != "stopped" and time.time() < begun + 600:
            self.n.do("POST", f"/vms/{id or self.id}/power/shutdown", good=None)
            time.sleep(2)
        if not check(self.status(id) == "stopped", f"its system shut down, {time.time() - begun:.0f} s after asking for it"):
            self.stuck(id)
            self.n.do("POST", f"/vms/{id or self.id}/power/stop")

    def stuck(self, id=None):
        """What there is to see when a system does not answer: its screen, and how busy the node is."""
        s, screen = self.n.call("GET", f"/vms/{id or self.id}/screen")
        if s == 200 and isinstance(screen, bytes):
            os.makedirs(f"{W}/pictures", exist_ok=True)
            with open(f"{W}/pictures/screen-{self.n.name}-{id or self.id}-{time.time():.0f}.png", "wb") as f:
                f.write(screen)
        self.n.run("uptime; free -m; df -h /var/lib/oxhive; top -bn1 | sed -n '1,12p'")

    def run(self, script, port=None, wait_for=0, timeout=900, quiet=False):
        # A machine inside another one may say nothing for more than the half minute that ssh waits by itself.
        inner = f"ssh -q -i ~/key -p {port or self.port} -o BatchMode=yes -o ConnectTimeout=5 -o ServerAliveInterval=10 -o ServerAliveCountMax=30 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null ana@127.0.0.1 bash -s <<'INSIDE'\n"
        end = time.time() + wait_for
        while True:
            code, out = self.n.run(inner + script + "\nINSIDE", timeout=timeout, quiet=True)
            if code != 255 or time.time() > end:
                break
            time.sleep(3)
        if not quiet:
            for l in script.strip().splitlines()[:30]:
                print("     in the machine $", l, flush=True)
            for l in out.splitlines()[-30:]:
                print("       ", l, flush=True)
        return code, out

    def ok(self, script, **k):
        code, out = self.run(script, **k)
        if code:
            raise RuntimeError(f"in the machine, it ended with {code}{', which is that of ssh when the machine does not answer' if code == 255 else ''}: {script[:200]}: {out[-1200:]}")
        return out

    def up(self, port=None, seconds=900, id=None):
        begun = time.time()
        good = check(self.run("true", port=port, wait_for=seconds, quiet=True)[0] == 0, "the system of the machine answers")
        show(f"after {time.time() - begun:.0f} s")
        if not good:
            self.stuck(id)
        return good

    def goes_on(self, before):
        """After a restart of Oxhive, that may not have reached the machine yet: what it says first is told, and that it is the same life is what counts."""
        begun, first = time.time(), self.status()
        good = wait(lambda: self.status() == "running", 20, 0.2)
        took = time.time() - begun
        now = self.ok("cat /proc/sys/kernel/random/boot_id")
        check(good and now == before, f"the machine did not notice the restart of Oxhive, which said first that it was {first}, and {'running' if good else self.status()} {took:.1f} s after")

    def backup(self, id=None):
        self.n.do("POST", f"/vms/{id or self.id}/backups")
        return max((b for b in self.n.get("/backups")["items"] if b["vm"] == (id or self.id) and b.get("of", "own") == "own"), key=lambda b: b["created"])


def location(n, name):
    return next((l for l in n.get("/storage") if l["name"] == name), None)


# ---- 21 and 30: drives and restarts ----

def part_node():
    n = node(drives={"FAST": 12, "BACK": 12}, memory=4096, cores=3)
    b = Browser(W)
    say("21, Add one: fstab with nofail, and the commands")
    fstab(n, "FAST", "/mnt/fast")
    n.ok("sudo install -d -o oxhive -g oxhive -m 700 /mnt/fast/oxhive")
    unit(n, "[Service]\nReadWritePaths=-/mnt/fast")
    n.ok("sudo systemctl restart oxhive")
    n.login()
    b.open(n, "/storage")
    b.press("Add location")
    b.fill("Name", "fast")
    b.fill("Kind", "Folder")
    b.fill("Folder", "/mnt/fast/oxhive")
    b.press("Add")
    b.closed()
    b.sees("fast", whole=True)
    check(wait(lambda: (location(n, "fast") or {}).get("ready"), 30), "fast is ready", location(n, "fast"))
    b.picture("storage")
    say("A machine with a second disk there")
    g = Guest(n, disk=0)
    n.do("POST", f"/vms/{g.id}/disks", {"size_gib": 6, "bus": "virtio", "location": "fast"})
    s = n.get(f"/vms/{g.id}")["settings"]
    s["autostart"] = {"order": 1, "delay_secs": 0}
    n.do("PUT", f"/vms/{g.id}", s)
    g.power("start")
    g.up()
    g.ok("sudo mkfs.ext4 -q /dev/disk/by-id/virtio-disk1 && sudo mkdir -p /srv/shop && echo '/dev/disk/by-id/virtio-disk1 /srv/shop ext4 defaults,nofail 0 2' | sudo tee -a /etc/fstab && sudo mount /srv/shop && sudo dd if=/dev/urandom of=/srv/shop/photos.bin bs=1M count=%d status=none && cd /srv/shop && sudo sh -c 'sha256sum photos.bin > photos.sum' && sync && cat photos.sum" % of(300, 50))
    whole = lambda: g.run("cd /srv/shop && sha256sum -c photos.sum")[1].endswith("OK")
    say("Restarting only Oxhive: the machine goes on")
    before = g.ok("cat /proc/sys/kernel/random/boot_id")
    n.ok("sudo systemctl restart oxhive")
    n.login()
    g.goes_on(before)

    def back(what):
        n.login()
        wait(lambda: g.status() in ("running", "stopped"), 60)
        if g.status() != "running":
            show("the machine did not start by itself")
            g.power("start")
        g.up()
        check(whole(), what, "what the machine had in its disk is whole")

    say("Restarting the node")
    g.power("shutdown")
    n.restart()
    check(n.run("findmnt -n /mnt/fast")[0] == 0, "the system mounted the drive by itself")
    n.login()
    check(wait(lambda: location(n, "fast")["ready"], 60), "fast is ready after the restart")
    back("after the restart,")

    say("30, On another drive: the commands that the page gives")
    old = g.backup()
    fstab(n, "BACK", "/mnt/backups")
    b.open(n, "/backups")
    b.press("Use another drive…")
    blocks = b.blocks()
    chapter = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/guide/30-backups.md")).read()
    for c in blocks:
        for line in c.splitlines():
            check(line in chapter, "the chapter has the same as the page:", line)
    before = g.ok("cat /proc/sys/kernel/random/boot_id")
    follow(n, blocks)
    g.goes_on(before)
    v = n.get("/backups")
    check(v["location"] == "/mnt/backups" and not v.get("error"), "the new folder is the one in use", v["location"], v.get("error"))
    b.open(n, "/backups")
    b.press("Bring them here")
    b.press("Bring them")
    b.closed()
    # Its name is another one in each repository. What says that it is that one is its moment, and that it was read back.
    brought = lambda: next((x for x in n.get("/backups")["items"] if (x["vm"], x["created"]) == (g.id, old["created"])), None)
    check(wait(lambda: (brought() or {}).get("verified"), 300) and brought()["verified"]["damaged"] == 0, "the backup from before was brought, and read back:", brought())
    g.backup()

    say("The node starts without the drive of the backups")
    g.power("shutdown")
    n.shut_down()
    n.missing = {"BACK"}
    n.on()
    alive = wait(lambda: n.run("systemctl is-active oxhive", quiet=True)[1] == "active", 60)
    n.run("systemctl status oxhive --no-pager -n 5; systemctl list-units --failed --no-pager; journalctl -b -u oxhive --no-pager | tail -5; systemctl list-jobs --no-pager")
    if check(alive, "Oxhive works without the drive of the backups"):
        n.login()
        show("the page of backups says", n.get("/backups").get("error"))
        check(n.run("sudo find /mnt/backups -mindepth 1 | head")[1] == "", "nothing was written where the drive should be")
        back("without the drive of the backups,")
        n.do("POST", f"/vms/{g.id}/backups", good=False)
        alert = lambda: [a for a in (n.get("/alerts").get("data") or {}).get("alerts", []) if a.get("key") == "backup_store:location"]
        check(wait(alert, 180, 5), "there is an alert:", alert())
        b.open(n, "/backups")
        b.sees("is not mounted")
        b.picture("without-the-drive-of-the-backups")
        nothing = lambda: n.run("findmnt -n /mnt/backups; sudo find /mnt/backups -mindepth 1 | head")[1] == ""
        backs = lambda: wait(lambda: not n.get("/backups").get("error"), 60)

        say("The drive comes later, and nothing is restarted")
        n.plug("BACK")
        n.ok("sudo mount -a; findmnt /mnt/backups")
        check(backs(), "the backups are there again", n.get("/backups").get("error"))
        g.backup()

        say("It is pulled out while everything works")
        n.pull("BACK")
        n.do("POST", f"/vms/{g.id}/backups", good=False)
        check(g.status() == "running", "the machine goes on running")
        show("the page of backups says", n.get("/backups").get("error"))
        n.run("sudo umount -l /mnt/backups")
        n.do("POST", f"/vms/{g.id}/backups", good=False)
        check(nothing(), "nothing was written where the drive should be")
        n.plug("BACK")
        n.ok("sudo mount -a; findmnt /mnt/backups")
        if not check(backs(), "with the drive again, and nothing restarted, the backups are there", n.get("/backups").get("error")):
            n.ok("sudo systemctl restart oxhive")
            n.login()
            check(backs(), "after restarting Oxhive they are", n.get("/backups").get("error"))
        g.backup()

        say("An older repository left in the folder of the system is not taken for it")
        n.ok("sudo umount /mnt/backups; sudo install -d -o oxhive -g oxhive -m 700 /mnt/backups; sudo -u oxhive mkdir /mnt/backups/backups /mnt/backups/tmp /mnt/backups/chunks; echo '{\"format\":1}' | sudo -u oxhive tee /mnt/backups/format.json; sudo sed -i 's|^\\(UUID.* /mnt/backups \\)|#\\1|' /etc/fstab; grep backups /etc/fstab")
        n.do("POST", f"/vms/{g.id}/backups", good=False)
        check(n.run("sudo ls /mnt/backups/backups")[1] == "", "nothing was written in it")
        n.ok("sudo rm -r /mnt/backups/*; sudo sed -i 's|^#\\(UUID.* /mnt/backups \\)|\\1|' /etc/fstab; sudo systemctl daemon-reload; sudo mount -a; findmnt /mnt/backups")
        check(backs(), "and with its drive everything is as before")

        say("With x-systemd.automount: the folder is there, and whoever looks waits for the drive")
        n.ok("sudo sed -i '\\# /mnt/backups #s/nofail/nofail,x-systemd.automount,x-systemd.device-timeout=8/' /etc/fstab; grep backups /etc/fstab; sudo umount /mnt/backups; sudo systemctl daemon-reload; sudo systemctl start mnt-backups.automount")
        check(backs(), "with the drive, looking mounts it")
        g.backup()
        n.pull("BACK")
        n.run("sudo umount -l /mnt/backups; sudo systemctl restart mnt-backups.automount; findmnt /mnt/backups")
        begun = time.time()
        n.do("POST", f"/vms/{g.id}/backups", good=False)
        show(f"refused after {time.time() - begun:.0f} s. The page of backups says", n.get("/backups").get("error"))
        time.sleep(25)
        for path in ("/backups", "/vms", "/storage", "/alerts", "/backups"):
            begun = time.time()
            s = n.call("GET", path, timeout=60)[0]
            check(s == 200 and time.time() - begun < 5, f"{path} does not wait for the drive: {time.time() - begun:.1f} s")
        check(g.status() == "running", "and the machine goes on")
        n.plug("BACK")
        check(wait(lambda: not n.get("/backups").get("error"), 120), "it comes back without mounting it by hand", n.get("/backups").get("error"))
        g.backup()
        n.ok("sudo sed -i 's/,x-systemd.automount,x-systemd.device-timeout=8//' /etc/fstab; sudo systemctl stop mnt-backups.automount; sudo systemctl daemon-reload; sudo mount -a; findmnt /mnt/backups")
        check(backs(), "and mounted at the start again")

        say("Whoever wrote the lines that the page gave before")
        old_lines = "[Unit]\nRequiresMountsFor=/mnt/backups\n[Service]\nReadWritePaths=/mnt/backups\nReadWritePaths=-/mnt/fast"
        n.write("/etc/systemd/system/oxhive.service.d/override.conf", old_lines)
        n.ok("sudo systemctl daemon-reload; sudo systemctl restart oxhive")
        n.login()
        show("what it finds", n.get("/backups")["repositories"]["drives"])
        b.open(n, "/backups")
        b.sees("Without the drive of the backups, this node would start none of its machines")
        b.press("See what to change…")
        given = b.blocks()
        b.picture("the-lines-to-change")
        check(given == ["systemctl edit oxhive", "RequiresMountsFor=/mnt/backups", "After=mnt-backups.mount", "ReadWritePaths=/mnt/backups", "ReadWritePaths=-/mnt/backups"], "the page gives the lines", given)
        n.edit("sudo systemctl edit oxhive", f"sed -i 's|^{given[1]}$|{given[2]}|; s|^{given[3]}$|{given[4]}|' \"$1\"")
        n.ok("cat /etc/systemd/system/oxhive.service.d/override.conf")
        check(not n.get("/backups")["repositories"]["drives"]["hard_lines"], "and with them changed it says nothing more")
        g.power("shutdown")

    say("The node starts without the drive of a location (nofail)")
    n.shut_down()
    n.missing = {"FAST"}
    n.on()
    if check(wait(lambda: n.run("systemctl is-active oxhive", quiet=True)[1] == "active", 60), "Oxhive works without the drive of the location"):
        n.login()
        l = location(n, "fast")
        check(not l["ready"], "the location is not available:", l.get("problem"))
        b.open(n, "/storage")
        b.sees("Not available", whole=True)
        b.picture("without-the-drive")
        n.do("POST", f"/vms/{g.id}/power/start", good=False)
        check(n.run("sudo find /mnt/fast -mindepth 1 | head")[1] == "", "nothing was written where the drive should be")
    n.shut_down()
    n.missing = set()
    n.on()
    n.login()
    check(wait(lambda: location(n, "fast")["ready"], 60), "with the drive again, the location is ready")
    back("with the drive again,")

    say("The backups on ZFS, that no line of fstab mounts")
    zfs(n)
    n.ok("""sudo truncate -s 8G /var/tmp/pool.img
sudo zpool create -m none backs /var/tmp/pool.img
sudo zfs create -o mountpoint=/srv/backs backs/oxhive
sudo install -d -o oxhive -g oxhive -m 700 /srv/backs/oxhive""")
    unit(n, "[Service]\nReadWritePaths=-/srv/backs\nReadWritePaths=-/srv/moved")

    def use(place):
        n.edit("sudoedit /etc/oxhive/oxhive.toml", f"sed -i 's|\\(\"--backup-dir\", \\)\"[^\"]*\"|\\1\"{place}\"|' \"$1\"")
        n.ok(f"sudo systemctl daemon-reload; sudo systemctl restart oxhive; grep -c '{place}' /etc/oxhive/oxhive.toml")
        n.login()
    trouble = lambda: n.get("/backups").get("error")
    use("/srv/backs/oxhive")
    g.backup()
    check(not trouble(), "the backups are on ZFS", trouble())
    n.ok("sudo zfs unmount backs/oxhive; findmnt /srv/backs; ls -la /srv/backs")
    n.do("POST", f"/vms/{g.id}/backups", good=False)
    check("is not mounted" in str(trouble()), "without its file system it says:", trouble())
    check(n.run("sudo find /srv/backs -mindepth 1 | head")[1] == "", "and nothing was written in the folder")
    n.ok("sudo zfs mount backs/oxhive")
    check(wait(lambda: not trouble(), 60), "mounted again, it goes on without a restart", trouble())
    g.backup()
    n.ok("sudo systemctl stop oxhive; sudo zfs set mountpoint=/srv/moved backs/oxhive; findmnt /srv/moved")
    use("/srv/moved/oxhive")
    check(not trouble() and n.get("/backups")["items"], "taken to another place on purpose, it is accepted", trouble())
    g.backup()


# ---- 21: LVM and ZFS ----

def part_pools():
    n = node(drives={"LVMD": 16, "ZFSD": 12}, memory=4096, cores=3)
    b = Browser(W)
    chapter = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/guide/21-locations.md")).read()
    chapter = chapter[chapter.index("\n## LVM and ZFS"):]
    typed = [re.sub(r"(?m)^   ", "", t) for t in re.findall(r"(?ms)^   ```(?:toml|sh)\n(.*?)^   ```", chapter)][:2]
    show("the chapter says to write", typed)
    n.ok("sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy lvm2 thin-provisioning-tools >/tmp/apt2.log 2>&1 || { tail -20 /tmp/apt2.log; exit 1; }", timeout=1200)
    zfs(n)
    n.ok(f"""sudo pvcreate -q /dev/disk/by-id/virtio-LVMD
sudo vgcreate -q vg0 /dev/disk/by-id/virtio-LVMD
sudo lvcreate -q --type thin-pool -L {of(5, 2)}G -n thin vg0
sudo zpool create tank /dev/disk/by-id/virtio-ZFSD
sudo zfs create tank/oxhive""")
    n.write("/etc/oxhive/volumes.toml", typed[0])
    n.ok(typed[1])
    for kind, name in (("LVM vg0/thin", "thin"), ("ZFS tank/oxhive", "tank")):
        b.open(n, "/storage")
        b.press("Add location")
        b.fill("Name", name)
        b.fill("Kind", kind)
        b.press("Add")
        b.closed()
        check(wait(lambda: (location(n, name) or {}).get("ready"), 30), kind, "is a location and is ready")
    b.open(n, "/storage")
    b.picture("pools")
    g = Guest(n, disk=0)
    n.do("POST", f"/vms/{g.id}/disks", {"size_gib": 4, "bus": "virtio", "location": "thin"})
    n.do("POST", f"/vms/{g.id}/disks", {"size_gib": 4, "bus": "virtio", "location": "tank"})
    g.power("start")
    g.up()
    for dev, at in (("disk/by-id/virtio-disk1", "lvm"), ("disk/by-id/virtio-disk2", "zfs")):
        g.ok(f"sudo mkfs.ext4 -q /dev/{dev} && sudo mkdir -p /srv/{at} && echo '/dev/{dev} /srv/{at} ext4 defaults,nofail 0 2' | sudo tee -a /etc/fstab && sudo mount /srv/{at} && sudo dd if=/dev/urandom of=/srv/{at}/photos.bin bs=1M count={of(300, 50)} status=none && cd /srv/{at} && sudo sh -c 'sha256sum photos.bin > photos.sum' && sync")
    whole = lambda: g.run("cat /srv/lvm/photos.bin | sha256sum | cut -c1-64 | grep -qf - /srv/lvm/photos.sum && cat /srv/zfs/photos.bin | sha256sum | cut -c1-64 | grep -qf - /srv/zfs/photos.sum && echo OK")[1].endswith("OK")
    check(whole(), "a disk in each one, with something in it")
    for i, to in ((1, "tank"), (2, "thin"), (1, "thin"), (2, "tank")):
        n.do("POST", f"/vms/{g.id}/disks/{i}/move", {"location": to})
        n.run("sudo lvs --noheadings -o lv_name,data_percent vg0; sudo zfs list -H -o name,used -t all")
        check(g.status() == "running" and whole(), "moved to", to, "while running, and whole")
    g.backup()

    say("The metadata, extended with the machine running")
    extend = re.search(r"`(sudo lvextend --poolmetadatasize[^`]*)`", chapter)[1]
    n.ok(f"sudo lvs -a -o lv_name,lv_size,metadata_percent vg0; {extend}; sudo lvs -a -o lv_name,lv_size,metadata_percent vg0")
    check(g.status() == "running" and whole(), "it went on, and it is whole")

    say("The pool fills up, first as LVM comes and then with errorwhenfull")
    n.do("POST", f"/vms/{g.id}/disks", {"size_gib": 8, "bus": "virtio", "location": "thin"})
    g.ok(f"nohup sudo dd if=/dev/urandom of=/dev/disk/by-id/virtio-disk3 bs=1M oflag=direct count={of(7000, 4000)} > /tmp/dd 2>&1 < /dev/null & sleep 1; lsblk")
    full = lambda: float(n.run("sudo lvs --noheadings -o data_percent vg0/thin", quiet=True)[1].strip() or 0) >= 99.9

    def fills(what):
        if not check(wait(full, 900, 1), "the pool is full"):
            return
        begun = time.time()
        paused = wait(lambda: g.status() == "paused", 150, 1)
        check(paused, f"{what}: the machine is paused {time.time() - begun:.0f} s after the pool was full:", n.get(f"/vms/{g.id}").get("problem"))
        show("the location says", location(n, "thin").get("warnings"))
        b.open(n, "/storage")
        b.picture(f"full-{what}")

    fills("default")
    n.ok(re.search(r"`(sudo lvchange --errorwhenfull[^`]*)`", chapter)[1])
    n.ok("sudo lvextend -q -L +1G vg0/thin")
    n.do("POST", f"/vms/{g.id}/power/resume", good=None)
    fills("errorwhenfull")
    n.ok("sudo lvextend -q -L +4G vg0/thin; sudo lvs vg0")
    n.do("POST", f"/vms/{g.id}/power/resume")
    check(wait(lambda: "copied" in g.run("cat /tmp/dd", quiet=True)[1], 600, 5), "with more room the copy ends:", g.run("cat /tmp/dd")[1])
    check(g.status() == "running" and whole(), "and the other disks are whole")

    say("Volumes without a machine: the folder of a machine is no longer there")
    lost = Guest(n, name="lost", port=2202)
    n.do("POST", f"/vms/{lost.id}/disks", {"size_gib": 2, "bus": "virtio", "location": "tank"})
    n.ok(f"sudo systemctl stop oxhive; sudo mv /var/lib/oxhive/vms/{lost.id} /root/lost; sudo systemctl start oxhive")
    n.login()
    seen = lambda: [v["name"] for v in (location(n, "tank") or {}).get("unused") or []]
    check(wait(seen, 60), "the location has a volume that nobody uses", seen())
    b.open(n, "/storage")
    b.press("Actions for tank")
    b.press("Volumes without a machine…")
    b.picture("without-a-machine")
    b.press("Delete…")
    b.press("Delete")
    b.closed()
    check(wait(lambda: not seen(), 60), "and it is deleted from there")

    g.power("shutdown")
    n.restart()
    n.login()
    check(wait(lambda: location(n, "thin")["ready"] and location(n, "tank")["ready"], 90), "the pools are ready after a restart")
    if g.status() != "running":
        g.power("start")
    g.up()
    check(whole(), "after the restart, what was in LVM and ZFS is whole")


# ---- 31: a container ----

def box(n, id, line, seconds=60):
    """In the terminal of a container, as its page does."""
    s, t = n.call("POST", f"/containers/{id}/terminal", {"cols": 200, "rows": 50})
    if s != 200:
        raise RuntimeError(f"terminal: {s} {t}")
    term, at, text = t.get("term", t.get("id")), 0, ""
    put = lambda w: n.call("POST", f"/containers/{id}/terminal/{term}", {"data": base64.b64encode(w.encode()).decode()})
    put(line + "; echo EN''D$?\r")
    end = time.time() + seconds
    while time.time() < end and not re.search(r"END\d+", text):
        s, v = n.call("GET", f"/containers/{id}/terminal/{term}?at={at}")
        if s != 200:
            break
        text += base64.b64decode(v.get("data", "")).decode(errors="replace")
        at = v.get("next", v.get("at", at))
    n.call("DELETE", f"/containers/{id}/terminal/{term}")
    show("in the container $", line)
    print("\n".join("        " + l for l in text.splitlines()[-12:]), flush=True)
    return text


def part_containers():
    n = node(memory=3072)
    n.ok("sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy runc xz-utils dmsetup nftables >/dev/null\nsudo systemctl enable --now oxhive-box\nsudo /usr/lib/oxhive/oxhive-box check")
    n.ok("sudo systemctl restart oxhive")
    n.login()
    wait(lambda: n.get("/containers")["state"] == "ok", 60)
    for ref in ("docker.io/library/postgres:16", "public.ecr.aws/docker/library/postgres:16"):
        n.do("POST", "/containers/images", {"reference": ref}, good=None)
        images = n.get("/containers/images")
        images = images if isinstance(images, list) else images.get("images", images.get("items", []))
        if images:
            break
    show("images", images)
    n.do("POST", "/containers/volumes", {"name": "db-data", "size_gib": 2})
    make = {"name": "db", "cpu": 100, "memory_mib": 512, "disk_gib": 4, "env": [{"name": "POSTGRES_PASSWORD", "value": "only-for-this-trial", "secret": True}], "mounts": [{"volume": "db-data", "path": "/var/lib/postgresql/data"}], "networks": [{"mode": "nat", "ports": []}]}
    n.do("POST", "/containers", {"settings": make, "image": images[0].get("digest", ref)})
    c = n.get("/containers")["data"][0]
    n.do("POST", f"/containers/{c['id']}/power/start")
    sql = lambda id, q: box(n, id, f"psql -U postgres -Atc \"{q}\"")
    check(wait(lambda: "END0" in sql(c["id"], "select 1"), 120, 5), "the database works in the container")
    sql(c["id"], "create table orders(id serial primary key, what text); insert into orders(what) select 'lamp ' || g from generate_series(1,5000) g; checkpoint")
    n.do("POST", f"/containers/{c['id']}/backups")
    back = max(n.get("/backups")["items"], key=lambda b: b["created"])
    show("the backup", back)
    sql(c["id"], "drop table orders")
    b = Browser(W)
    say("With the container still there, another one is made beside it")
    b.open(n, "/backups")
    b.press(f"Actions for {back['id']}")
    b.picture("menu-of-a-container")
    b.press("Restore…")
    b.press("Restore")
    b.closed()
    t = wait(lambda: next((t for t in n.get("/tasks") if t["action"].startswith("restore") and t["state"] != "running"), None), 120)
    check(t and t["state"] == "ok", "it is restored", t and t["message"])
    second = next((x for x in n.get("/containers")["data"] if x["id"] != c["id"]), None)
    if check(second, "there are two containers"):
        s = n.get(f"/containers/{second['id']}")["settings"]
        check(s["name"].startswith("db-restored") and s["mounts"][0]["volume"].startswith("db-data-restored"), "the new one has another name, and a volume of its own:", s["name"], s["mounts"])
        check("does not exist" in sql(c["id"], "select count(*) from orders"), "the one from before is as it was, without its table")
        n.do("DELETE", f"/containers/{second['id']}")
        n.do("DELETE", f"/containers/volumes/{s['mounts'][0]['volume']}")
    say("Without them")
    done = {t["id"] for t in n.get("/tasks")}
    n.do("POST", f"/containers/{c['id']}/power/stop", good=None)
    n.do("DELETE", f"/containers/{c['id']}")
    n.do("DELETE", "/containers/volumes/db-data")
    b.open(n, "/backups")
    b.press(f"Actions for {back['id']}")
    b.press("Restore…")
    b.press("Restore")
    b.closed()
    wait(lambda: any(t["id"] not in done and t["action"].startswith("restore") and t["state"] != "running" for t in n.get("/tasks")), 180)
    r = wait(lambda: (n.get("/containers")["data"] or [None])[0], 180)
    if not check(r, "the container is there again", r and r["id"]):
        show(n.get("/tasks")[:4])
        return
    wait(lambda: not any(t["state"] == "running" for t in n.get("/tasks")), 180)
    s = n.get(f"/containers/{r['id']}")["settings"]
    check(s["name"] == "db" and s["mounts"][0]["volume"] == "db-data", "it has its name and its volume", s)
    n.do("POST", f"/containers/{r['id']}/power/start", good=False)
    s = n.get(f"/containers/{r['id']}")["settings"]
    for e in s["env"]:
        if e.get("secret"):
            e["value"] = "only-for-this-trial"
    n.do("PUT", f"/containers/{r['id']}", s)
    n.do("POST", f"/containers/{r['id']}/power/start")
    got = wait(lambda: (lambda t: t if "END0" in t else None)(sql(r["id"], "select count(*), max(what) from orders")), 90, 5) or ""
    check("5000|" in got, "the 5000 orders of the backup are in the database")


# ---- 22: network drives, from the page ----

FLUSH = "sudo dd if=/dev/zero of={at} bs=4k count=400 oflag=direct,dsync 2>&1 | tail -1"


def part_network():
    """A server `nas` that is not of Oxhive, and two nodes that use its drives."""
    nas = Node("nas", 3, A.image, W, memory=1536, cores=1, drives={"DATA": 12, "ISCSI": 10, "NVME": 10}).on()
    n = node(memory=4096, cores=2)
    b = Browser(W)
    uid = n.ok("id -u oxhive", quiet=True)
    word = "only-for-this-trial"
    keeps = "Does the server keep what it confirms if its power goes?"
    nas.ok("sudo apt-get update -q >/dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy nfs-kernel-server samba targetcli-fb linux-modules-extra-$(uname -r) >/tmp/apt.log 2>&1 || { tail -20 /tmp/apt.log; exit 1; }", timeout=1200)
    nas.ok(f"""sudo mkfs.ext4 -q /dev/disk/by-id/virtio-DATA && sudo mkdir -p /export && sudo mount /dev/disk/by-id/virtio-DATA /export
sudo install -d -o {uid} -g {uid} -m 700 /export/machines
echo '/export/machines 10.87.0.0/24(rw,sync,no_subtree_check)' | sudo tee -a /etc/exports
sudo exportfs -ra && sudo exportfs -v
sudo useradd -M -s /usr/sbin/nologin machines
sudo install -d -o machines -g machines -m 700 /export/office
printf '[office]\\npath = /export/office\\nread only = no\\nvalid users = machines\\n' | sudo tee -a /etc/samba/smb.conf >/dev/null
sudo systemctl restart smbd""")
    nas.run(f"printf '{word}\\n{word}\\n' | sudo smbpasswd -s -a machines", quiet=True)
    iqn, nqn = "iqn.2024-01.com.example:machines", "nqn.2024-01.com.example:machines"
    nas.ok(f"""sudo targetcli /backstores/block create name=machines dev=/dev/disk/by-id/virtio-ISCSI
sudo targetcli /iscsi create {iqn}
sudo targetcli /iscsi/{iqn}/tpg1/luns create /backstores/block/machines
sudo targetcli /iscsi/{iqn}/tpg1 set attribute generate_node_acls=1 demo_mode_write_protect=0 authentication=0
sudo modprobe -a nvmet nvmet-tcp
sudo mkdir -p /sys/kernel/config/nvmet/subsystems/{nqn}/namespaces/1 /sys/kernel/config/nvmet/ports/1
cd /sys/kernel/config/nvmet
echo 1 | sudo tee subsystems/{nqn}/attr_allow_any_host
readlink -f /dev/disk/by-id/virtio-NVME | tr -d '\\n' | sudo tee subsystems/{nqn}/namespaces/1/device_path
echo 1 | sudo tee subsystems/{nqn}/namespaces/1/enable
echo tcp | sudo tee ports/1/addr_trtype; echo ipv4 | sudo tee ports/1/addr_adrfam; echo 10.87.0.3 | sudo tee ports/1/addr_traddr; echo 4420 | sudo tee ports/1/addr_trsvcid
sudo ln -s /sys/kernel/config/nvmet/subsystems/{nqn} ports/1/subsystems/""")
    prepare = "sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy open-iscsi linux-modules-extra-$(uname -r) >/tmp/apt2.log 2>&1 || { tail -20 /tmp/apt2.log; exit 1; }; sudo systemctl restart oxhive-shares"
    n.ok(prepare, timeout=900)

    g = Guest(n)
    n.do("POST", f"/vms/{g.id}/disks", {"size_gib": 4, "bus": "virtio"})
    g.power("start")
    g.up()
    g.ok("sudo mkfs.ext4 -q /dev/disk/by-id/virtio-disk1 && sudo mkdir -p /srv/shop && echo '/dev/disk/by-id/virtio-disk1 /srv/shop ext4 defaults,nofail 0 2' | sudo tee -a /etc/fstab && sudo mount /srv/shop && sudo dd if=/dev/urandom of=/srv/shop/photos.bin bs=1M count=%d status=none && cd /srv/shop && sudo sh -c 'sha256sum photos.bin > photos.sum' && " % of(200, 50) +
         "printf '#!/bin/bash\\ni=0; [ ! -s /srv/shop/orders.txt ] || i=$(tail -1 /srv/shop/orders.txt | cut -d\" \" -f2)\\nwhile :; do i=$((i+1)); echo \"order $i at $(date +%%T)\" >> /srv/shop/orders.txt; sync /srv/shop/orders.txt; sleep 1; done\\n' | sudo tee /usr/local/bin/orders >/dev/null && sudo chmod 755 /usr/local/bin/orders && "
         "printf '[Unit]\\nRequiresMountsFor=/srv/shop\\n[Service]\\nExecStart=/usr/local/bin/orders\\n[Install]\\nWantedBy=multi-user.target\\n' | sudo tee /etc/systemd/system/orders.service >/dev/null && sudo systemctl enable -q --now orders")

    def whole(port=None):
        g.ok("sync; tail -3 /srv/shop/orders.txt", port=port)
        out = g.run("cd /srv/shop && sha256sum -c photos.sum; cut -d' ' -f2 orders.txt | awk 'NR>1 && $1 != last+1 {bad++} {last=$1} END {print \"holes\", bad+0}'", port=port)[1]
        return check("photos.bin: OK" in out and "holes 0" in out, "the photographs are right and no order is missing", out[-100:])

    def add(name, kind, fields, blocks=False):
        b.open(n, "/storage")
        b.press("Add location")
        b.fill("Name", name)
        b.fill("Kind", kind)
        for k, v in fields:
            b.fill(k, v)
        b.picture(f"add-{name}")
        if blocks:
            b.press("Look")
            wait(lambda: "The drive has" in b.text(), 60)
            show("the page says of what is in it:", b.text()[-400:])
            b.picture(f"look-{name}")
            return
        b.press("Add")

    def ready(name):
        b.closed(180)
        return check(wait(lambda: (location(n, name) or {}).get("ready"), 60), name, "is ready", location(n, name))

    def use(name, cut=of(40, 15)):
        """A disk of a machine at work there: what a flush costs, a cut of its cable, and the restart of the node."""
        here = g.ok(FLUSH.format(at="/srv/shop/flush"))
        begun = time.time()
        n.do("POST", f"/vms/{g.id}/disks/1/move", {"location": name})
        show(f"moved while it runs, in {time.time() - begun:.0f} s")
        show("400 writes of 4 KiB, each confirmed. In the drive of the node:", here, ". In", name + ":", g.ok(FLUSH.format(at="/srv/shop/flush")))
        whole()
        say(f"{name}: the cable of the node is out for {cut} s")
        n.cable(False)
        time.sleep(cut)
        s, v = n.call("GET", "/storage", timeout=30)
        show("meanwhile the page answers", s, next((l.get("problem") for l in v if l["name"] == name), None) if s == 200 else v, g.status())
        b.open(n, "/storage")
        b.picture(f"cut-{name}")
        n.cable(True)
        begun = time.time()
        fresh = lambda: g.run("a=$(wc -l < /srv/shop/orders.txt); sleep 3; b=$(wc -l < /srv/shop/orders.txt); [ $b -gt $a ]", timeout=40, quiet=True)[0] == 0
        if wait(lambda: g.status() == "running" and fresh(), 90, 3):
            show(f"the machine went on by itself, {time.time() - begun:.0f} s after")
        else:
            show("the machine is", g.status(), n.get(f"/vms/{g.id}").get("problem"))
            b.open(n, f"/vm/{g.id}")
            b.picture(f"paused-{name}")
            n.do("POST", f"/vms/{g.id}/power/resume", good=None)
            if not wait(lambda: g.status() == "running" and fresh(), 40, 3):
                show("after Resume it is", g.status(), n.get(f"/vms/{g.id}").get("problem"))
                n.do("POST", f"/vms/{g.id}/power/stop", good=None)
                wait(lambda: g.status() == "stopped", 60)
                wait(lambda: n.do("POST", f"/vms/{g.id}/power/start", good=None).get("state") == "ok", 240, 10)
                g.up()
            show(f"it works again {time.time() - begun:.0f} s after the cable")
        whole()
        say(f"{name}: the node restarts")
        g.power("shutdown")
        n.restart()
        n.login()
        begun = time.time()
        check(wait(lambda: (location(n, name) or {}).get("ready"), 180), name, f"is connected again by itself, {time.time() - begun:.0f} s after the page answers")
        g.power("start")
        g.up()
        whole()

    def leave(name):
        n.do("DELETE", f"/shares/{name}", good=False)
        n.do("POST", f"/vms/{g.id}/disks/1/move", {"location": None})
        b.open(n, "/storage")
        b.press(f"Actions for {name}")
        b.press("Disconnect…")
        b.press("Disconnect")
        # Its cable was out, and with a drive of blocks that is not told from a server that lost its power. The page leaves that written until it is read.
        warned = f"{name} was disconnected, but its server went away and came back while it was connected"
        wait(lambda: name in ("blocks", "fast") and warned in b.text() or not b.js("return document.querySelectorAll('dialog[open]').length"), 120, 0.4)
        if name in ("blocks", "fast") and check(warned in b.text(), "the page says that its server went away meanwhile"):
            b.press("Cancel")
        b.closed(5)
        check(wait(lambda: not location(n, name), 60), name, "is no longer there")

    say("NFS")
    add("nas", "Network drive (NFS)", [("Server", "10.87.0.3"), ("Folder in the server", "/export/another"), (keeps, "Yes, it says sync")])
    time.sleep(8)
    show("with a folder that is not shared:", b.text()[-300:])
    b.fill("Folder in the server", "/export/machines")
    b.press("Add")
    ready("nas")
    b.picture("nfs")
    use("nas")
    leave("nas")

    say("SMB")
    add("office", "Network drive (SMB)", [("Server", "10.87.0.3"), ("Shared folder", "office"), ("User", "machines"), ("Password", "not-this-one"), (keeps, "I do not know")])
    time.sleep(8)
    show("with another password:", b.text()[-400:])
    b.fill("Password", word)
    b.press("Add")
    ready("office")
    use("office")
    leave("office")

    n2 = node("office", 2, memory=2560, cores=1)
    n2.ok(prepare, timeout=900)
    n2.login()
    for name, kind, target, body in (("blocks", "Drive of a server (iSCSI)", iqn, {"kind": "iscsi", "number": 0}), ("fast", "Drive of a server (NVMe over TCP)", nqn, {"kind": "nvme", "number": 1})):
        say(kind)
        body |= {"server": "10.87.0.3", "folder": target}
        add(name, kind, [("Server", "10.87.0.3"), ("Target", target)], blocks=True)
        b.fill("Prepare it. If there was something in it, it is lost", True)
        # Not asked of one that says that it confirms nothing before keeping it.
        asked = keeps in b.text()
        if asked:
            b.fill(keeps, "I do not know")
        b.press("Add")
        if asked:
            # Whoever does not know is offered at once what loses nothing. It has its own trial (safely.py): here it is read and left.
            b.sees(f"Write safely in {name}", 180)
            b.picture(f"safely-{name}")
            b.press("Cancel")
        ready(name)
        use(name, of(35, 15))
        say(f"{name}: another node looks at it while this one has it")
        s, seen = n2.call("POST", "/shares/examine", body)
        show(s, seen)
        check(s == 200 and seen["holds"].get("node"), "it says which node has it")
        n2.do("POST", "/shares", body | {"name": name, "take": True}, good=False)
        check(g.status() == "running" and whole(), "the machine of the first node did not notice")
        say(f"{name}: the power of the first node goes, and the other one takes the drive")
        n.power_cut()
        s, seen = n2.call("POST", "/shares/examine", body)
        show(s, seen)
        begun = time.time()
        n2.do("POST", "/shares", body | {"name": name, "take": True})
        check(wait(lambda: (location(n2, name) or {}).get("ready"), 60), f"it has it {time.time() - begun:.0f} s after asking")
        n2.do("DELETE", f"/shares/{name}")
        n.on()
        n.login()
        check(wait(lambda: (location(n, name) or {}).get("ready"), 900, 3), "the first node comes back and has it again", location(n, name))
        g.power("start")
        g.up()
        whole()
        leave(name)


# ---- 31: a database at work, in every way ----

# Who installs it does not wait for its files to be in the drive, and a backup with nobody inside to ask is like a cut of the power:
# in one made within the same half minute `start.conf` was empty, and PostgreSQL did not start by itself. Here it is one that was installed before.
PG = r"""sudo DEBIAN_FRONTEND=noninteractive apt-get update -q >/dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy postgresql >/dev/null 2>&1
sudo -u postgres createuser ana; sudo -u postgres createdb -O ana shop
psql -q shop -c 'create table orders(id serial primary key, at timestamptz default clock_timestamp(), what text)'
cat > ~/orders.sh <<'S'
#!/bin/bash
while :; do psql -q shop -c "insert into orders(what) select md5(random()::text) from generate_series(1,20)" || sleep 1; sleep 0.05; done
S
chmod +x ~/orders.sh
printf '[Unit]\nAfter=postgresql.service\n[Service]\nUser=ana\nExecStart=/home/ana/orders.sh\nRestart=always\n[Install]\nWantedBy=multi-user.target\n' | sudo tee /etc/systemd/system/orders.service >/dev/null
sync; sudo systemctl daemon-reload; sudo systemctl enable -q --now orders; sleep 5; psql -Atc 'select max(id) from orders' shop"""


def newest(g, port=None):
    v = g.run("psql -Atc 'select max(id) from orders' shop", port=port, quiet=True)[1].splitlines()
    return int(v[-1]) if v and v[-1].isdigit() else None


def judged(g, low, high, port=None, slack=40, id=None):
    """That PostgreSQL comes up by itself, that no confirmed row is missing and that its files are sound."""
    g.up(port, id=id)
    g.run("sudo systemctl stop orders", port=port, quiet=True)
    out = wait(lambda: (lambda r: r[1] if r[0] == 0 else None)(g.run("psql -Atc 'select count(*), max(id), count(distinct id) from orders' shop", port=port, quiet=True)), 180, 5)
    first = next((l for l in (out or "").splitlines() if re.fullmatch(r"\d+\|\d+\|\d+", l)), None)
    if not check(first, "PostgreSQL comes up by itself and answers"):
        # What it says of itself, and the files that came empty, as those that nobody had flushed when the backup was made.
        g.run("pg_lsclusters; systemctl status 'postgresql@*' --no-pager -n 20; sudo tail -n 20 /var/log/postgresql/*.log; sudo find /etc/postgresql /var/lib/postgresql -type f -size 0 -printf '%p %t\\n' | grep -v /base/ | head -30; ls -la /etc/postgresql/*/main", port=port)
        g.stuck(id)
        return
    rows, last, different = map(int, first.split("|"))
    check(rows and rows == different, "no order is twice")
    # Debian does not put it among the commands of everybody. It needs its extension in each database that it reads.
    code, said = g.run("sudo -u postgres $(ls /usr/lib/postgresql/*/bin/pg_amcheck) --all --heapallindexed --install-missing", port=port)
    check(code == 0, "pg_amcheck finds nothing wrong in its files", said[-300:])
    if rows != last:
        g.run("psql -Atc 'select before, id, at from (select id, at, lag(id, 1, 0) over (order by id) before from orders) t where id > before + 1' shop", port=port)
    check(low <= last <= high, f"its last order is {last}, of the moment of the backup (from {low} to {high})")
    # A serial number may skip some after a crash, never lose the ones that were confirmed.
    check(rows >= last - slack, f"{rows} orders of {last}")
    g.run("sudo systemctl start orders", port=port, quiet=True)


def part_database():
    n = node(memory=5120, cores=3)
    g = Guest(n, memory=1536)
    g.power("start")
    g.up()
    show("orders", g.ok(PG))
    low = newest(g)
    bk = g.backup()
    high = newest(g)
    show(f"the backup was made from order {low} to {high}", bk)
    b = Browser(W)

    def menu(what):
        b.open(n, "/backups")
        b.press(f"Actions for {bk['id']}")
        b.press(what)

    say("Start from the backup, as another machine")
    g.power("shutdown")
    menu("Start from the backup…")
    b.press("Another number, address or place")
    b.fill("Machine ID", 151)
    begun = time.time()
    b.press("Start")
    b.closed()
    if check(wait(lambda: n.call("GET", "/vms/151")[0] == 200 and g.status(151) == "running", 60, 0.3), f"it runs in {time.time() - begun:.1f} s"):
        judged(g, low, high, id=151)
        check(wait(lambda: not n.get("/vms/151").get("arriving"), 900, 2), f"all its disks arrived {time.time() - begun:.0f} s after pressing")
        judged(g, low, 10**9, slack=400, id=151)
        g.power("shutdown", 151)
        g.power("start", 151)
        judged(g, low, 10**9, slack=400, id=151)
        g.power("shutdown", 151)
        n.do("DELETE", "/vms/151")

    say("Restore, as another machine")
    menu("Restore…")
    b.press("Another number, address or place")
    b.fill("Machine ID", 152)
    begun = time.time()
    b.press("Restore")
    b.closed()
    if check(wait(lambda: n.call("GET", "/vms/152")[0] == 200 and not any(t["state"] == "running" for t in n.get("/tasks")), 900), f"it is there in {time.time() - begun:.0f} s"):
        g.power("start", 152)
        judged(g, low, high, id=152)
        g.power("shutdown", 152)
        n.do("DELETE", "/vms/152")

    for now in (False, True):
        say("Restore over the machine", "with Start it now" if now else "")
        g.power("start")
        g.up()
        g.ok("sudo systemctl stop orders; psql -q shop -c 'delete from orders'; psql -Atc 'select count(*) from orders' shop")
        g.power("shutdown")
        menu("Restore over the machine…")
        if now:
            b.fill("Start it now", True)
        begun = time.time()
        b.press("Restore")
        b.closed()
        wait(lambda: n.get(f"/vms/{g.id}").get("restored"), 900)
        show(f"{time.time() - begun:.1f} s")
        if not now:
            g.power("start")
        judged(g, low, high)
        wait(lambda: not n.get(f"/vms/{g.id}").get("arriving"), 900, 2)
        if now:
            b.open(n, f"/vm/{g.id}")
            b.press("Keep the restored one…")
            b.press("Keep it")
            b.closed()
            check(wait(lambda: not n.get(f"/vms/{g.id}").get("restored"), 60), "it is kept")
            judged(g, low, 10**9, slack=400)
        else:
            g.power("shutdown")
            b.open(n, f"/vm/{g.id}")
            b.press("Go back…")
            b.press("Go back")
            b.closed()
            wait(lambda: not n.get(f"/vms/{g.id}").get("restored"), 120)
            g.power("start")
            g.up()
            check(wait(lambda: newest(g) is not None or g.run("psql -Atc 'select count(*) from orders' shop", quiet=True)[0] == 0, 60), "back to the machine from before, with its database")
            g.power("shutdown")


# ---- 32: copies far away ----

def part_copies():
    shop, office = node(memory=4096, drives={"BACK": 12}), Node("office", 2, A.image, W, memory=2048, drives={"DATA": 30}).on()
    office.install(A.deb)
    office.login()
    check(shop.run("ping -c 2 -W 2 10.87.0.2")[0] == 0, "one node reaches the other")
    b = Browser(W)
    g = Guest(shop)
    g.power("start")
    g.up()
    g.ok("sudo dd if=/dev/urandom of=/srv/photos.bin bs=1M count=%d status=none; cd /srv; sudo sh -c 'sha256sum photos.bin > photos.sum'; sync" % of(200, 50))
    g.power("shutdown")
    bk = g.backup()

    def copies():
        return shop.get("/backups")["repositories"].get("copy")

    def copied(id=None):
        return next((x.get("copy") or {} for x in shop.get("/backups")["items"] if x["id"] == (id or bk["id"])), {}).get("state")

    def make():
        """The recovery key, as the page asks for it."""
        b.open(shop, "/backups")
        b.press("Create…", near="Second copy")
        b.press("Show the recovery key")
        b.sees("Type it from your copy")
        word = b.js("return document.querySelector('dialog[open] pre.secret').textContent")
        b.fill("Type it from your copy", word)
        b.press("Create")
        b.closed(180)
        return word

    def comes_back(where):
        """The machine, from the second copy and with its contents."""
        x = max((x for x in shop.get("/backups/copy")["items"] if x["vm"] == g.id), key=lambda x: x["created"])
        shop.do("POST", f"/backups/copy/{x['id']}/verify")
        b.open(shop, "/backups/copy")
        b.press(f"Actions for {x['id']}")
        b.press("Restore…")
        b.press("Another number, address or place")
        b.fill("Machine ID", 160)
        b.press("Restore")
        # It stays until the machine is made, and one line of here needs a minute only to bring it.
        b.closed(900)
        check(wait(lambda: shop.call("GET", "/vms/160")[0] == 200 and not any(t["state"] == "running" and "restore" in t["action"] for t in shop.get("/tasks")), 1800, 2), "it is restored from", where)
        g.power("start", 160)
        # A slow one may take more than one try to let in.
        code, said = g.run("cd /srv && sha256sum -c photos.sum", wait_for=120) if g.up(id=160) else (None, "")
        check(code == 0 and said.endswith("OK"), "from the copy in", where, "the machine starts and its data is whole", "" if code == 0 else f"(it ended with {code})")
        g.power("shutdown", 160)
        shop.do("DELETE", "/vms/160")

    def folder(kind, prepare, line):
        """The folder of the network that the system mounts, with the steps that the page gives."""
        say("Second copy on", kind)
        office.ok(prepare)
        at = f"/mnt/{kind.lower()}"
        shop.ok(f"sudo mkdir -p {at}\necho '{line.format(at=at)}' | sudo tee -a /etc/fstab\nsudo systemctl daemon-reload\nsudo mount {at}\nfindmnt {at}")
        # What another place left in the settings goes first.
        shop.edit("sudoedit /etc/oxhive/oxhive.toml", "sed -i 's/, \"--backup-copy-dir\", \"[^\"]*\", \"--backup-copy-key-file\", \"[^\"]*\"//' \"$1\"")
        b.open(shop, "/backups")
        if copies():
            blocks = [x.replace("/mnt/nfs", at).replace("mnt-nfs.mount", f"mnt-{kind.lower()}.mount") for x in folder.blocks]
        else:
            b.press("Set up…", near="Second copy")
            b.press("On another drive…")
            b.fill("Folder", f"{at}/copies")
            blocks = folder.blocks = b.blocks()
        follow(shop, blocks)
        v = copies()
        check(v and v["state"] == "new", "the page offers to create it", v)
        make()
        shop.do("POST", "/backups/copy")
        check(wait(lambda: copied() == "copied", 600), "the backup is copied to", kind)
        comes_back(kind)
        say(kind, "is cut in the middle of a copy")
        g.power("start")
        g.up()
        g.ok("sudo dd if=/dev/urandom of=/srv/more.bin bs=1M count=%d status=none; sync" % of(500, 200))
        g.power("shutdown")
        new = g.backup()
        wait(lambda: (copies() or {}).get("running") or copied(new["id"]) == "copied", 30, 0.2)
        shop.cable(False)
        out = of(90, 20)
        time.sleep(out)
        s, v = shop.call("GET", "/backups", timeout=60)
        show(f"with the cable out for {out} s:", s, v["repositories"]["copy"] if s == 200 else v, copied(new["id"]) if s == 200 else "")
        check(s == 200, "the page of backups answers with the network drive gone")
        check(shop.call("GET", "/vms", timeout=30)[0] == 200, "and the list of machines too")
        shop.cable(True)
        begun = time.time()
        wait(lambda: not (copies() or {}).get("running"), 300)
        shop.do("POST", "/backups/copy", good=None)
        check(wait(lambda: copied(new["id"]) == "copied", 600), f"it is copied {time.time() - begun:.0f} s after the cable is back")
        comes_back(f"{kind}, after the cut")
        shop.ok(f"sudo sed -i '\\#{at} #d' /etc/fstab")

    office.ok("sudo mkfs.ext4 -q /dev/disk/by-id/virtio-DATA && sudo mkdir -p /export && sudo mount /dev/disk/by-id/virtio-DATA /export\nsudo DEBIAN_FRONTEND=noninteractive apt-get install -qy nfs-kernel-server samba >/dev/null 2>&1", timeout=900)
    shop.ok("sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy nfs-common cifs-utils >/dev/null 2>&1", timeout=900)
    uid = shop.ok("id -u oxhive", quiet=True)
    folder("NFS", f"sudo install -d -o {uid} -g {uid} -m 755 /export/nfs\necho '/export/nfs 10.87.0.0/24(rw,sync,no_subtree_check,no_root_squash)' | sudo tee -a /etc/exports\nsudo exportfs -ra", "10.87.0.2:/export/nfs  {at}  nfs4  nofail,_netdev,soft,timeo=100,retrans=2  0  0")
    word = "only-for-this-trial"
    shop.write("/etc/oxhive/smb.credentials", f"username=copies\npassword={word}")
    shop.ok("sudo chmod 600 /etc/oxhive/smb.credentials", quiet=True)
    folder("SMB", f"sudo useradd -M -s /usr/sbin/nologin copies\nsudo install -d -o copies -g copies /export/smb\nprintf '{word}\\n{word}\\n' | sudo smbpasswd -s -a copies\nprintf '[copies]\\npath = /export/smb\\nread only = no\\nvalid users = copies\\n' | sudo tee -a /etc/samba/smb.conf >/dev/null\nsudo systemctl restart smbd",
           "//10.87.0.2/copies  {at}  cifs  credentials=/etc/oxhive/smb.credentials,uid=oxhive,gid=oxhive,file_mode=0600,dir_mode=0700,vers=3.1.1,seal,nofail,_netdev  0  0")
    shop.edit("sudoedit /etc/oxhive/oxhive.toml", "sed -i 's/, \"--backup-copy-dir\", \"[^\"]*\", \"--backup-copy-key-file\", \"[^\"]*\"//' \"$1\"")
    shop.ok("sudo systemctl restart oxhive")
    shop.login()

    def far(what, fields):
        b.open(shop, "/backups")
        if copies():
            b.press("Change…", near="Second copy")
        else:
            b.press("Set up…", near="Second copy")
            b.press("Far away…")
        for k, v in fields:
            b.fill(k, v)
        b.press("Try it and use it")
        b.closed(120)
        time.sleep(2)
        show("the page says", b.text()[:1200])
        b.picture(what)
        show(copies())

    say("Second copy in an S3 server of ours, with a certificate of its own")
    office.ok("""cd /tmp && curl -fsSL -o weed.tgz https://github.com/seaweedfs/seaweedfs/releases/latest/download/linux_amd64.tar.gz && tar xf weed.tgz weed && sudo install weed /usr/local/bin/ && weed version
sudo mkdir -p /export/s3 /etc/weed
sudo openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 30 -subj /CN=office -addext 'subjectAltName=IP:10.87.0.2' -addext basicConstraints=critical,CA:FALSE -keyout /etc/weed/s3.key -out /etc/weed/s3.crt 2>/dev/null
sudo chmod 644 /etc/weed/*""", timeout=600)
    key, secret = "TRIALKEY", "only-for-this-trial-secret"
    office.write("/etc/weed/s3.json", '{"identities": [{"name": "shop", "credentials": [{"accessKey": "%s", "secretKey": "%s"}], "actions": ["Admin", "Read", "Write", "List", "Tagging"]}]}' % (key, secret))
    # 8080, where it would keep its data, is of the page of Oxhive.
    office.ok("""sudo systemd-run -q --unit weed /usr/local/bin/weed server -dir=/export/s3 -ip=10.87.0.2 -ip.bind=0.0.0.0 -volume.port=8380 -volume.max=20 -s3 -s3.port.iceberg=0 -s3.port.lance=0 -s3.port=8333 -s3.config=/etc/weed/s3.json -s3.cert.file=/etc/weed/s3.crt -s3.key.file=/etc/weed/s3.key
sleep 15; systemctl is-active weed || sudo journalctl -u weed --no-pager | tail -25; echo 's3.bucket.create -name copies' | weed shell -master=127.0.0.1:9333 2>&1 | tail -2""")
    cert = office.ok("cat /etc/weed/s3.crt", quiet=True)
    b.open(shop, "/backups")
    b.press("Set up…", near="Second copy")
    b.press("Far away…")
    b.fill("Where", "S3-compatible storage")
    for k, v in (("Address", "https://10.87.0.2:8333"), ("Bucket", "copies"), ("Folder in the bucket", "shop"), ("Key", key), ("Secret", secret)):
        b.fill(k, v)
    b.press("Certificate of its own")
    b.js("const t = [...document.querySelectorAll('dialog[open] textarea')].find((t) => t.name === 'ca'); t.value = arguments[0];", cert)
    b.press("Try it and use it")
    # It goes on by itself to the recovery key.
    b.sees("Show the recovery key", 120)
    show("the page says", b.text()[:900])
    b.press("Show the recovery key")
    b.sees("Type it from your copy")
    word = b.js("return document.querySelector('dialog[open] pre.secret').textContent")
    b.fill("Type it from your copy", word)
    b.press("Create")
    b.closed(180)
    b.open(shop, "/backups")
    b.picture("s3")
    show(copies())
    shop.do("POST", "/backups/copy", good=None)
    check(wait(lambda: copied() == "copied", 900), "the backup is copied to S3")
    comes_back("S3")
    shop.do("DELETE", "/backups/copy/place")

    say("Second copy in another Oxhive server, with a slow line that is cut")
    b.open(office, "/backups")
    b.press("Add…", near="From other servers")
    b.fill("Name of that server", "shop-site")
    b.fill("Name or address by which it finds this node", "10.87.0.2")
    b.fill("It can take at most", 20)
    b.press("Make the code")
    b.sees("Paste this in the other server")
    code = b.js("return document.querySelector('dialog[open] pre.secret').textContent")
    b.press("Done")
    b.open(shop, "/backups")
    b.press("Set up…", near="Second copy")
    b.press("Far away…")
    b.fill("Where", "Another Oxhive server")
    b.js("document.querySelector('dialog[open] textarea[name=code]').value = arguments[0]", code)
    # 20 Mbit/s and 60 ms each way, as a line of a small office. Before it is in use: the first copy starts by itself.
    for x in (shop, office):
        x.ok("sudo modprobe sch_netem sch_tbf 2>/dev/null; sudo tc qdisc add dev lan root handle 1: netem delay 60ms rate 20mbit limit 5000 && sudo tc qdisc show dev lan")
    b.press("Try it and use it")
    b.sees("Show the recovery key", 120)
    b.press("Show the recovery key")
    b.sees("Type it from your copy")
    word = b.js("return document.querySelector('dialog[open] pre.secret').textContent")
    b.fill("Type it from your copy", word)
    b.press("Create")
    b.closed(180)
    b.open(shop, "/backups")
    b.sees("This key can only add", whole=True)
    b.picture("another-server")
    received = lambda: int(office.ok("sudo du -sm /var/lib/oxhive/received | cut -f1", quiet=True))
    shop.do("POST", "/backups/copy", good=None) if not copies().get("running") else None
    begun, at0 = time.time(), received()
    time.sleep(of(120, 30))
    show(f"in {time.time() - begun:.0f} s, {received() - at0} MiB arrived", copies().get("running"))
    for out in (8, of(240, 40)):
        had = received()
        check(copies().get("running"), "the line is cut in the middle of a copy")
        shop.cable(False)
        time.sleep(out)
        show(f"{out} s without line", copies().get("running"), copies().get("message"), copied())
        shop.cable(True)
        begun = time.time()
        more = wait(lambda: received() > had + 3, 900, 3)
        check(more, f"after {out} s without line it goes on, {time.time() - begun:.0f} s after it is back, from where it was: {had} MiB were there, and now {received()}")
    say("The receiving server loses its power in the middle")
    had = received()
    office.power_cut()
    time.sleep(20)
    office.on()
    office.ok("sudo tc qdisc add dev lan root handle 1: netem delay 60ms rate 200mbit limit 5000", quiet=True)
    shop.ok("sudo tc qdisc del dev lan root", quiet=True)
    if not wait(lambda: copies().get("running") or copied() == "copied", 60):
        shop.do("POST", "/backups/copy", good=None)
    check(wait(lambda: copied() == "copied" and not copies().get("running"), 1800, 3), f"it ends after the power cut; {had} MiB were there and now {received()}")
    show(copies())
    comes_back("another server, after two cuts of the line and one of the power")
    b.open(office, "/backups")
    b.press("Keys…")
    b.sees("It can only add")
    b.press("Close")


# ---- 33: another site ----

def part_sites():
    shop, office = node(memory=4096, cores=2), Node("office", 2, A.image, W, memory=4096, cores=2).on()
    office.install(A.deb)
    office.login()
    g = Guest(shop, memory=1536)
    g.power("start")
    g.up()
    show("orders", g.ok(PG))
    identity = shop.get(f"/vms/{g.id}")["identity"]
    there = Guest.__new__(Guest)
    there.n, there.port, there.name, there.id = office, g.port, g.name, None
    office.write("/home/ana/key", open(office.key).read(), sudo=False)
    office.ok("chmod 600 ~/key", quiet=True)
    say("The copies of the shop go to the office")
    s, r = office.call("POST", "/backups/received", {"name": "shop-site", "address": "10.87.0.2", "port": 8190, "most_gib": 30, "deletes": False})
    code = json.loads(base64.b64decode(r["code"].split(":", 1)[1]))
    place = {**code, "limit": None, "opens": None, "keep": None}
    wait(lambda: shop.call("PUT", "/backups/copy/place", place)[0] == 200, 60, 3)
    s, k = shop.call("POST", "/backups/key/copy", {"again": False})
    shop.do("PUT", "/backups/key/copy", {"recovery": k["recovery"], "again": False})
    shop.do("PUT", f"/vms/{g.id}/replica", {"max_lag_minutes": 2, "hands_over": True})
    rep = lambda: shop.get("/backups")["replicas"].get(str(g.id)) or {}
    check(wait(lambda: rep().get("last"), 900, 2), "the first whole copy is there", rep())
    say("The line of 20 Mbit/s with 60 ms each way")
    for x in (shop, office):
        x.ok("sudo tc qdisc add dev lan root handle 1: netem delay 60ms rate 20mbit limit 5000")

    def lags(seconds):
        out, end = [], time.time() + seconds
        while time.time() < end:
            time.sleep(10)
            out.append(rep().get("lag"))
        return out

    seen = lags(of(300, 40))
    show("how far behind it was, every 10 s:", seen, rep())
    check(max(x or 0 for x in seen) <= 120, f"never more than 2 minutes behind; the most, {max(x or 0 for x in seen)} s")
    # More than the 2 minutes of its rule, or it is not late.
    out = of(300, 180)
    say(f"The line is cut for {out} s")
    shop.cable(False)
    time.sleep(out)
    show(rep())
    check(rep().get("late"), "it says that the copy is late")
    check(g.status() == "running", "the machine goes on")
    shop.cable(True)
    begun = time.time()
    check(wait(lambda: (rep().get("lag") or 999) <= 120, 600, 3), f"up to date {time.time() - begun:.0f} s after the line is back")
    say("The plan, in the office")
    b = Browser(W)
    b.open(office, "/backups/sites")
    b.press("Open…")
    b.fill("Recovery key or passphrase", k["recovery"])
    b.js("document.querySelector('dialog[open] form button.primary').click()")
    b.closed()
    b.picture("site")
    check(office.call("PUT", "/plans/the-shop", {"site": "shop-site", "networks": {}, "steps": [{"machines": [identity], "wait_seconds": 5, "wait_guest": False}]})[0] == 204, "the plan is written")
    runs = lambda: office.get("/sites")

    def carry(way, **more):
        n0 = len(runs()["runs"])
        s, v = office.call("POST", "/plans/the-shop/run", {"way": way, **more})
        show(way, s, v)
        wait(lambda: len(runs()["runs"]) > n0 and not runs().get("running"), 1200, 2)
        r = runs()["runs"][0]
        check(r["ok"], way, r)
        return r

    carry("rehearse")
    check(g.status() == "running" and newest(g), "the machine of the shop did not notice the rehearsal")
    say("Move here")
    b.open(office, "/backups/sites")
    b.picture("plan")
    last = newest(g)
    begun = time.time()
    carry("move")
    check(shop.get(f"/vms/{g.id}")["status"] == "stopped", "it is off in the shop")
    there.id = next(v["id"] for v in office.get("/vms") if v["settings"]["name"] == g.name)
    now = wait(lambda: newest(there), 420, 2)
    check(now and now >= last, f"nothing was lost: order {last} before, {now} in the office, {time.time() - begun:.0f} s after asking for it")
    judged(there, last, 10**9, slack=400)
    say("The shop cannot start it meanwhile")
    shop.do("POST", f"/vms/{g.id}/power/start", good=False)
    say("Give it back, without what it did in the office")
    office.do("POST", f"/vms/{there.id}/power/stop")
    office.do("DELETE", f"/vms/{there.id}")
    office.do("POST", f"/sites/shop-site/machines/{identity}/give-back")
    check(wait(lambda: g.status() == "running", 300, 3), "it starts by itself in the shop, as it was running when it was taken")
    g.up()
    check(newest(g), "it works again in the shop, order", newest(g))
    wait(lambda: rep().get("last") and (rep().get("lag") or 999) < 60, 600, 3)
    say("The shop loses its power, and the office takes over")
    last = newest(g)
    behind = rep().get("lag")
    shop.power_cut()
    s, v = office.call("POST", "/plans/the-shop/run", {"way": "take", "other_is_off": False})
    wait(lambda: not runs().get("running"), 300, 2)
    show("without saying that it is off:", s, v, runs()["runs"][0])
    carry("take", other_is_off=True)
    there.id = next(v["id"] for v in office.get("/vms") if v["settings"]["name"] == g.name)
    now = wait(lambda: newest(there), 420, 2)
    show(f"last order in the shop {last}, first one in the office {now}, and the copy was {behind} s behind when it was cut")
    judged(there, 1, 10**9, slack=400)
    say("The shop comes back: its machine must not start")
    shop.on()
    shop.login()
    shop.do("POST", f"/vms/{g.id}/power/start", good=False)
    check(shop.get(f"/vms/{g.id}")["status"] == "stopped", "there are not two")

    say("Home, with what was done in the office. The line is no longer slow: another whole copy would only take longer")
    for x in (shop, office):
        x.run("sudo tc qdisc del dev lan root", quiet=True)
    s, r = shop.call("POST", "/backups/received", {"name": "office-site", "address": "10.87.0.1", "port": 8190, "most_gib": 30, "deletes": False})
    code = json.loads(base64.b64decode(r["code"].split(":", 1)[1]))
    wait(lambda: office.call("PUT", "/backups/copy/place", {**code, "limit": None, "opens": None, "keep": None})[0] == 200, 60, 3)
    s, back = office.call("POST", "/backups/key/copy", {"again": False})
    office.do("PUT", "/backups/key/copy", {"recovery": back["recovery"], "again": False})
    office.do("PUT", f"/vms/{there.id}/replica", {"max_lag_minutes": 2, "hands_over": True})
    sent = lambda: office.get("/backups")["replicas"].get(str(there.id)) or {}
    check(wait(lambda: sent().get("last"), 900, 2), "the first whole copy is in the shop", sent())
    b.open(shop, "/backups/sites")
    b.press("Open…")
    b.fill("Recovery key or passphrase", back["recovery"])
    b.js("document.querySelector('dialog[open] form button.primary').click()")
    b.closed()
    other = office.get(f"/vms/{there.id}")["identity"]
    check(shop.call("PUT", "/plans/home", {"site": "office-site", "networks": {}, "steps": [{"machines": [other], "wait_seconds": 5, "wait_guest": False}]})[0] == 204, "the plan to go home is written")
    last, had = newest(there), {v["id"] for v in shop.get("/vms")}
    b.open(shop, "/backups/sites")
    b.press("Move here…")
    b.press("Move them here")
    wait(lambda: shop.get("/sites")["runs"] and not shop.get("/sites").get("running"), 1200, 2)
    show(shop.get("/sites")["runs"][:1])
    home = Guest.__new__(Guest)
    home.n, home.port, home.name = shop, g.port, g.name
    came = [v for v in shop.get("/vms") if v["id"] not in had]
    if not check(len(came) == 1, "it is in the shop, beside the old one:", [(v["id"], v["settings"]["name"], v["status"]) for v in came]):
        return
    home.id = came[0]["id"]
    now = wait(lambda: newest(home), 420, 2)
    check(now and now >= last, f"nothing was lost on the way home: order {last}, and then {now}")
    judged(home, last, 10**9, slack=400)
    say("As it was before the fire")
    n0 = (sent().get("last") or {}).get("backup")
    time.sleep(of(200, 130))
    check(sent().get("there") and (sent().get("last") or {}).get("backup") == n0, "the office sends nothing more of it", sent())
    b.open(office, f"/vm/{there.id}")
    b.picture("went-home")
    office.do("DELETE", f"/vms/{there.id}")
    b.open(shop, "/backups/sites")
    b.press("Actions for the plan home")
    b.press("Delete…")
    b.press("Delete")
    b.closed()
    b.open(shop, f"/vm/{home.id}")
    b.picture("came-home")
    b.press("Copy it…")
    b.fill("At most behind", 2)
    b.press("Save")
    b.closed()
    mine = lambda: shop.get("/backups")["replicas"].get(str(home.id)) or {}
    check(wait(lambda: mine().get("last"), 900, 2), "the shop copies it to the office again", mine())
    b.open(office, "/backups/sites")
    b.press("Actions for the plan the-shop")
    b.press("Delete…")
    b.press("Delete")
    b.closed()
    check(office.call("PUT", "/plans/the-shop", {"site": "shop-site", "networks": {}, "steps": [{"machines": [shop.get(f"/vms/{home.id}")["identity"]], "wait_seconds": 5, "wait_guest": False}]})[0] == 204, "the new plan is written")
    carry("rehearse")
    check(home.status() == "running", "and the machine of the shop did not notice the rehearsal")


# ---- 34: an attack, with a harmless program ----

CRYPT = r'''
import os, sys
# A trial of the guide: it encrypts the files of the folder that it is given, in a machine made for it. The key is thrown away.
root, ending, share = sys.argv[1], sys.argv[2], float(sys.argv[3])
names = sorted(os.path.join(d, f) for d, _, fs in os.walk(root) for f in fs if not f.endswith(ending or "\0") and not f.startswith("HOW_"))
n = done = 0
for p in names[: int(len(names) * share) or 1]:
    with open(p, "r+b") as f:
        size = os.fstat(f.fileno()).st_size
        for at in range(0, size, 1 << 20):
            f.seek(at); b = f.read(1 << 20); f.seek(at)
            f.write((int.from_bytes(b, "big") ^ int.from_bytes(os.urandom(len(b)), "big")).to_bytes(len(b), "big"))
        f.flush(); os.fsync(f.fileno())
    if ending: os.rename(p, p + ending)
    n += 1; done += size
if ending:
    for d, _, _ in os.walk(root): open(os.path.join(d, "HOW_TO_DECRYPT.txt"), "w").write("This is an exercise of the guide. Nobody asks for anything.\n")
os.sync(); print(n, "files,", done >> 20, "MiB")
'''
PAPERS = r'''
import os, random, zipfile
random.seed(7); W = "lamp table order invoice price euro client street paid sent blue green wood glass office letter".split()
root = "/srv/papers"
for y in range(2016, 2026):
    os.makedirs(f"{root}/{y}", exist_ok=True)
    for i in range(120):
        t = "\n".join(" ".join(random.choices(W, k=12)) + f" {random.randint(1, 99999)}" for _ in range(9000)).encode()
        kind = i % 4
        p = f"{root}/{y}/paper-{i:03}"
        if kind == 0: open(p + ".pdf", "wb").write(b"%PDF-1.4\n" + t + b"\n%%EOF")
        elif kind == 1: open(p + ".rtf", "wb").write(b"{\\rtf1 " + t + b"}")
        elif kind == 2: open(p + ".txt", "wb").write(t)
        else:
            with zipfile.ZipFile(p + ".docx", "w", zipfile.ZIP_STORED) as z: z.writestr("word/document.xml", b"<?xml version='1.0'?><w>" + t + b"</w>")
os.sync()
'''


def part_clean():
    n = node(memory=4096, cores=3)
    b = Browser(W)
    g = Guest(n, disk=8)
    g.power("start")
    g.up()
    g.ok("sudo mkfs.ext4 -q /dev/disk/by-id/virtio-disk1 && sudo mkdir -p /srv/papers && echo '/dev/disk/by-id/virtio-disk1 /srv/papers ext4 defaults,nofail 0 2' | sudo tee -a /etc/fstab >/dev/null && sudo mount /srv/papers")
    g.ok(f"cat > /tmp/papers.py <<'PY'\n{PAPERS}\nPY\ncat > /var/tmp/crypt.py <<'PY'\n{CRYPT}\nPY\nsudo python3 /tmp/papers.py; df -h /srv/papers | tail -1; find /srv/papers -type f | wc -l; cd /srv/papers && sudo sh -c 'find . -type f -name \"paper*\" | sort | xargs sha256sum > /var/tmp/papers.sum'; sync")
    n.do("PUT", "/backups/policy", {"every_hours": 1, "keep": 2, "protect_days": None})
    clean = g.backup()

    def looks():
        n.do("POST", f"/vms/{g.id}/looks")
        v = n.get(f"/vms/{g.id}/looks")
        i = v["items"][0]
        show(i["look"]["signs"], i["look"]["reasons"], i["look"]["changes"])
        return v

    check(looks()["items"][0]["look"]["signs"] == "none", "the machine as it is has no signs")

    def again():
        g.power("shutdown")
        n.do("POST", f"/backups/{clean['id']}/put-back", {"disks": [1], "start": False})
        n.do("POST", f"/vms/{g.id}/restored/keep")
        g.power("start")
        g.up()
        check(g.run("cd /srv/papers && sha256sum --quiet -c /var/tmp/papers.sum && echo all whole")[1].endswith("all whole"), "the files are as before the attack")

    for title, args, want in (("the whole folder, with another ending and notes", ".locked 1", ("strong",)), ("the whole folder in its place, with the same names", "'' 1", ("strong",)), ("a tenth of the files, with the same names", "'' 0.1", ("some", "strong")), ("two files in a hundred", "'' 0.02", ("none", "some", "strong")))[::of(1, 2)]:
        say("It encrypts", title)
        g.ok(f"sudo python3 /var/tmp/crypt.py /srv/papers {args}")
        bad = g.backup()
        v = looks()
        got = v["items"][0]["look"]["signs"]
        check(got in want, title, "->", got)
        if args == ".locked 1":
            check(v["since"] and v["since"]["id"] == bad["id"] and v["before"]["id"] == clean["id"], "it says where the signs begin, and which is the last one before")
            b.open(n, "/backups")
            b.press(f"Actions for {bad['id']}")
            b.press("Signs of an attack")
            b.sees("The signs begin here.", whole=True)
            b.sees("The last one before the signs.", whole=True)
            b.picture("signs")
            say("Without network, from the page")
            b.press("Start without network…", near="The last one before the signs.")
            b.picture("isolated")
            b.js("document.querySelector('dialog[open] form button.primary')?.click()")
            iso = wait(lambda: next((x for x in n.get("/vms") if x["id"] != g.id), None), 90)
            if check(iso, "a machine without network starts", iso and (iso["id"], iso["status"])):
                n.ok(f"pid=$(pgrep -f 'qemu.*{iso['id']}' | head -1); sudo cat /proc/$pid/cmdline | tr '\\0' ' ' | grep -o 'virtio-net[^ ]*\\|-nic [^ ]*\\|-netdev [^ ]*' || echo 'no network card'")
                n.do("POST", f"/vms/{iso['id']}/power/stop", good=None)
                n.do("DELETE", f"/vms/{iso['id']}", good=None)
        again()

    say("The rule does not delete the good ones while nobody decides")
    g.ok("sudo python3 /var/tmp/crypt.py /srv/papers .locked 1")
    # The clock of the node goes on by hours: automatic backups do not have to be waited for.
    n.ok("sudo timedatectl set-ntp false; systemctl stop systemd-timesyncd chrony 2>/dev/null; true", quiet=True)
    mine = lambda: [x for x in n.get("/backups")["items"] if x["vm"] == g.id]
    for i in range(5):
        had = len([x for x in mine() if x["automatic"]])
        n.ok("sudo date -s '+62 min' >/dev/null; date", quiet=True)
        wait(lambda: len([x for x in mine() if x["automatic"]]) > had, 240, 3)
    v = n.get("/backups")
    show("held", v.get("held"), [(x["id"], x["automatic"]) for x in mine()])
    check(str(g.id) in (v.get("held") or {}), "the rule is stopped for that machine")
    check(len([x for x in mine() if x["automatic"]]) >= 5, f"the rule keeps 2, and there are {len([x for x in mine() if x['automatic']])} automatic ones")
    b.open(n, f"/backups/signs/{g.id}")
    b.picture("held")
    b.press("It is not an attack…")
    b.press("Delete by the rule again")
    b.closed()
    check(wait(lambda: str(g.id) not in (n.get("/backups").get("held") or {}), 60), "after deciding, it is no longer held")
    had = {x["id"] for x in mine()}
    n.ok("sudo date -s '+62 min' >/dev/null", quiet=True)
    wait(lambda: len([x for x in mine() if x["automatic"]]) <= 3, 240, 3)
    show([(x["id"], x["automatic"]) for x in mine()])


run_parts([(p, globals()[f"part_{p}"]) for p in A.parts], W)
