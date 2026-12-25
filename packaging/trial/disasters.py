#!/usr/bin/env python3
"""The chapter "Disasters" of the guide, each one provoked: a node that does not come back and another in its place, two of three that do not come
back, a system drive that dies with the data on another, the settings of a node that were only in it, a lost password and lost keys.

    sudo packaging/trial/disasters.py --deb FILE --image DEBIAN [--only node,cluster,...]

Separate servers of servers.py: three with high availability, one to take the place of another, and one with their network drive and their
backups. It ends with 1 if something was not as the chapter says (FAIL), and with 2 if the trial itself broke and proves nothing (BROKE)."""
import argparse, json, os, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import NET, Disk, Servers, check, failed, protect, running, say, small_machine, until

DATA, KEY = "/var/lib/oxhive", "a long passphrase of the trial"
WEB, LONE = 100, 101
broke, members = [], []
BACKUP = "runuser -u oxhive -- /usr/lib/oxhive/oxhive-backup --repo /mnt/backups"
CLUSTER = f"runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data {DATA}/cluster"


# As in the chapter, with the service stopped. `cluster` and `protected` are left out: an old copy of them is dangerous.
KEEP = """tar czf /root/node-settings.tgz -C / --exclude=var/lib/oxhive/{vms,backups,iso,import,logs,cluster,protected,lost+found} etc/oxhive var/lib/oxhive"""
BRING = """systemctl stop oxhive
tar xzpf /root/node-settings.tgz -C /
chown -R oxhive:oxhive /var/lib/oxhive
systemctl start oxhive"""


def ha(x):
    return x.must("GET", "/ha")["ha"]["data"]


def where(id, *those):
    return [x.name for x in those if x.on and running(x, id)]


def record(x, id=WEB):
    return next((m for m in ha(x)["machines"] if m["id"] == id), None)


def file_of(x, folder, name):
    # As its owner: the NFS server takes the root of another server for nobody.
    return x.sh(f"cd / && runuser -u oxhive -- find {folder} -name '{name}*.qcow2' | head -1").strip()


def mark(x, file):
    """Something of its own in a disk that is not in use."""
    x.sh(f"runuser -u oxhive -- qemu-io -f qcow2 -c 'write -P 0x5a 100M 1M' {file}")


def marked(x, file):
    return "Pattern verification failed" not in x.run(f"qemu-io -U -r -f qcow2 -c 'read -P 0x5a 100M 1M' {file} 2>&1")[1]


def options(x, *more):
    """More words for the module `vm`, as somebody who edits the file."""
    words = ", ".join(json.dumps(w) for w in ("serve", *more))
    x.sh(f"""python3 - <<'END'
import re
p = "/etc/oxhive/oxhive.toml"
s = open(p).read()
open(p, "w").write(re.sub(r'(name = "vm"\\ncommand = "oxhive-vm"\\nargs = )\\[.*?\\]', lambda m: m[1] + '''[{words}]''', s, count=1))
END""")


def backups_there(x, nas):
    """The commands of the chapter about backups, with a folder of the network."""
    x.packages("nfs-common")
    x.sh(f"""mkdir -p /mnt/backups; echo '{nas.ip}:/srv/backups /mnt/backups nfs rw,hard,nofail 0 0' >>/etc/fstab; mount /mnt/backups
        install -o oxhive -g oxhive -m 400 /dev/stdin /etc/oxhive/backups.key; mkdir -p /etc/systemd/system/oxhive.service.d
        printf '[Unit]\\nRequiresMountsFor=/mnt/backups\\n[Service]\\nReadWritePaths=/mnt/backups\\n' >/etc/systemd/system/oxhive.service.d/override.conf; systemctl daemon-reload""", input=KEY)
    options(x, "--backup-dir", "/mnt/backups", "--backup-key-file", "/etc/oxhive/backups.key")
    x.sh("systemctl restart oxhive")
    until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200, 120)


def modules_off(x, *names):
    """Takes their lines away from the file and restarts, as somebody with an editor."""
    x.sh(f"""python3 - <<'END'
import re
p = "/etc/oxhive/oxhive.toml"
parts = re.split(r"(?m)^(?=\\[\\[modules\\]\\])", open(p).read())
open(p, "w").write("".join(b for b in parts if not re.search(r'(?m)^name = "({'|'.join(names)})"', b)))
END
systemctl restart oxhive""")
    until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200, 120)


PID = f"pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{WEB}( |$)' | head -1"


