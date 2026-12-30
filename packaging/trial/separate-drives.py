#!/usr/bin/env python3
"""The drives of machines between separate servers, each with its own kernel, drives and network, whose power is cut (servers.py).

    sudo packaging/trial/separate-drives.py --throwaway --deb oxhive.deb --image system.img --kernel vmlinuz [--turns N] [--rehearse] PART...

    falls:KIND:BELOW   the server of the drives loses its power while a machine writes, several times
    leaves:KIND:BELOW  it loses it while a node disconnects the drive
    two:KIND           two nodes with the same drive of blocks: the first one loses its power, and comes back
    node:POOL          the node loses its power, and is started again, with its machine in a pool of LVM or ZFS
    starts:KIND        the node and the server of its drives are started again, in one order and in the other
    lies:KIND          the server of the drives has one that lies: something has to be missing, or these trials see no faults
    page:KIND          one is added in the page, and its server goes away and comes back. It also needs Node 22 and Chrome (drive-page.mjs)
    nfs3               NFS 3 with its lock service: a node that dies, and a server that starts again

KIND is nfs, async (NFS that confirms before it keeps), smb, iscsi or nvme. BELOW is what the server has under it: plain, lvm or zfs.
With iscsi it can also be `through`, which confirms nothing before its drive kept it, and with iscsi or nvme `kept`, whose drive loses
nothing in a cut, as one with a battery.
POOL is lvm or zfs, over two drives.

The drives lose what was not flushed when the power goes (forgetful.py): half of it, chosen by chance. The machine writes one
number after another in its disk, flushes each one, and only then writes down in another disk, that is in the node, up to where they
were confirmed. When it starts it looks for all of them. What it needs is what servers.py does, and also gcc, grub-pc-bin
and a kernel of Linux with virtio built in."""
import argparse, os, re, shlex, shutil, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
from servers import REHEARSE, Disk, Failed, Servers, host, pace, say, until

PASSWORD, CHAP = 'a, very=odd "pass" word', "separate-secret-1"
TARGET, NQN = "iqn.2024-01.com.example:trial", "nqn.2024-01.com.example:trial"
ONE, TWO = "/dev/disk/by-id/virtio-d1", "/dev/disk/by-id/virtio-d2"
failed, broke = [], []

# The whole system of the machine. The blocks are far from each other, so that each one is a different piece of the disk.
GUEST = r"""
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <unistd.h>
#define MANY 30000
#define AT(i) ((off_t)((i) % MANY * 17 + 17) * 4096)
static char *b;
static int put(int fd, off_t at) { return pwrite(fd, b, 4096, at) == 4096 && !fsync(fd); }
int main(void) {
    int disk, book;
    long kept = 0, missing = 0, i;
    char which[200] = "";
    mount("none", "/dev", "devtmpfs", 0, 0);
    while ((disk = open("/dev/vda", O_RDWR | O_DIRECT)) < 0) usleep(100000);
    while ((book = open("/dev/vdb", O_RDWR | O_DIRECT)) < 0) usleep(100000);
    b = aligned_alloc(4096, 4096);
    if (pread(book, b, 4096, 0) == 4096) sscanf(b, "kept=%ld", &kept);
    for (i = kept > MANY ? kept - MANY + 1 : 1; i <= kept; i++) {
        memset(b, 0, 4096);
        /* The next one may have been written over the oldest, and not confirmed. */
        if (pread(disk, b, 4096, AT(i)) != 4096 || atol(b) < i || atol(b) != atol(b + 2048))
            if (missing++ < 5) sprintf(which + strlen(which), " %ld(%ld)", i, atol(b));
    }
    memset(b, 0, 4096);
    sprintf(b, "looked=%ld missing=%ld which=%s;", kept, missing, which);
    put(book, 4096);
    for (i = kept + 1;; i++) {
        for (;;) {
            memset(b, 0, 4096);
            sprintf(b, "%ld", i), sprintf(b + 2048, "%ld", i);
            if (put(disk, AT(i))) break;
            sprintf(b, "error=%ld;", i);
            put(book, 8192);
            sleep(1);
        }
        memset(b, 0, 4096);
        sprintf(b, "kept=%ld;", i);
        put(book, 0);
        usleep(2000);
    }
}
"""


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    if not good:
        failed.append(what)
    return good


def broken(*what):
    """The trial proves nothing, which says nothing of Oxhive. A rehearsal is not there to prove anything."""
    say("short" if REHEARSE else "BROKE", *what)
    if not REHEARSE:
        broke.append(what)


def within(f, limit, every=1):
    """What it gives, as soon as it is something, or nothing if it never is, and in how long."""
    t = time.time()
    try:
        return until("that", f, limit, every), time.time() - t
    except Failed:
        return None, time.time() - t


def numbers_iso(work):
    """It starts from a disc, as any system that is going to be installed."""
    root, disc = f"{work}/root", f"{work}/disc"
    os.makedirs(f"{root}/dev")
    os.makedirs(f"{disc}/boot/grub")
    with open(f"{work}/numbers.c", "w") as f:
        f.write(GUEST)
    host("gcc", "-O1", "-static", "-o", f"{root}/init", f"{work}/numbers.c")
    host("sh", "-c", f"cd {root} && find . | cpio -o -H newc --quiet > {disc}/boot/initrd")
    shutil.copy(A.kernel, f"{disc}/boot/vmlinuz")
    with open(f"{disc}/boot/grub/grub.cfg", "w") as f:
        f.write("set timeout=0\nmenuentry numbers {\n linux /boot/vmlinuz quiet panic=1\n initrd /boot/initrd\n}\n")
    host("grub-mkimage", "-O", "i386-pc-eltorito", "-o", f"{disc}/boot/start.img", "-p", "/boot/grub", "biosdisk", "iso9660", "linux", "normal", "configfile")
    host("genisoimage", "-quiet", "-R", "-o", f"{work}/numbers.iso", "-b", "boot/start.img", "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", disc)
    return f"{work}/numbers.iso"


