#!/usr/bin/env python3
"""The chapter "Disasters" of the guide, each one provoked: a node that does not come back and another in its place, two of three that do not come
back, a system drive that dies with the data on another, the settings of a node that were only in it, a lost password and lost keys.

    sudo packaging/trial/disasters.py --deb FILE --image DEBIAN [--only node,cluster,...] [--rehearse]

Separate servers of servers.py: three with high availability, one to take the place of another, and one with their network drive and their
backups. It ends with 1 if something was not as the chapter says (FAIL), and with 2 if the trial itself broke and proves nothing (BROKE)."""
import json, os, secrets, subprocess, sys, time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import NET, Disk, Failed, Servers, Trial, check, pace, protect, rest, running, runs_again, say, small_machine, until

DATA, KEY = "/var/lib/oxhive", "a long passphrase of the trial"
WEB, LONE, KEPT, SHOP, STAYS, MORE = 100, 101, 102, 103, 120, (121, 122, 123)
members = []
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


def unprotect(x, id):
    """And until its node knows that nobody else may start it, which takes some seconds: before that it cannot be moved by hand."""
    x.must("DELETE", f"/ha/machines/{id}")
    began = time.time()
    until(f"{id} is free in {x.name}", lambda: x.must("GET", "/ha")["here"][str(id)]["marked"] is False, 60, 0.2)
    say(f"{x.name} lets {id} go {time.time() - began:.1f} s after its protection is taken away")


def put_back(*alive, off=()):
    """What a part needs, when the one before did not get to its end: these nodes on, those off, and web protected and running in one that is on."""
    for o in alive:
        if not o.on:
            o.start()
            until(f"the page of {o.name}", lambda: o.api("GET", "/modules")[0] == 200, 180)
    there = [o for o in (*alive, *off) if o.on]
    x = until("web runs", lambda: next((o for o in there if where(WEB, o)), None), 200, 1)
    if not record(alive[0]):
        say("web was not protected: the part before did not get to its end")
        protect(x, WEB)
        until("web has somewhere to go", lambda: (m := record(alive[0])) and m["could_start_on"], 200, 1)
    for o in off:
        if o.on:
            say(f"{o.name} was on: the part before did not get to its end")
            o.cut_power()
    runs_again(WEB, *alive, since=time.time())


# ---- The parts ----

# What Samba needs to notice soon that a client is gone, also when something was on its way to it.
NOTICES = "TCP_NODELAY SO_KEEPALIVE TCP_KEEPIDLE=10 TCP_KEEPINTVL=5 TCP_KEEPCNT=4 TCP_USER_TIMEOUT=30000"


def samba(nas, options=None):
    """As its package leaves it, with one shared folder. Nobody has a disk open there when this restarts it."""
    line = f"socket options = {options}\n" if options else ""
    nas.sh("cat >/etc/samba/smb.conf && testparm -s >/dev/null && systemctl restart smbd", 60,
           input=f"[global]\nserver role = standalone server\nserver min protocol = SMB3\n{line}[files]\npath = /srv/files\nread only = no\nvalid users = files\n")
    until("Samba answers", lambda: ":445 " in nas.sh("ss -ltn"), 30)


def held(nas, x):
    """What the server still has of that client: its connection, with what its kernel waits for, and the files."""
    return nas.sh(f"ss -Htno state all '( sport = :445 ) and dst {x.ip}'; echo files open: $(smbstatus -L 2>/dev/null | grep -c shop-)").replace("\n", " | ")


def without_power(nas, how, limit, *three):
    """The node of a protected machine whose disk is in a folder of SMB loses its power. In seconds, when it runs in another, or nothing if it did not in
    that time. Then the node comes back."""
    x = next(o for o in three if where(SHOP, o))
    others = [o for o in three if o is not x]
    say(f"Samba {how}, before the cut:", held(nas, x))
    x.cut_power()
    began, took = time.time(), None
    say("what was not flushed:", x.root.lost())
    for part in sorted({min(limit, 60), min(limit, 330), limit}):
        try:
            y, took = runs_again(SHOP, *others, since=began, limit=max(1, began + part - time.time()))
            break
        except Failed as e:
            say(f"after {time.time() - began:.0f} s it does not run:", e)
            say("  the cluster says:", json.dumps(record(others[0], SHOP))[:900])
            say("  its server still has:", held(nas, x))
    if took is None:
        say(f"Samba {how}: in {limit:.0f} s it did not start in another node")
    else:
        say(f"Samba {how}: it runs in {y.name} {took:.0f} s after {x.name} lost its power")
        say("  its server still has:", held(nas, x))
        check(marked(y, y.shop), "with what was in its disk")
    x.start()
    until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200, 180)
    since = time.time()
    y, after = runs_again(SHOP, *three, since=since, limit=300)
    if took is None:
        say(f"  with {x.name} on again, it runs in {y.name}, {after:.0f} s after its page answers")
    rest(30, 8)
    check(len(where(SHOP, *three)) == 1, f"{x.name} is back, and it runs once:", where(SHOP, *three))
    settle(*three)
    return took