def aside(*those):
    """What the old cluster knew, in the nodes and in the shared location. A new one counts its starts from the beginning, and takes no
    machine whose number of starts is higher."""
    for o in those:
        o.sh(f"systemctl stop oxhive; cd {DATA}; for f in cluster protected; do test ! -e $f || mv $f $f.before; done")
    those[0].sh("""cd /var/lib/oxhive-shares/at/nas; test ! -e oxhive-machines || runuser -u oxhive -- mv oxhive-machines oxhive-machines.before-$(date +%s)""")
    for o in those:
        o.sh("systemctl start oxhive")
        until(f"the page of {o.name}", lambda: o.api("GET", "/modules")[0] == 200, 120)


def settle(*those, limit=300):
    those[0].all.wait_cluster(*those)
    until("web is protected and has somewhere to go", lambda: (m := record(those[0])) and m["could_start_on"] and len(where(WEB, *those)) == 1, limit, 1)


# ---- The parts ----

def node(north, south, east, spare, nas):
    """east dies for ever. web goes on elsewhere; what only east had comes from its backup."""
    three = (north, south, east)
    x = next(o for o in three if where(WEB, o))
    if x is not east:
        x.must("DELETE", f"/ha/machines/{WEB}")
        x.must("POST", f"/vms/{WEB}/migrate", {"node": east.must("GET", "/nodes")["fingerprint"]}, 400)
        protect(east, WEB)
        settle(*three)
    east.must("POST", "/vms", {"id": LONE, "settings": {"name": "lone", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    mark(east, file_of(east, f"{DATA}/vms/{LONE}", ""))
    east.must("POST", f"/vms/{LONE}/power/start")
    east.must("POST", f"/vms/{LONE}/backups", None, 300)
    east.cut_power()
    began = time.time()
    until("web runs elsewhere", lambda: where(WEB, north, south), 120, 0.3)
    say(f"east is gone: web runs in {where(WEB, north, south)} after {time.time() - began:.0f} s")
    time.sleep(20)
    say("the cluster now:", json.dumps(north.must("GET", "/cluster"))[:1500])
    listed = [b for b in south.must("GET", "/backups")["items"] if b["name"] == "lone"]
    check(listed, "the backup of the lost machine is seen from another node", listed)
    s, v = south.task("POST", f"/backups/{listed[0]['id']}/restore", {}, 300)
    check(s == 202 and v["state"] == "ok", "and is restored there:", v)
    new = next(m["id"] for m in south.must("GET", "/vms") if m["settings"]["name"].startswith("lone"))
    check(marked(south, file_of(south, f"{DATA}/vms/{new}", "")), "with its data, as machine", new)
    south.must("POST", f"/vms/{new}/power/start")
    check(running(south, new) == 1, "and it starts")


def added(north, south, east, spare, nas):
    """A fourth node, with the dead one still counted."""
    line = until("an invitation", lambda: north.sh(f"{CLUSTER} invite 2>/dev/null").split()[-1], 60)
    say(spare.sh(f"{CLUSTER} join - --name spare --address {spare.ip}:8700 --memory-mib {spare.memory}", 90, input=line + "\n"))
    spare.add_module("cluster")
    time.sleep(60)
    v = north.must("GET", "/cluster")
    say("with the new one, and the dead one still in the list:", json.dumps(v)[:2000])
    d = v.get("data", v)
    check(d["quorum"] and d["voters"] == 4, "the new one votes, and the dead one still counts:", d["voters"], d["warnings"])
    other = south
    other.freeze()
    try:
        until("two of four are not a majority", lambda: not (w := north.must("GET", "/cluster")).get("data", w)["quorum"], 60, 1)
        check(True, "so with one more that does not answer there is no majority, although two of the three that work are left")
    finally:
        other.thaw()
    until("the majority is back", lambda: (w := north.must("GET", "/cluster")).get("data", w)["quorum"], 120, 1)
    until("web runs once", lambda: len(where(WEB, north, south, spare)) == 1, 180, 1)
    time.sleep(30)


def rebuilt(north, south, east, spare, nas):
    """A new cluster without the dead node, with the machines running all the time."""
    x = next(o for o in (north, south) if where(WEB, o))
    pid = x.sh(PID).strip()
    x.must("DELETE", f"/ha/machines/{WEB}")
    until("nobody protects anything", lambda: not ha(north)["machines"], 60)
    for o in (north, south, spare):
        modules_off(o, "ha", "cluster")
    aside(north, south, spare)
    check(x.sh(PID).strip() == pid, "the machine ran all the time, and is the same process")
    north.all.cluster(north, south, spare)
    s = north.must("GET", "/cluster")
    say("the new cluster:", json.dumps(s)[:1200])
    for o in (north, south, spare):
        for p in o.must("GET", "/nodes")["nodes"]:
            if p["name"] == "east":
                o.must("DELETE", f"/nodes/{p['fingerprint']}")
    north.all.pair(north, south, spare)
    if "nas" not in json.dumps(spare.must("GET", "/storage")):
        spare.must("POST", "/shares", {"name": "nas", "kind": "nfs", "server": nas.ip, "folder": "/srv/oxhive/nas", "safe_writes": "yes"})
    protect(x, WEB)
    settle(north, south, spare)
    check(x.sh(PID).strip() == pid, "web is protected in the new cluster, and is still the same process:", json.dumps(record(x))[:600])
    members[:] = [north, south, spare]
    # Whoever repairs the dead one and switches it on again.
    east.start()
    time.sleep(90)
    check(len(where(WEB, north, south, east, spare)) == 1, "the dead one comes back with what it knew of the old cluster, and web runs once:", where(WEB, north, south, east, spare))
    say("what it says:", json.dumps(east.api("GET", "/ha"))[:1200])
    x.cut_power()
    began = time.time()
    until("it runs elsewhere", lambda: where(WEB, *(o for o in (north, south, spare) if o is not x)), 120, 0.3)
    say(f"and the new cluster protects it: {time.time() - began:.0f} s after its node lost its power")
    check(not where(WEB, east), "and not in the one that is not in it")
    x.start()
    settle(north, south, spare)
    east.cut_power()


def cluster(north, south, east, spare, nas):
    """Two of three for ever: whoever is left had web, and has no majority."""
    those = list(members)
    settle(*those)
    left = next(o for o in those if where(WEB, o))
    began = time.time()
    for o in those:
        if o is not left:
            o.cut_power()
    until("web is stopped", lambda: not where(WEB, left), 60, 0.3)
    say(f"{left.name} is alone, and web stops after {time.time() - began:.0f} s")
    time.sleep(20)
    s, v = left.task("POST", f"/vms/{WEB}/power/start")
    check((s != 202 or v["state"] != "ok") and not where(WEB, left), "nobody can start it there without a majority:", s, str(v)[:400])
    s, v = left.api("DELETE", f"/ha/machines/{WEB}")
    check(s >= 400, "and nobody can take its protection away without a majority:", s, v)
    # Its disk is in the network drive, and nobody else is on. This also serves in a node that never had the machine.
    file = file_of(left, "/var/lib/oxhive-shares/at/nas", "web-0-")
    say(left.sh(f"runuser -u oxhive -- qemu-img check -U {file}"))
    left.sh(f"runuser -u oxhive -- cp {file} {DATA}/import/web.qcow2", 300)
    s, v = left.task("POST", "/imports/web.qcow2", {"id": 300, "name": "web-rescued", "cores": 1, "memory_mib": 64, "bus": "virtio"}, 300)
    check(s == 202 and v["state"] == "ok", "its disk is imported as another machine:", v)
    left.must("POST", "/vms/300/power/start")
    time.sleep(5)
    check(running(left, 300) == 1 and marked(left, file_of(left, f"{DATA}/vms/300", "")), "it runs with all that was in the disk")
    left.must("POST", "/vms/300/power/stop")
    # Or without the cluster, which is no more.
    modules_off(left, "ha", "cluster")
    aside(left)
    left.must("POST", f"/vms/{WEB}/power/start")
    time.sleep(3)
    check(len(where(WEB, left)) == 1 and marked(left, file), "without the old cluster it starts by hand, with its disk")


def settings(north, south, east, spare, nas):
    """The settings of a node, kept apart and brought to a clean one."""
    old, new = S["first"], S["second"]
    old.must("POST", "/users", {"name": "ana", "password": "a password of ana 1", "access": {"role": "viewer", "vms": None}})
    old.must("POST", "/vms", {"id": 210, "settings": {"name": "there", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    print1 = old.must("GET", "/nodes")["fingerprint"]
    old.sh(f"systemctl stop oxhive; {KEEP}", 120)
    say("what is kept:", old.sh("ls -lh /root/node-settings.tgz; tar tzf /root/node-settings.tgz | grep -v '/$'").replace("\n", " | ")[:2500])
    old.get("/root/node-settings.tgz", f"{S.work}/node-settings.tgz")
    new.put(f"{S.work}/node-settings.tgz", "/root/node-settings.tgz")
    new.sh(BRING, 120)
    new.password, new.cookie = old.password, None
    until("the page of the clean one", lambda: new.api("GET", "/modules")[0] == 200, 180)
    check("ana" in json.dumps(new.must("GET", "/users")), "the clean node has the users of the lost one")
    check(new.must("GET", "/nodes")["fingerprint"] == print1, "and is the same node for the others")
    check(not new.must("GET", "/vms"), "and none of its machines: they come from their backups")
    new.sh("systemctl stop oxhive")
    old.sh("systemctl start oxhive")
    until("the page of the first", lambda: old.api("GET", "/modules")[0] == 200, 120)
    old.must("DELETE", "/vms/210")


def drive(north, south, east, spare, nas):
    """The drive of the system dies and the one of the data is well: it goes to another computer."""
    old, new = S["first"], S["second"]
    old.sh("""systemctl stop oxhive; mkfs.ext4 -q /dev/disk/by-id/virtio-data; mount /dev/disk/by-id/virtio-data /mnt; cp -a /var/lib/oxhive/. /mnt/; umount /mnt
        echo '/dev/disk/by-id/virtio-data /var/lib/oxhive ext4 defaults 0 2' >>/etc/fstab; mount /var/lib/oxhive; systemctl start oxhive""", 200)
    until("the page of the first", lambda: old.api("GET", "/modules")[0] == 200, 120)
    old.must("POST", "/vms", {"id": 200, "settings": {"name": "here", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    mark(old, file_of(old, f"{DATA}/vms/200", ""))
    old.must("POST", "/vms/200/power/start")
    print1 = old.must("GET", "/nodes")["fingerprint"]
    time.sleep(8)
    old.cut_power()
    # The drive is put in another computer. Here it was in it from the beginning, and nobody had looked at it.
    say("user numbers:", new.sh("id -u oxhive"))
    new.sh("""systemctl stop oxhive; mv /var/lib/oxhive /var/lib/oxhive.empty; mkdir /var/lib/oxhive
        echo '/dev/disk/by-id/virtio-old /var/lib/oxhive ext4 defaults 0 2' >>/etc/fstab
        blockdev --flushbufs /dev/disk/by-id/virtio-old; e2fsck -p /dev/disk/by-id/virtio-old || test $? = 1
        systemctl daemon-reload; mount /var/lib/oxhive; chown -R oxhive:oxhive /var/lib/oxhive; systemctl start oxhive""", 200)
    new.password, new.cookie = old.password, None
    until("the page of the second", lambda: new.api("GET", "/modules")[0] == 200, 180)
    v = new.must("GET", "/vms/200")
    check(v["settings"]["name"] == "here", "another computer with that drive has its machines:", v["status"])
    if v["status"] != "running":
        new.must("POST", "/vms/200/power/start")
    time.sleep(3)
    check(running(new, 200) == 1 and marked(new, file_of(new, f"{DATA}/vms/200", "")), "and it runs with its data")
    check(new.must("GET", "/nodes")["fingerprint"] == print1, "and for the other nodes it is the same node")


def password(north, south, east, spare, nas):
    """With the command of the chapter, and the machines running."""
    x = next(o for o in (S["second"], north, south) if o.on)
    count = x.sh("pgrep -c -f '^[^ ]*qemu-system' || true").strip()
    say(x.sh("systemctl stop oxhive; echo 'another good password 7' | sudo -u oxhive /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor 2>&1; systemctl start oxhive"))
    old, x.password, x.cookie = x.password, "another good password 7", None
    until("the page, with the new password", lambda: x.api("GET", "/modules")[0] == 200, 120)
    check(x._call("POST", "/login", {"user": "admin", "password": old}, 30)[0] == 401, "with the new password there is a way in, and with the old one there is not")
    x._call("POST", "/login", {"user": "admin", "password": x.password}, 30)
    check(x.sh("pgrep -c -f '^[^ ]*qemu-system' || true").strip() == count, "the machines went on:", count)


def keys(north, south, east, spare, nas):
    """The paper is lost and the passphrase is not, the opposite, and both."""
    has = lambda: next((o for o in (north, south) if o.on), None)
    if not has():
        north.start()
        until("the page of north", lambda: north.api("GET", "/modules")[0] == 200, 180)
    x = has()
    file = "--key-file /etc/oxhive/backups.key"
    x.sh("install -d -o oxhive -g oxhive /run/keys-of-trial")
    x.sh(f"{BACKUP} {file} recovery-key --recovery-file /run/keys-of-trial/new")
    x.sh("install -o oxhive -m 400 /root/recovery /run/keys-of-trial/old")
    check(x.run(f"{BACKUP} --key-file /run/keys-of-trial/new list")[0] == 0, "with the passphrase, another recovery key is made, and it opens the backups")
    code, said = x.run(f"{BACKUP} --key-file /run/keys-of-trial/old list")
    check(code != 0, "the lost one no longer does:", said.strip())
    x.sh("printf 'another long passphrase' | install -o oxhive -m 400 /dev/stdin /run/keys-of-trial/phrase")
    x.sh(f"{BACKUP} --key-file /run/keys-of-trial/new passphrase /run/keys-of-trial/phrase")
    check(x.run(f"{BACKUP} --key-file /run/keys-of-trial/phrase list")[0] == 0, "with the paper, another passphrase is made, and it opens the backups")
    x.sh("systemctl stop oxhive; install -o oxhive -g oxhive -m 400 /run/keys-of-trial/phrase /etc/oxhive/backups.key; systemctl start oxhive")
    until("the page", lambda: x.api("GET", "/modules")[0] == 200, 120)
    check(x.must("GET", "/backups")["items"], "and the server, with the new passphrase in its file, shows them")
    x.sh("printf 'nobody knows this one' | install -o oxhive -m 400 /dev/stdin /run/keys-of-trial/wrong")
    code, said = x.run(f"{BACKUP} --key-file /run/keys-of-trial/wrong list")
    check(code != 0, "without either, nobody opens them:", said.strip())


PARTS = [node, added, rebuilt, cluster, settings, drive, password, keys]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    # The second computer has the drive of the first one connected all the time, because it cannot be put in while it runs. It does not look at it
    # until the first one has no power.
    drives = {"first": [Disk("8G", name="data")]}
    borrowed = {"second": ["-drive", f"file={os.path.abspath(A.work)}/first/data.raw,format=raw,if=none,id=old,file.locking=off", "-device", "virtio-blk-pci,drive=old,serial=old"]}
    try:
        with Servers(["north", "south", "east", "spare", "nas", "first", "second"], image=A.image, disks=drives, qemu=borrowed, memory={"nas": 1024, "first": 1536, "second": 1536, None: 2048}, cpus={None: 2, "nas": 1, "first": 1, "second": 1}, work=A.work, root_forgets=0.5) as S:
            north, south, east, spare, nas, first, second = S
            S.install(A.deb, on=[north, south, east, spare, first, second])
            S.need("python3", "pgrep", "qemu-io", "qemu-img", "e2fsck", "runuser", on=[north, south, east, spare, first, second])
            S.cluster(north, south, east)
            members[:] = [north, south, east]
            S.pair(north, south, east)
            S.nfs(nas, on=[north, south, east])
            nas.sh("mkdir -p /srv/backups && chown $(stat -c %u /srv/oxhive/nas) /srv/backups && echo '/srv/backups " + NET + ".0/24(rw,sync,no_subtree_check)' >>/etc/exports && exportfs -ra")
            for o in (north, south, east):
                if o is north:
                    backups_there(o, nas)
                    o.sh("systemctl stop oxhive")
                    o.sh(f"install -d -o oxhive -g oxhive /run/first-key; {BACKUP} --key-file /etc/oxhive/backups.key init --recovery-file /run/first-key/paper; cp /run/first-key/paper /root/recovery; systemctl start oxhive")
                    until("the page of north", lambda: o.api("GET", "/modules")[0] == 200, 120)
                else:
                    backups_there(o, nas)
                    o.sh("cat >/root/recovery", input=north.sh("cat /root/recovery"))
            S.wait_cluster(north, south, east)
            small_machine(north, WEB, "web", start=False)
            mark(north, file_of(north, "/var/lib/oxhive-shares/at/nas", "web-0-"))
            north.must("POST", f"/vms/{WEB}/power/start")
            protect(north, WEB)
            settle(north, south, east)
            for part in PARTS:
                if part.__name__ not in only:
                    continue
                say(f"== {part.__name__}")
                try:
                    part(north, south, east, spare, nas)
                except Exception:
                    broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                    say("BROKE", broke[-1])
    except (Exception, SystemExit):
        broke.append(f"what the parts need was not ready, or the servers did not end: {traceback.format_exc()}")
        say("BROKE", broke[-1])
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