# ---- What a person does in the page of a node ----

def done(node, method, path, body=None, limit=600):
    """What the page says when it does not go well, or nothing."""
    try:
        s, v = node.task(method, path, body, limit)
    except Failed:
        return f"it does not end in {limit} s"
    if s == 202:
        return "" if v["state"] == "ok" else v.get("message") or "it fails without saying why"
    if 200 <= s < 300:
        return ""
    return v.get("message") or str(v) if isinstance(v, dict) else f"{s} {v}"


def machine(node, id=100):
    v = node.api("GET", f"/vms/{id}")[1]
    return v if isinstance(v, dict) and "status" in v else {"status": "unknown", "problem": v}


def place(node, name="nas"):
    v = node.api("GET", "/storage")[1]
    return next((l for l in v if l["name"] == name), {}) if isinstance(v, list) else {}


def make(node, location, autostart=False):
    node.put(A.iso, "/var/lib/oxhive/iso/numbers.iso")
    node.sh("chown oxhive: /var/lib/oxhive/iso/numbers.iso")
    settings = {"name": "numbers", "cores": 1, "memory_mib": 256, "networks": [], "iso": "numbers.iso", **({"autostart": {}} if autostart else {})}
    for path, body in (("/vms", {"id": 100, "settings": settings, "disks": [{"size_gib": 3, "location": location}, {"size_gib": 1}]}), ("/vms/100/power/start", None)):
        if r := done(node, "POST", path, body):
            raise Failed(f"a machine in {location}: {r}")


def numbers(node):
    """Up to where they were confirmed to it, and what it found when it started."""
    out = node.sh("qemu-img dd -U -f qcow2 -O raw bs=4096 count=3 if=/var/lib/oxhive/vms/100/disk-1.qcow2 of=/tmp/seen && tr -d '\\0' </tmp/seen; rm -f /tmp/seen")
    get = lambda k: int(m[1]) if (m := re.search(rf"{k}=(\d+)", out)) else -1
    return {"kept": get("kept"), "looked": get("looked"), "missing": get("missing"), "which": (re.search(r"which=([^;]*)", out) or ["", ""])[1].strip(), "error": get("error")}


def goes_on(node, limit=60):
    before = numbers(node)["kept"]
    return within(lambda: numbers(node)["kept"] > before + 3, limit)[0]


def kill(node):
    """By force, as from the page. If it is not switched off, what comes after would look at another thing."""
    if machine(node)["status"] == "stopped":
        return
    r = done(node, "POST", "/vms/100/power/stop")
    if not within(lambda: machine(node)["status"] == "stopped", 60)[0]:
        raise Failed(f"the machine cannot be ended by force: {r or machine(node)}")


def look(node):
    """Ends it by force and starts it, and it looks for all that was confirmed to it: what is wrong, and the numbers."""
    kill(node)
    kept = numbers(node)["kept"]
    if r := done(node, "POST", "/vms/100/power/start"):
        return f"it does not start: {r}", {}
    # It has looked at all of them once it writes a new one.
    within(lambda: numbers(node)["kept"] > kept, 240)
    n = numbers(node)
    return ("it does not write" if n["looked"] < kept or kept <= 0 else "not all is there" if n["missing"] else ""), n


def whole(node, *what):
    r, n = look(node)
    return check(not r, *what, "all that was confirmed to the machine is there", r, n)


# A little all the time: something is flushed on that drive every few milliseconds, and what matters is what is there at the cut.
NOISY = """import mmap, os, sys, time
f = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT | os.O_DIRECT, 0o600)
b = mmap.mmap(-1, 256 << 10)
while True:
    for i in range(256):
        b[:] = os.urandom(len(b))
        os.pwrite(f, b, i * len(b))
        time.sleep(0.003)
"""
NOISE = """[Unit]
After=local-fs.target zfs-mount.service
[Service]
ExecStart=/usr/bin/python3 /usr/local/sbin/noisy {0}
Restart=always
RestartSec=2
[Install]
WantedBy=multi-user.target
"""


def noise(server, *files):
    """Something else writes there without flushing, always, so that a cut finds what to lose."""
    server.sh("cat >/usr/local/sbin/noisy", input=NOISY)
    for i, f in enumerate(files):
        server.sh(f"cat >/etc/systemd/system/noise{i}.service; systemctl daemon-reload; systemctl enable -q --now noise{i}", input=NOISE.format(f))


def proved(server, what, only=None):
    """How much its drives lost in all the cuts. If it is nothing, they proved nothing."""
    cuts = {d.name: re.findall(r"^power cut: (\d+) blocks lost of (\d+)", d.says(), re.M) for d in ([] if only else [server.root] if server.root.forgets is not None else []) + server.disks}
    # The last one is the end of the trial.
    if sum(int(n) for c in cuts.values() for n, _ in c):
        say("ok  ", what, f"the cuts lost something in the drives of {server}:", cuts)
    else:
        broken(what, f"the cuts lost nothing in the drives of {server}, so they prove nothing:", cuts)


# ---- The server of the drives ----