def smb(north, south, east, spare, nas):
    """How long a machine is off when its disk is in a folder of SMB and its node loses its power: Samba keeps what the dead node had open until it
    notices that nobody is there. As Samba comes, and told to look."""
    three = (north, south, east)
    word = secrets.token_urlsafe(18)
    nas.packages("samba")
    nas.sh("useradd -M -s /usr/sbin/nologin files; install -d -o files -g files /srv/files; smbpasswd -s -a files", input=f"{word}\n{word}\n")
    samba(nas)
    for o in three:
        o.must("POST", "/shares", {"name": "files", "kind": "smb", "server": nas.ip, "folder": "files", "user": "files", "password": word, "safe_writes": "yes"})
    say("mounted:", north.sh("grep ' cifs ' /proc/self/mountinfo"))
    small_machine(north, SHOP, "shop", location="files", start=False)
    (disk,) = north.must("GET", f"/vms/{SHOP}")["disks"]
    for o in three:
        o.shop = f"/var/lib/oxhive-shares/at/files/oxhive-disks/{disk['place']['file']}"
    mark(north, north.shop)

    def begin(x, look=False):
        x.must("POST", f"/vms/{SHOP}/power/start")
        if look:
            # Not before the first cut: asking makes the server speak with the node, and that changes what it knows of it.
            code, said = next(o for o in three if o is not x).run(f"cd / && runuser -u oxhive -- qemu-io -f qcow2 -c 'read 0 512' {x.shop} 2>&1")
            check("lock" in said, "its disk is locked for the other nodes:", code, said.strip()[-300:])
        protect(x, SHOP)
        until("it has somewhere to go", lambda: (m := record(x, SHOP)) and m["could_start_on"], 200, 1)

    begin(north)
    # As it comes, Linux looks at a quiet connection after two hours. What is on its way to the dead node ends it before, if there is something.
    without_power(nas, "as it comes", pace(2400, 40), *three)
    x = next(o for o in three if where(SHOP, o))
    unprotect(x, SHOP)
    x.must("POST", f"/vms/{SHOP}/power/stop")
    until("it is off", lambda: not where(SHOP, x), 60)
    samba(nas, NOTICES)
    until("the drive is there again", lambda: all(o.run(f"cd / && runuser -u oxhive -- test -r {o.shop}", 20)[0] == 0 for o in three), 120, 1)
    begin(x, look=True)
    unknown = nas.run("grep -rhi 'unknown socket option' /var/log/samba")[1].strip()
    if unknown:
        raise RuntimeError(f"Samba does not know what it was told: {unknown}")
    took = without_power(nas, "told to look", 300, *three)
    check(took is not None, "with Samba told to look, it starts in another node by itself")
    x = next(o for o in three if where(SHOP, o))
    unprotect(x, SHOP)
    x.must("POST", f"/vms/{SHOP}/power/stop")
    until("it is off", lambda: not where(SHOP, x), 60)
    x.must("DELETE", f"/vms/{SHOP}")