STOP = {"iscsi": f"""T=/sys/kernel/config/target/iscsi/{TARGET}/tpgt_1
echo 0 >$T/enable; rm $T/lun/lun_0/lun; rmdir $T/lun/lun_0 $T/np/* $T ${{T%/*}}
for d in /sys/kernel/config/target/core/*_0/lun; do rmdir $d ${{d%/*}}; done""",
        "nvme": f"""rm /sys/kernel/config/nvmet/ports/1/subsystems/*; echo 0 >/sys/kernel/config/nvmet/subsystems/{NQN}/namespaces/1/enable
rmdir /sys/kernel/config/nvmet/ports/1 /sys/kernel/config/nvmet/subsystems/{NQN}/namespaces/1 /sys/kernel/config/nvmet/subsystems/{NQN}"""}


def target(kind, path, through=False):
    """The target of the Linux kernel, made with what the kernel gives, each time that the server starts."""
    if kind == "iscsi":
        return f"""modprobe -a target_core_mod target_core_file target_core_iblock iscsi_target_mod
P={path}; B=/sys/kernel/config/target; mkdir -p $B/iscsi; T=$B/iscsi/{TARGET}/tpgt_1
if [ -b $P ]; then D=$B/core/iblock_0/lun; mkdir -p $D; echo "udev_path=$P" >$D/control
else D=$B/core/fileio_0/lun; mkdir -p $D; echo "fd_dev_name=$P,fd_dev_size=$(stat -c %s $P){"" if through else ",fd_buffered_io=1"}" >$D/control; fi
echo 1 >$D/enable; echo trial0 >$D/wwn/vpd_unit_serial
mkdir -p $T/lun/lun_0; ln -s $D $T/lun/lun_0/lun
echo 1 >$T/attrib/authentication; echo 1 >$T/attrib/generate_node_acls; echo 0 >$T/attrib/demo_mode_write_protect; echo 1 >$T/attrib/cache_dynamic_acls
# With the end of the line, that would be part of the name.
echo -n trial >$T/auth/userid; echo -n {CHAP} >$T/auth/password
mkdir -p $T/np/0.0.0.0:3260; echo 1 >$T/enable; echo "it says that it has a cache: $(cat $D/attrib/emulate_write_cache)" """
    return f"""modprobe -a nvmet nvmet_tcp
P={path}; B=/sys/kernel/config/nvmet; S=$B/subsystems/{NQN}
mkdir -p $S/namespaces/1; echo 1 >$S/attr_allow_any_host; echo -n $P >$S/namespaces/1/device_path
[ -b $P ] || echo 1 >$S/namespaces/1/buffered_io
# Without it the drive would be another one each time that the server starts, which no real server does.
[ -e /etc/trial-uuid ] || cat /proc/sys/kernel/random/uuid >/etc/trial-uuid
cat /etc/trial-uuid >$S/namespaces/1/device_uuid
echo 1 >$S/namespaces/1/enable
mkdir -p $B/ports/1; cd $B/ports/1; echo tcp >addr_trtype; echo ipv4 >addr_adrfam; echo 0.0.0.0 >addr_traddr; echo 4420 >addr_trsvcid
ln -s $S subsystems/{NQN}"""


def path_of(below):
    return {"plain": "/srv/d/lun", "through": "/srv/d/lun", "kept": ONE, "lvm": "/dev/store/d", "zfs": "/dev/zvol/store/d"}[below]


def extra_modules(server):
    """Ubuntu has some drivers in another package. Debian has them all in one."""
    if server.run("grep -q ubuntu /etc/os-release")[0] == 0:
        server.packages("linux-modules-extra-" + server.sh("uname -r"))


def raise_nas(nas, kind, below):
    """What gives the drive, so that it is there again whenever the server starts."""
    blocks = kind in ("iscsi", "nvme")
    if below == "through" and kind != "iscsi" or below == "kept" and not blocks:
        raise SystemExit(f"there is no server of {kind} that is {below}")
    names = {"nfs": ["nfs-kernel-server"], "async": ["nfs-kernel-server"], "smb": ["samba"]}.get(kind, []) + {"lvm": ["lvm2", "thin-provisioning-tools"]}.get(below, [])
    if blocks:
        extra_modules(nas)
    if names:
        nas.packages(*names)
    if below == "zfs":
        nas.zfs()
    mount = "mkdir -p /srv/d && echo '{0} /srv/d ext4 defaults,nofail 0 2' >>/etc/fstab && systemctl daemon-reload && mount /srv/d"
    if below in ("plain", "through"):
        nas.sh(f"mkfs.ext4 -q {ONE} && " + mount.format(ONE))
    elif below == "lvm":
        nas.sh(f"vgcreate -q store {ONE} {TWO} && lvcreate -q --type thin-pool -l 80%FREE -n thin store && lvcreate -q -V 8G --thinpool store/thin -n d")
        if not blocks:
            nas.sh("mkfs.ext4 -q /dev/store/d && " + mount.format("/dev/store/d"))
    elif below == "zfs":
        nas.sh(f"zpool create -O mountpoint=/srv store mirror {ONE} {TWO} && " + ("zfs create -V 8G -o volblocksize=16k store/d && udevadm settle" if blocks else "zfs create store/d"))
    if blocks:
        path = path_of(below)
        if below in ("plain", "through"):
            nas.sh(f"truncate -s 8G {path}")
        for name, text in (("trial-target", f"set -eu\nfor i in $(seq 60); do [ -e {path} ] && break; sleep 1; done\nmodprobe configfs\n{target(kind, path, below == 'through')}"), ("trial-target-off", STOP[kind])):
            nas.sh(f"cat >/usr/local/sbin/{name}; chmod 755 /usr/local/sbin/{name}", input=f"#!/bin/bash\n{text}\n")
        nas.sh("cat >/etc/systemd/system/trial-target.service", input="[Unit]\nAfter=local-fs.target network-online.target zfs-volumes.target\n[Service]\nType=oneshot\nRemainAfterExit=yes\n"
               "ExecStart=/usr/local/sbin/trial-target\nExecStop=/usr/local/sbin/trial-target-off\n[Install]\nWantedBy=multi-user.target\n")
        code, text = nas.run("systemctl daemon-reload; systemctl enable -q --now trial-target; journalctl -u trial-target --no-pager | tail -n 9; systemctl -q is-active trial-target", 120)
        say(text.strip())
        if code:
            raise Failed("the target does not start")
    elif kind == "smb":
        nas.sh("useradd -M keeper; mkdir -p /srv/d/m; chown keeper /srv/d/m")
        nas.sh("cat >/etc/samba/smb.conf", input="[global]\nserver role = standalone server\nserver min protocol = SMB3\n[machines]\npath = /srv/d/m\nread only = no\nvalid users = keeper\n")
        nas.sh("smbpasswd -s -a keeper && systemctl enable -q smbd && systemctl restart smbd", input=f"{PASSWORD}\n{PASSWORD}\n")
    else:
        # The user of Oxhive needs not have the same number in all.
        how = "async" if kind == "async" else "sync"
        nas.sh(f"mkdir -p /srv/d/m; chown 7777:7777 /srv/d/m; echo '/srv/d/m *(rw,{how},no_subtree_check,all_squash,anonuid=7777,anongid=7777)' >/etc/exports; systemctl enable -q nfs-server; systemctl restart nfs-server; exportfs -v")
    if below in ("plain", "through"):
        noise(nas, "/srv/d/noise")
    elif below == "lvm":
        nas.sh("lvcreate -q -V 1G --thinpool store/thin -n noise")
        noise(nas, "/dev/store/noise")
    elif below == "zfs":
        nas.sh("zfs create store/noise")
        noise(nas, "/srv/noise/noise")
    nas.sh("sync")


def share(nas, kind, **more):
    what = {"name": "nas", "server": nas.ip, **more}
    if kind in ("nfs", "async"):
        return {**what, "kind": "nfs", "folder": "/srv/d/m", "safe_writes": "no" if kind == "async" else "yes"}
    if kind == "smb":
        return {**what, "kind": "smb", "folder": "machines", "user": "keeper", "password": PASSWORD}
    if kind == "iscsi":
        return {**what, "kind": "iscsi", "folder": TARGET, "user": "trial", "password": CHAP}
    return {**what, "kind": "nvme", "folder": NQN}


def examine(node, nas, kind):
    s, v = node.api("POST", "/shares/examine", {k: v for k, v in share(nas, kind).items() if k != "name"}, 150)
    if s != 200:
        raise Failed(f"what is in the drive cannot be seen: {s} {v}")
    return v


def ready_node(node, kind=None):
    if kind in ("iscsi", "nvme"):
        extra_modules(node)
    if kind == "iscsi":
        node.packages("open-iscsi")
    node.install(A.deb)
    say(f"{node}: KVM inside: {node.kvm}, kernel {node.sh('uname -r')}")


def connect(node, nas, kind):
    """As the page: a drive of blocks is looked at first, and what is there is agreed to be lost."""
    more = {}
    if kind in ("iscsi", "nvme"):
        found = examine(node, nas, kind)
        check(found["holds"] == {"state": "nothing"}, kind, "a new drive is seen as empty before it is prepared:", found["holds"])
        more = {"erase": found["seal"]}
    if r := done(node, "POST", "/shares", share(nas, kind, **more), 1200):
        raise Failed(f"it does not connect: {r}")


def back(node, *what, limit=400):
    ready, t = within(lambda: place(node).get("ready"), limit, 2)
    return check(ready, *what, f"the drive is back {t:.0f} s after its server", "" if ready else place(node).get("problem"))


def servers(names, two, lies=False, kept=False, **k):
    """`two` has two drives of its own that forget, if not `kept`. With `root_forgets`, the ones of the systems do it too."""
    of = {} if kept else {"forgets": 0, "lies": True} if lies else {"forgets": A.keeps}
    return Servers(names, image=A.image, work=f"{A.work}/servers", disks={two: [Disk("12G", **of), Disk("12G", **of)]}, memory={"nas": 2048, None: 3584}, **k)


# ---- The trials ----

def falls(kind, below="plain"):
    what = f"falls {kind} {below}:"
    with servers(["nas", "b"], "nas", kept=below == "kept") as s:
        nas, b = s
        raise_nas(nas, kind, below)
        ready_node(b, kind)
        connect(b, nas, kind)
        make(b, "nas")
        if not check(goes_on(b, 240), what, "a machine writes in it"):
            return say(machine(b), numbers(b))
        for turn in range(A.turns):
            time.sleep(5 + turn * 3.7 % 11)
            nas.cut_power()
            off = [pace(2, 10), 20, 60, 200][turn % 4]
            time.sleep(off)
            t = time.time()
            status, _ = b.api("GET", "/vms")
            check(status == 200 and time.time() - t < 3, what, f"{turn}: meanwhile the page answers in {time.time() - t:.1f} s")
            nas.start()
            if not back(b, what, f"{turn}: off for {off} s and a start:"):
                return
            time.sleep(10)
            m, n = machine(b), numbers(b)
            by_itself = goes_on(b)
            say(what, f"{turn}: with the drive back it is {m['status']}, {m.get('problem')}, {n}; it goes on by itself: {bool(by_itself)}")
            if not by_itself and machine(b)["status"] == "paused":
                r = done(b, "POST", "/vms/100/power/resume")
                say(what, f"{turn}: resumed: {r or 'well'}; it goes on: {bool(goes_on(b))}")
            if kind == "async":
                # Nothing is promised of it. It is measured, to be able to say what is lost.
                say(what, f"{turn}: a server that confirms before it keeps:", *look(b))
                if not goes_on(b, 120):
                    say(what, f"{turn}: and that machine does not go on, {machine(b)['status']}, {machine(b).get('problem')}. Another one is made")
                    kill(b)
                    if r := done(b, "DELETE", "/vms/100"):
                        raise Failed(f"it cannot be deleted: {r}")
                    make(b, "nas")
            elif kind == "nfs" or below in ("kept", "through"):
                if not whole(b, what, f"{turn}:"):
                    return
            else:
                # Its server confirms what is only in its memory, and nobody tells the node that it forgot. It cannot be promised, only said.
                r, n = look(b)
                told = place(b).get("warnings") or []
                check(any("went away and came back" in w for w in told), what, f"{turn}: the page says that what was saved just before may be missing:", told)
                if r == "not all is there":
                    say(what, f"MEASURE {turn}: {n['missing']} of {n['looked']} that were confirmed are missing: {n['which']}")
                elif not check(not r, what, f"{turn}: the machine starts and writes:", r, n):
                    return
            if not check(goes_on(b, 120), what, f"{turn}: and it goes on"):
                return
        if kind == "nvme" and below == "plain":
            another(nas, b, what)
        if below != "kept":
            proved(nas, what)
        if below == "zfs":
            nas.sh("zpool scrub -w store", 900)
            check("errors: No known data errors" in nas.sh("zpool status store"), what, "ZFS finds no faults in the server")