def node(north, south, east, spare, nas):
    """east dies for ever. web goes on elsewhere; what only east had comes from its backup."""
    three = (north, south, east)
    x = next(o for o in three if where(WEB, o))
    if x is not east:
        status, v = x.api("POST", f"/vms/{WEB}/migrate", {"node": east.must("GET", "/nodes")["fingerprint"]})
        check(status == 409 and "remove its protection first" in str(v), "a protected machine is not moved by hand, and that is said at once:", status, v)
        unprotect(x, WEB)
        x.must("POST", f"/vms/{WEB}/migrate", {"node": east.must("GET", "/nodes")["fingerprint"]}, 400)
        protect(east, WEB)
        settle(*three)
    east.must("POST", "/vms", {"id": LONE, "settings": {"name": "lone", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    mark(east, file_of(east, f"{DATA}/vms/{LONE}", ""))
    east.must("POST", f"/vms/{LONE}/power/start")
    east.must("POST", f"/vms/{LONE}/backups", None, 300)
    east.cut_power()
    began = time.time()
    y, took = runs_again(WEB, north, south, since=began)
    say(f"east is gone: web runs in {y} after {took:.0f} s")
    rest(20, 4)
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
    put_back(north, south, off=[east])
    line = until("an invitation", lambda: north.sh(f"{CLUSTER} invite 2>/dev/null").split()[-1], 60)
    say(spare.sh(f"{CLUSTER} join - --name spare --address {spare.ip}:8700 --memory-mib {spare.memory}", 90, input=line + "\n"))
    spare.add_module("cluster")
    rest(60, 8)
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
    rest(30, 5)


def state(x):
    v = x.must("GET", "/cluster")
    return v.get("data", v)


def leaves(x):
    """Whether this version can take a node out of the cluster."""
    (first, *_) = state(x)["nodes"]
    return x.api("GET", f"/cluster/nodes/{first['id']}/removal")[0] == 200


def press(x, *what):
    r = subprocess.run(["node", f"{HERE}/disasters.mjs", *what], env=os.environ | {"PAGE": x.page(), "PASSWORD": x.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    say(r.stdout.strip()[-2500:])
    check(r.returncode == 0, f"in the page of {x.name}:", *what)


def knows(x):
    """That it was taken out: when it knows, and what its page says."""
    v = until(f"{x.name} knows that it was taken out", lambda: state(x).get("removed"), 180, 1)
    say(f"{x.name} was told:", v)
    press(x, "out")
    x.api("POST", f"/vms/{WEB}/power/start")
    rest(40, 6)
    check(not where(WEB, x), "it does not start what was protected, not even when somebody asks")


def equipped(x, *others, nas):
    """With high availability, paired with the others, and with the shared location."""
    x.add_module("ha")
    x.all.pair(x, *others)
    if "nas" not in json.dumps(x.must("GET", "/storage")):
        x.must("POST", "/shares", {"name": "nas", "kind": "nfs", "server": nas.ip, "folder": "/srv/oxhive/nas", "safe_writes": "yes"})


def taken_out(north, south, east, spare, nas):
    """The way of the chapter, where the version has it: the dead one is removed in the page, and the new one stays in its place."""
    if not leaves(north):
        say("SKIPPED", "this version does not take a node out of the cluster")
        return
    put_back(north, south, off=[east])
    if state(north)["voters"] != 4:
        raise RuntimeError("it needs the new node of the part `added`, which did not get in")
    x = next(o for o in (north, south) if where(WEB, o))
    pid = x.sh(PID).strip()
    three = {n["name"]: n["id"] for n in state(north)["nodes"]}
    status, v = north.api("GET", f"/cluster/nodes/{three['south']}/removal")
    say("what it says of one that answers, with another one dead:", status, v)
    press(north, "remove", "east")
    c = until("the dead one does not count", lambda: (c := state(north))["voters"] == 3 and "east" not in [n["name"] for n in c["nodes"]] and c, 60, 1)
    check(c["quorum"] and c["failures_tolerated"] == 1, "three vote, and one can fail:", {k: c.get(k) for k in ("voters", "failures_tolerated", "missing", "gone", "warnings")})
    equipped(spare, north, south, nas=nas)
    members[:] = [north, south, spare]
    settle(*members)
    check(x.sh(PID).strip() == pid, "the machine ran all the time, and is the same process")
    # Whoever repairs the dead one and switches it on again.
    east.start()
    knows(east)
    check(len(where(WEB, *members)) == 1, "and web runs once, where it was")
    x.cut_power()
    began = time.time()
    others = [o for o in members if o is not x]
    _, took = runs_again(WEB, *others, since=began)
    say(f"with the new one in its place, web runs {took:.0f} s after its node lost its power")
    x.start()
    settle(*members)
    # With the command, without a page. It is off when it is taken out, so that it does not have to be emptied.
    out = next(o for o in members if not where(WEB, o) and o is not north)
    by = next(o for o in members if o is not out)
    out.cut_power()
    until("it is missed", lambda: out.name in (state(by).get("missing") or []), 90, 1)
    code, said = by.run(f"{CLUSTER} remove {out.name}", 30, input="another\n")
    check(code != 0 and "nothing was changed" in said, "without its name nothing is done:", said.strip())
    say(by.sh(f"{CLUSTER} remove {out.name}", 30, input=f"{out.name}\n"))
    until("two vote", lambda: state(by)["voters"] == 2, 60, 1)
    out.start()
    knows(out)
    comes_in(out, by)
    settle(*members)
    check(True, "and it comes in again as a new one")
    east.cut_power()


def emptied(north, south, east, spare, nas):
    """A node that works and leaves: its page empties it first. Once it is cancelled, and once it goes to the end."""
    if not leaves(north):
        say("SKIPPED", "this version does not take a node out of the cluster")
        return
    those = list(members)
    put_back(*those)
    if (n := state(those[0])["voters"]) != len(those):
        raise RuntimeError(f"it needs a cluster of {len(those)}, and {n} vote: a part before did not get to its end")
    settle(*those)
    fine = lambda: len(m := [m for m in ha(those[0])["machines"] if m["id"] in (WEB, *MORE)]) == 4 and all(k["could_start_on"] for k in m) and all(len(where(i, *those)) == 1 for i in (WEB, *MORE))
    planned = lambda x: (r := x.api("POST", "/cluster/leave/plan"))[0] == 200 and not r[1]["plan"]["blockers"] and not r[1]["plan"].get("undecided") and r[1]["plan"]
    x = next(o for o in those if where(WEB, o))
    # They go one at a time, so with four of them there is time to change one's mind.
    for i in MORE:
        small_machine(x, i, f"more-{i}")
        protect(x, i)
    until("the four could go elsewhere", fine, 300, 1)
    until("there is a plan", lambda: planned(x), 180, 2)
    press(x, "cancel", x.name)
    rest(40, 6)
    c = state(those[0])
    check(c["voters"] == len(those) and x.name in [n["name"] for n in c["nodes"]] and not state(x).get("removed"), "cancelled, it stays in the cluster:", {i: where(i, *those) for i in (WEB, *MORE)})
    check(not ha(x)["maintenance"], "and it is no longer being emptied:", ha(x)["maintenance"])
    until("the four could go elsewhere", fine, 300, 1)

    x = next(o for o in those if where(WEB, o))
    others = [o for o in those if o is not x]
    small_machine(x, STAYS, "stays")
    of = f"pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{STAYS}( |$)' | head -1"
    pid = x.sh(of).strip()
    until("there is a plan", lambda: planned(x), 180, 2)
    began = time.time()
    # The browser is closed as soon as it has been asked for.
    press(x, "leave", x.name)
    c = until("it is out", lambda: (c := state(others[0]))["voters"] == 2 and x.name not in [n["name"] for n in c["nodes"]] and c, 400, 1)
    say(f"{x.name} is emptied and out {time.time() - began:.0f} s after its page was opened, and the others say:", {k: c.get(k) for k in ("voters", "failures_tolerated", "gone", "warnings")})
    check(all(len(where(i, *others)) == 1 and not where(i, x) for i in (WEB, *MORE)), "what was protected runs once, in the others:", {i: where(i, *those) for i in (WEB, *MORE)})
    check(pid and x.sh(of).strip() == pid, "and the one that nobody protects goes on in it, the same process")
    knows(x)
    comes_in(x, others[0])
    settle(*those)
    check(x.sh(of).strip() == pid, "it comes in again as a new one, and that machine has not noticed")
    x.must("POST", f"/vms/{STAYS}/power/stop")
    x.must("DELETE", f"/vms/{STAYS}")
    for i in MORE:
        o = next(o for o in those if where(i, o))
        unprotect(o, i)
        o.must("POST", f"/vms/{i}/power/stop")
        o.must("DELETE", f"/vms/{i}")


def comes_in(x, by):
    line = until("an invitation", lambda: by.sh(f"{CLUSTER} invite 2>/dev/null").split()[-1], 60)
    x.sh("systemctl stop oxhive", 90)
    x.sh(f"{CLUSTER} join - --name {x.name} --address {x.ip}:8700 --memory-mib {x.memory}", 90, input=line + "\n")
    x.sh("systemctl start oxhive")
    until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200, 120)


def alone(left, *lost):
    """Two of three for ever, with the command of the chapter. The ones that were lost come back later."""
    names = " ".join(o.name for o in lost)
    left.sh("systemctl stop oxhive", 90)
    for wrong in ("\n", f"{lost[0].name}\n", f"{names}\nyes\n"):
        code, said = left.run(f"{CLUSTER} go-on-alone", 30, input=wrong)
        check(code != 0 and "nothing was changed" in said, "it does not go on with", repr(wrong), said.strip()[-120:])
    say(left.sh(f"{CLUSTER} go-on-alone", 30, input=f"{names}\nthe others are switched off\n"))
    left.sh("systemctl start oxhive")
    began = time.time()
    _, took = runs_again(WEB, left, since=began, limit=400)
    say(f"{left.name} goes on alone, and web runs {took:.0f} s after its service was started")
    left.all.start(*lost)
    for o in lost:
        knows(o)
        comes_in(o, left)
    settle(left, *lost)
    check(len(where(WEB, left, *lost)) == 1, "with the others in again as new ones, web runs once and has somewhere to go")
    left.all.cut_power(*lost)


def rebuilt(north, south, east, spare, nas):
    """A new cluster without the dead node, with the machines running all the time: what there was before the order that removes a node."""
    if leaves(north):
        say("SKIPPED", "this version takes the node out")
        return
    put_back(north, south, off=[east])
    x = next(o for o in (north, south) if where(WEB, o))
    pid = x.sh(PID).strip()
    unprotect(x, WEB)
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
    rest(90, 20)
    check(len(where(WEB, north, south, east, spare)) == 1, "the dead one comes back with what it knew of the old cluster, and web runs once:", where(WEB, north, south, east, spare))
    say("what it says:", json.dumps(east.api("GET", "/ha"))[:1200])
    x.cut_power()
    began = time.time()
    _, took = runs_again(WEB, *(o for o in (north, south, spare) if o is not x), since=began)
    say(f"and the new cluster protects it: {took:.0f} s after its node lost its power")
    check(not where(WEB, east), "and not in the one that is not in it")
    x.start()
    settle(north, south, spare)
    east.cut_power()


def cluster(north, south, east, spare, nas):
    """Two of three for ever: whoever is left had web, and has no majority."""
    those = list(members)
    put_back(*those)
    if (n := state(those[0])["voters"]) != len(those):
        raise RuntimeError(f"it needs a cluster of {len(those)}, and {n} vote: a part before did not get to its end")
    settle(*those)
    left = next(o for o in those if where(WEB, o))
    began = time.time()
    for o in those:
        if o is not left:
            o.cut_power()
    until("web is stopped", lambda: not where(WEB, left), 60, 0.3)
    say(f"{left.name} is alone, and web stops after {time.time() - began:.0f} s")
    rest(20, 4)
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
    # As the chapter says, where the version has it.
    if "go-on-alone" in left.run(f"{CLUSTER} --help")[1]:
        alone(left, *(o for o in those if o is not left))
        return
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
    # One of its own, so that it does not depend on what the parts before left there.
    x.must("POST", "/vms", {"id": KEPT, "settings": {"name": "kept", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    x.must("POST", f"/vms/{KEPT}/backups", None, 300)
    shown = lambda v: not v.get("error") and any(b["name"] == "kept" for b in v["items"])
    check(shown(v := x.must("GET", "/backups")), "the server shows its backup before anything changes:", str(v)[:300])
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
    check(shown(v := x.must("GET", "/backups")), "and the server, with the new passphrase in its file and once restarted, shows it:", str(v)[:300])
    x.sh("printf 'nobody knows this one' | install -o oxhive -m 400 /dev/stdin /run/keys-of-trial/wrong")
    code, said = x.run(f"{BACKUP} --key-file /run/keys-of-trial/wrong list")
    check(code != 0, "without either, nobody opens them:", said.strip())


# The one of SMB is first: it leaves the three nodes as they were.
PARTS = [smb, node, added, taken_out, rebuilt, emptied, cluster, settings, drive, password, keys]
# What each one finds: a dead node, and then the new one that came in.
NEEDS = {added: [node], taken_out: [node, added], rebuilt: [node, added]}

if __name__ == "__main__":
    T = Trial(__doc__, PARTS, needs=NEEDS, minutes=25)
    # The second computer has the drive of the first one connected all the time, because it cannot be put in while it runs. It does not look at it
    # until the first one has no power.
    drives = {"first": [Disk("8G", name="data")]}
    borrowed = {"second": ["-drive", f"file={os.path.abspath(T.work)}/first/data.raw,format=raw,if=none,id=old,file.locking=off", "-device", "virtio-blk-pci,drive=old,serial=old"]}
    with T, Servers(["north", "south", "east", "spare", "nas", "first", "second"], image=T.image, disks=drives, qemu=borrowed, memory={"nas": 1024, "first": 1536, "second": 1536, None: 2048}, cpus={None: 2, "nas": 1, "first": 1, "second": 1}, work=T.work, root_forgets=0.5) as S:
        north, south, east, spare, nas, first, second = S
        S.install(T.deb, on=[north, south, east, spare, first, second])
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
        T.run(north, south, east, spare, nas)
    T.end()