def another(nas, b, what):
    """The same data as another drive, as after a server that was restored: the kernel takes the device away with its file system
    mounted, and that mount never works again."""
    what = f"{what} the drive with another identity:"
    nas.sh("cat /proc/sys/kernel/random/uuid >/etc/trial-uuid; sync")
    where = lambda: b.run(f"findmnt -no SOURCE {place(b)['path']}")[1].strip()
    works = lambda: (s := where()) and b.run(f"test -b {s} && runuser -u oxhive -- touch {place(b)['path']}/works")[0] == 0
    before = where()
    nas.cut_power()
    nas.start()
    if not within(lambda: b.sh("journalctl -k -b --no-pager -g 'identifiers changed' || true").count("identifiers changed"), 120)[0]:
        return broken(what, "the kernel did not notice it")
    good, t = within(works, 300, 2)
    if not check(good, what, f"it is connected again in {t:.0f} s, before {before} and now {where()}", "" if good else place(b).get("problem")):
        return
    say(what, f"its machine is {machine(b)['status']}, {machine(b).get('problem')}")
    if whole(b, what):
        check(goes_on(b, 120), what, "and the machine goes on")


def page(kind):
    what = f"page {kind}:"
    with servers(["nas", "b"], "nas") as s:
        nas, b = s
        raise_nas(nas, kind, "plain")
        ready_node(b, kind)
        v = share(nas, kind)
        env = {**os.environ, "PAGE": b.page(), "PASSWORD": b.first_password(), "KIND": kind, "SERVER": v["server"], "FOLDER": v["folder"], "ACCOUNT": v.get("user", ""), "SECRET": v.get("password", "")}
        p = subprocess.Popen(["node", os.path.join(os.path.dirname(os.path.abspath(__file__)), "drive-page.mjs")], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            for line in p.stdout:
                print(line, end="", flush=True)
                if line.strip() == "READY":
                    nas.cut_power()
                    time.sleep(10)
                    nas.start()
                    back(b, what)
                    p.stdin.write("back\n")
                    p.stdin.flush()
            check(p.wait(30) == 0, what, "the page does what a person expects of it")
        finally:
            p.kill()


def lies(kind):
    """The control. Switched off in order it keeps all, and in the power cut that comes after it goes back to how it was then."""
    what = f"lies {kind}:"
    with servers(["nas", "b"], "nas", lies=True) as s:
        nas, b = s
        raise_nas(nas, kind, "plain")
        ready_node(b, kind)
        connect(b, nas, kind)
        make(b, "nas")
        if not check(goes_on(b, 240), what, "a machine writes in it"):
            return
        # What is forgotten has to fit in the drive, and the noise is enough to fill it.
        nas.sh("systemctl disable -q --now noise0; sync")
        kill(b)
        nas.shut_down()
        nas.start()
        if not back(b, what) or not check(not (r := done(b, "POST", "/vms/100/power/start")), what, "the machine starts", r) or not check(goes_on(b, 240), what, "and writes"):
            return
        time.sleep(20)
        nas.cut_power()
        nas.start()
        if not back(b, what, "after the cut,"):
            return
        r, n = look(b)
        check(r == "not all is there" and n["missing"] > 0, what, "the machine finds that something confirmed is missing:", r, n)


def leaves(kind, below="plain"):
    """What the page says of a drive that left has to be true, wherever the power went."""
    what, ends, usual = f"leaves {kind} {below}:", {}, 0
    blocks, many = kind in ("iscsi", "nvme"), A.turns * 4
    with servers(["nas", "b"], "nas") as s:
        nas, b = s
        raise_nas(nas, kind, below)
        ready_node(b, kind)
        connect(b, nas, kind)
        for turn in range(many + 2):
            name = f"left{turn}"
            seal = b.sh(f"runuser -u oxhive -- sh -c 'head -c {20 + turn % 3 * 60}M /dev/urandom | tee {place(b)['path']}/{name} | sha256sum'", 300).split()[0]
            answer = []
            w = threading.Thread(target=lambda: answer.append(done(b, "DELETE", "/shares/nas", limit=300)))
            t = time.time()
            w.start()
            # The first two say how long it takes. Then the power goes at all the moments of it.
            if turn >= 2:
                time.sleep(usual * 1.15 * (turn - 2) / (many - 1))
                nas.cut_power()
            w.join()
            took, said = time.time() - t, answer[0]
            if turn < 2:
                usual = max(usual, took)
            else:
                time.sleep(3)
                nas.start()
            gone = not place(b)
            how = "well" if not said else "gone with a warning" if gone else "it stays"
            ends[how] = ends.get(how, 0) + (turn >= 2)
            say(what, f"{turn}: {how}, in {took:.2f} s:", said)
            if not gone:
                if not back(b, what, f"{turn}: it stayed;"):
                    return
                if not check(not (r := done(b, "DELETE", "/shares/nas", limit=300)), what, f"{turn}: and now it leaves", r):
                    return
            if blocks:
                nas.sh(f"systemctl stop trial-target; mkdir -p /mnt/look && mount -o ro {path_of(below)} /mnt/look", 200)
            now = (nas.sh(f"find {'/mnt/look' if blocks else '/srv/d/m'} -name {name} -exec sha256sum {{}} +", 200).split() or [""])[0]
            if blocks:
                nas.sh("umount /mnt/look; systemctl start trial-target", 120)
            if how == "gone with a warning" or kind == "async":
                say(what, f"{turn}: what was written is {'whole' if now == seal else 'NOT whole'}")
            else:
                check(now == seal, what, f"{turn}: what was written is whole", "" if now == seal else now or "it is not there")
            if not check(not (r := done(b, "POST", "/shares", share(nas, kind, **({"take": True} if blocks else {})), 1200)), what, f"{turn}: and it is connected again", r):
                return
        proved(nas, what)
        if REHEARSE:
            return say(what, "how it ended:", ends)
        check(len([e for e in ends.values() if e]) > 1, what, "the cuts fell before and after it had left:", ends)


def two(kind):
    what = f"two {kind}:"
    with servers(["nas", "b", "c"], "nas", root_forgets=A.keeps) as s:
        nas, b, c = s
        raise_nas(nas, kind, "plain")
        ready_node(b, kind)
        ready_node(c, kind)
        connect(b, nas, kind)
        make(b, "nas")
        noise(b, "/var/tmp/noise")
        check(goes_on(b, 240), what, "a machine writes in it from the first node")
        found = examine(c, nas, kind)
        check(found["holds"].get("state") == "ours" and found["holds"].get("node"), what, "the second one is told that another node has it:", found["holds"])
        for how, more in (("connecting it", {}), ("saying that the first one is off, which is not true", {"take": True}), ("agreeing to erase it", {"erase": found["seal"]}), ("both at once", {"take": True, "erase": found["seal"]})):
            r = done(c, "POST", "/shares", share(nas, kind, **more), 1200)
            check(r and not place(c), what, f"the second one is refused, {how}:", r)
        check(goes_on(b), what, "and the first one goes on writing")
        whole(b, what)
        goes_on(b)
        b.cut_power()
        r = done(c, "POST", "/shares", share(nas, kind), 1200)
        check(r and not place(c), what, "with the first one without power, it is not taken without saying so:", r)
        t = time.time()
        r = done(c, "POST", "/shares", share(nas, kind, take=True), 1200)
        if not check(not r, what, f"it is taken in {time.time() - t:.0f} s once somebody says that the first one is off", r):
            return
        mine = f"{place(c)['path']}/of-the-second"
        seal = c.sh(f"runuser -u oxhive -- sh -c 'head -c 50M /dev/urandom | tee {mine} | sha256sum' && sync -f {mine}", 200).split()[0]
        b.start()
        within(lambda: b.api("GET", "/vms")[0] == 200, 300)
        time.sleep(pace(90, 20))
        check(not place(b).get("ready"), what, "the first one comes back and does not take it:", place(b).get("problem"))
        r = done(b, "POST", "/vms/100/power/start")
        check(r and machine(b)["status"] != "running", what, "nor does its machine start:", r)
        c.sh("echo 3 >/proc/sys/vm/drop_caches")
        check(c.sh(f"sha256sum {mine}", 200).split()[0] == seal, what, "what the second one wrote is whole")
        r = done(c, "DELETE", "/shares/nas", limit=300)
        check(not r, what, "the second one leaves it", r)
        ready, t = within(lambda: place(b).get("ready"), 900, 5)
        if not check(ready, what, f"the first one has it again by itself in {t:.0f} s", "" if ready else place(b).get("problem")):
            return
        whole(b, what, "after all of it,")
        check(b.sh(f"sha256sum {place(b)['path']}/of-the-second", 200).split()[0] == seal, what, "and the first one sees what the second one wrote")
        proved(b, what)
        b.shut_down()
        nas.sh("systemctl stop trial-target")
        code, text = nas.run("e2fsck -fn /srv/d/lun", 300)
        check(code == 0, what, "both switched off, its file system has no faults:", text[-400:])


def node(pool):
    what = f"node {pool}:"
    with servers(["b"], "b", root_forgets=A.keeps) as s:
        b = s["b"]
        if pool == "lvm":
            b.packages("lvm2", "thin-provisioning-tools")
        else:
            b.zfs()
        ready_node(b)
        say(what, b.sh("lvm version" if pool == "lvm" else "zfs version").replace("\n", ", "))
        if pool == "lvm":
            b.sh(f"vgcreate -q vg0 {ONE} {TWO} && lvcreate -q --type thin-pool -l 80%FREE -n thin vg0 && lvcreate -q -V 1G --thinpool vg0/thin -n noise")
        else:
            b.sh(f"zpool create -m none tank mirror {ONE} {TWO} && zfs create tank/oxhive && zfs create -o mountpoint=/srv/noise tank/noise")
        noise(b, "/var/tmp/noise", "/dev/vg0/noise" if pool == "lvm" else "/srv/noise/noise")
        of = 'lvm = "vg0/thin"' if pool == "lvm" else 'zfs = "tank/oxhive"'
        b.sh("cat >/etc/oxhive/volumes.toml && /usr/lib/oxhive/oxhive-volumes check && systemctl enable -q --now oxhive-volumes", input=f'user = "oxhive"\n\n[[pools]]\nname = "fast"\n{of}\n')
        if not check(not (r := done(b, "POST", "/storage", {"name": "fast", "pool": "fast"})), what, "the pool is a location", r):
            return
        make(b, "fast", autostart=True)
        check(goes_on(b, 240), what, "a machine writes in it")
        r = done(b, "POST", "/vms/100/snapshots", {"name": "one"})
        check(not r, what, "with a snapshot", r)
        # One of each kind, at least.
        for turn in pace(range(A.turns), (0, 2)):
            time.sleep(5 + turn * 3.7 % 11)
            if cut := turn % 3 != 2:
                b.cut_power()
                b.start()
            else:
                b.restart()
            how = f"{turn}: {'its power was cut' if cut else 'it was restarted'};"
            up, t = within(lambda: machine(b)["status"] == "running", 300, 2)
            if not check(up, what, how, f"its machine runs by itself in {t:.0f} s", "" if up else (place(b, "fast"), machine(b))):
                return
            goes_on(b, 240)
            n = numbers(b)
            check(n["looked"] > 0 and n["missing"] == 0, what, how, "all that was confirmed to the machine is there", n)
            if not whole(b, what, how, "ended by force after that,"):
                return
        proved(b, what, only="its own")
        if pool == "zfs":
            b.sh("zpool scrub -w tank", 900)
            check("errors: No known data errors" in b.sh("zpool status tank"), what, "ZFS finds no faults")
            b.sh(f"zpool offline tank {ONE}")
            check(goes_on(b), what, "it goes on with one of its two drives")
            b.sh(f"zpool online tank {ONE} && zpool wait -t resilver tank", 300)
            whole(b, what, "with both again,")
        else:
            say(what, "the group is over", b.sh("lvs --noheadings -o devices -a vg0 | grep -oE '/dev/vd[a-z]' | sort -u").split())
            kill(b)
            b.sh("systemctl stop oxhive oxhive-volumes noise1; vgchange -an vg0; lvchange -ay -y vg0/thin_tmeta", 120)
            code, text = b.run("thin_check /dev/mapper/vg0-thin_tmeta", 120)
            check(code == 0, what, "the thin pool has no faults:", text[-300:])


def starts(kind):
    what = f"starts {kind}:"
    with servers(["nas", "b"], "nas", root_forgets=A.keeps) as s:
        nas, b = s
        raise_nas(nas, kind, "plain")
        ready_node(b, kind)
        connect(b, nas, kind)
        make(b, "nas", autostart=True)
        if not check(goes_on(b, 240), what, "a machine writes in it"):
            return

        def up(how):
            r, t = within(lambda: machine(b)["status"] == "running", 400, 2)
            if check(r, what, f"{how}: its machine runs by itself in {t:.0f} s", "" if r else (place(b).get("problem"), machine(b))):
                goes_on(b, 240)
                n = numbers(b)
                check(n["looked"] > 0 and n["missing"] == 0, what, f"{how}: all that was confirmed to the machine is there", n)
            else:
                whole(b, what, f"{how}: started by hand,")

        b.restart()
        up("the node was restarted")
        b.cut_power()
        b.start()
        up("the power of the node was cut")
        for how, cut in (("switched off in order", False), ("without power", True)):
            nas.cut_power() if cut else nas.shut_down()
            time.sleep(10)
            t = time.time()
            if cut:
                b.cut_power()
                b.start()
            else:
                b.restart(700)
            say(what, f"with its server {how}, the node took {time.time() - t:.0f} s to {'start' if cut else 'end and start'}")
            answers, t = within(lambda: b.api("GET", "/vms")[0] == 200, 300)
            check(answers, what, f"the server {how}: the page of the node answers {t:.0f} s after it started")
            say(what, "it says of the drive:", place(b).get("problem"), "| and of the machine:", machine(b)["status"], machine(b).get("problem"))
            time.sleep(pace(60, 5))
            nas.start()
            back(b, what, f"the server {how}, which starts later:")
            up(f"the server started later, {how}")
        s.cut_power(nas, b)
        s.start(b, nas)
        up("the power of both was cut at once")
        proved(nas, what)


ASKS = """import fcntl, struct, sys
f = open(sys.argv[1], 'r+b')
for name, call in (('asked whether somebody has it', 36), ('asked for it', 37)):
    try:
        r = struct.unpack('hhqqi4x', fcntl.fcntl(f, call, struct.pack('hhqqi4x', fcntl.F_WRLCK, 0, 100, 200, 0)))
        print(name + ':', {fcntl.F_RDLCK: 'somebody', fcntl.F_UNLCK: 'nobody', fcntl.F_WRLCK: 'given'}.get(r[0], r), end='; ')
    except OSError as e:
        print(name + ':', e, end='; ')
"""


def nfs3():
    """Oxhive does not mount it. Somebody does, in /etc/fstab, and gives the folder as a location."""
    what = "nfs3:"
    with servers(["nas", "b", "c"], "nas", root_forgets=A.keeps) as s:
        nas, b, c = s
        raise_nas(nas, "nfs", "plain")
        for n in (b, c):
            n.packages("nfs-common")
            ready_node(n)
            n.sh(f"mkdir -p /mnt/nas; echo '{nas.ip}:/srv/d/m /mnt/nas nfs vers=3,hard,_netdev 0 0' >>/etc/fstab; systemctl daemon-reload; mount /mnt/nas; systemctl enable -q --now rpc-statd; sync")
            # Mounted while Oxhive runs, it could be written until the next restart: it is not taken, and the page gives the line.
            r = done(n, "POST", "/storage", {"name": "old", "path": "/mnt/nas"})
            check("ReadWritePaths=-/mnt/nas" in r, what, f"{n} does not take a folder that it could not write after a restart, and says the line:", r)
            check(not n.sh("ls -A /mnt/nas/oxhive-location.json 2>/dev/null; true").strip(), what, f"{n} left nothing in it")
            n.sh("mkdir -p /etc/systemd/system/oxhive.service.d; cat >/etc/systemd/system/oxhive.service.d/override.conf; systemctl daemon-reload; systemctl restart oxhive; sync", input="[Service]\nReadWritePaths=-/mnt/nas\n")
            if not within(lambda: n.api("GET", "/vms")[0] == 200, 120)[0]:
                raise Failed(f"the page of {n} does not come back")
        say(what, b.sh("grep /mnt/nas /proc/mounts"))
        if not check(not (r := done(b, "POST", "/storage", {"name": "old", "path": "/mnt/nas"})), what, "it is a location", r):
            return
        r = done(c, "POST", "/storage", {"name": "old", "path": "/mnt/nas"})
        check("NFS 3" in r and "NFS 4" in r, what, "a second node does not take it, and says why and what cures it:", r)
        told = place(b, "old").get("warnings") or []
        check(any("NFS 3" in w for w in told) and not any("ReadWritePaths" in w for w in told), what, "the first one says what it is worth, and that alone:", told)
        make(b, "old")
        if not check(goes_on(b, 240), what, "a machine writes in it"):
            return
        why = b.api("GET", "/ha")[1]["here"].get("100", {}).get("alone")
        check("NFS 3" in (why or ""), what, "high availability would not start it on another node, and says why:", why)
        disk = b.sh("find /mnt/nas -name '*.qcow2'")

        def opens():
            """What a QEMU of the other node does first: whether it can, and what it says."""
            code, text = c.run(f"timeout 60 runuser -u oxhive -- qemu-io -f qcow2 -c 'read 0 4k' {disk}", 90)
            return code == 0, text.strip()[-200:]

        def exclusive(r, when):
            """The server may say that nobody has the disk when it has the locks of the other node. Oxhive cannot stop that: it has to say it."""
            if not r[0] and "lock" in r[1]:
                return say(what, f"{when} the other node cannot open its disk:", r)
            check(r[0], what, f"{when} the other node opens its disk, or is told of a lock:", r)
            told = place(b, "old").get("warnings")
            check(any("NFS 3" in w for w in told or []), what, f"{when} the other node opens its disk, and the page warns about that:", told)

        # What a lock of one node does in the other, without QEMU, and what the server has.
        for n in (b, c):
            say(what, f"{n}:", n.run(f"timeout 60 python3 -c {shlex.quote(ASKS)} {disk}", 90)[1].strip())
        say(what, f"{nas}:", nas.sh("cat /proc/locks").replace("\n", "; "))
        exclusive(opens(), "while the machine runs")
        nas.cut_power()
        time.sleep(15)
        nas.start()
        r, t = within(lambda: goes_on(b, 20), 300)
        say(what, f"after its server lost the power it goes on by itself: {bool(r)}, in {t:.0f} s,", machine(b)["status"], machine(b).get("problem"))
        if not r:
            done(b, "POST", "/vms/100/power/resume")
            check(goes_on(b), what, "it goes on once it is resumed")
        # The server gives everybody 90 s to ask for their locks again.
        time.sleep(100)
        exclusive(opens(), "after its server started again")
        whole(b, what)
        goes_on(b)
        b.cut_power()
        r, t = within(lambda: opens()[0], pace(420, 60), 30)
        say(what, f"the lock of a node without power {'goes in' if r else 'is still there after'} {t:.0f} s:", opens())
        b.start()
        r, t = within(lambda: opens()[0], 400, 5)
        check(r, what, f"it is free {t:.0f} s after that node starts again", "" if r else opens())
        within(lambda: b.api("GET", "/vms")[0] == 200, 300)
        whole(b, what, "at the end,")
        proved(nas, what)


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--throwaway", action="store_true", required=True)
    a.add_argument("--deb", required=True)
    a.add_argument("--image", required=True)
    a.add_argument("--kernel", required=True, help="of the small machine")
    a.add_argument("--work", default="/var/tmp/separate-drives")
    a.add_argument("--turns", type=int, default=pace(6, 1))
    a.add_argument("--rehearse", action="store_true", help="all the steps, once and with little waiting")
    a.add_argument("--keeps", type=float, default=0.5, help="the share that stays of what was not flushed")
    a.add_argument("parts", nargs="+")
    A = a.parse_args()
    A.deb, A.image, A.work = map(os.path.abspath, (A.deb, A.image, A.work))
    shutil.rmtree(A.work, ignore_errors=True)
    os.makedirs(A.work)
    A.iso = numbers_iso(A.work)
    for p in A.parts:
        name, *rest = p.split(":")
        print(f"\n=== {p}", flush=True)
        try:
            {"falls": falls, "lies": lies, "leaves": leaves, "two": two, "node": node, "starts": starts, "nfs3": nfs3, "page": page}[name](*rest)
        except (Exception, SystemExit) as e:
            traceback.print_exc()
            check(False, p, "was cut short:", e)
    say(f"END: {len(failed)} failed, {len(broke)} proved nothing")
    sys.exit(1 if failed else 2 if broke else 0)
