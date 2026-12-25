#!/usr/bin/env python3
"""The alerts of the chapter "Every day" of the guide that everyday.py and several.py do not cause, each one for real: it is seen in the page, it
arrives in the program of the chapter "Automation", and so does its end. Also adding a destination in the page, putting advice away, the prices and the summary of each Monday.

    sudo packaging/trial/alerts.py --deb FILE --image DEBIAN [--only missing,attack,...]

One server of servers.py, that is thrown away. Its clock is moved forward where the wait would be of hours. The drives that fail are one of NVMe of
QEMU and the one of the module scsi_debug: both answer as they are told. A kind of alert that this version does not have is told as SKIPPED.
It ends with 1 if Oxhive did not do what the chapter says (FAIL), and with 2 if the trial itself broke and proves nothing (BROKE)."""
import argparse, base64, glob, json, os, re, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import Failed, Servers, check, failed, say, until

DATA, HOOK = "/var/lib/oxhive", "/srv/hook"
DISK = "/dev/disk/by-id"
broke, skipped, later = [], [], []


def block(chapter, words):
    """The piece of the chapter that has this text in it, as whoever reads it would copy it."""
    (page,) = glob.glob(f"{HERE}/../../docs/guide/{chapter}-*.md")
    found = [m[1] for m in re.finditer(r"^ *```\w+\n(.*?)^ *```$", open(page).read(), re.S | re.M) if words in m[1]]
    if len(found) != 1:
        raise Failed(f"chapter {chapter} has {len(found)} pieces with {words!r}")
    return found[0]


def press(s, *what):
    """In the page of the server. What was read there."""
    r = subprocess.run(["node", f"{HERE}/alerts.mjs", *map(str, what)], env=os.environ | {"PAGE": s.page(), "PASSWORD": s.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "in the page:", *what, "" if r.returncode == 0 else "\n" + r.stdout[-3000:])
    for g in re.findall(r"^READ (.*)$", r.stdout, re.M):
        say("    ", str(json.loads(g)).replace("\n", " | ")[:1200])


# ---- What is told ----

def told(s):
    return s.sh(f"cat {HOOK}/out 2>/dev/null; true").splitlines()


def under_way(s):
    status, v = s.api("GET", "/alerts")
    return v["data"]["alerts"] if status == 200 and v.get("data") else []


class Alert:
    """One that has to come: its key, a part of its title, and how bad it is."""

    def __init__(self, s, key, title, severity="critical"):
        self.s, self.key, self.title, self.severity = s, key, title, severity
        self.before = len(told(s))

    def heard(self, status):
        return next((l for l in told(self.s)[self.before:] if l.startswith(f"{status} | {self.severity} | ") and self.title in l), None)

    def begins(self, limit, page=True):
        t = time.time()
        try:
            line = until(self.title, lambda: self.heard("started"), limit, 2)
        except Failed:
            check(False, f"{self.key}: no message of its beginning in {limit} s:", self.title, [a["title"] for a in under_way(self.s)], told(self.s)[self.before:])
            return False
        check(True, f"{self.key}: told {time.time() - t:.0f} s after it was caused:", line)
        if page:
            a = [a for a in under_way(self.s) if a["key"].startswith(self.key) and self.title in a["title"]]
            check(len(a) == 1, "and it is under way:", json.dumps(a)[:900])
            press(self.s, "begun", self.title)
        return True

    def ends(self, limit, page=True):
        t = time.time()
        try:
            line = until(self.title, lambda: self.heard("ended"), limit, 2)
        except Failed:
            check(False, f"{self.key}: no message of its end in {limit} s:", self.title, json.dumps(under_way(self.s))[:900], told(self.s)[self.before:])
            return
        check(True, f"{self.key}: its end was told {time.time() - t:.0f} s after it was mended:", line)
        if page:
            press(self.s, "ended", self.title)


def has(s, *rules):
    """Whether this version has these kinds of alert."""
    there = {r["name"] for r in s.must("GET", "/alerts")["data"]["rules"]}
    for r in rules:
        if r not in there:
            skipped.append(r)
            say("SKIPPED", f"this version has no alert of the kind {r}")
    return all(r in there for r in rules)


# ---- What is needed ----

def forward(s, hours):
    """The clock of the server, instead of waiting."""
    s.sh(f"date -s '+{hours * 60} minutes' >/dev/null")
    say("the clock is moved", hours, "h forward:", s.sh("date -u '+%F %T'").strip())


def make(s, id, name, memory=64, gib=1, **settings):
    s.must("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": memory, "networks": []} | settings, "disks": [{"size_gib": gib}]})
    return s.sh(f"find {DATA}/vms/{id} -name '*.qcow2'").strip()


def fill(s, disk, mib):
    """What does not compress, at the beginning of the disk of a machine that is off."""
    s.sh(f"head -c {mib}M /dev/urandom >/var/tmp/fill; chmod 644 /var/tmp/fill; runuser -u oxhive -- qemu-io -f qcow2 -c 'write -s /var/tmp/fill 0 {mib}M' {disk}; rm /var/tmp/fill", 300)


def copies(s, id, automatic=None):
    return sorted((b for b in s.must("GET", "/backups")["items"] if b["vm"] == id and automatic in (None, b["automatic"])), key=lambda b: b["created"])


def gone(s, *ids):
    for id in ids:
        s.task("POST", f"/vms/{id}/power/stop")
        for b in copies(s, id):
            s.task("DELETE", f"/backups/{b['id']}")
        s.task("DELETE", f"/vms/{id}")


def policy(s, hours):
    s.must("PUT", "/backups/policy", {"every_hours": hours, "keep": {"last": 7, "daily": 0, "weekly": 0, "monthly": 0, "yearly": 0}, "protect_days": None})


def page(s):
    until("the page", lambda: s.api("GET", "/modules")[0] == 200 and s.api("GET", "/alerts")[1]["state"] == "ok", 180)


def state(s, module):
    return next((m["state"] for m in s.must("GET", "/modules")["data"]["modules"] if m["name"] == module), None)


def kill(s, module):
    """Its service, again and again until the one that starts it gives up for a while."""
    seen, began = set(), time.time()
    while time.time() - began < 300:
        pid = s.sh(f"pgrep -f '^/usr/lib/oxhive/oxhive-{module} serve' | head -1 || true").strip()
        if pid and pid not in seen:
            seen.add(pid)
            s.run(f"kill -KILL {pid}")
            if len(seen) == 5:
                return say(f"oxhive-{module} was ended 5 times in {time.time() - began:.0f} s")
        time.sleep(0.2)
    raise RuntimeError(f"oxhive-{module} came back only {len(seen)} times")


# ---- The parts: backups ----

def missing(s):
    """A machine whose disk cannot be read has no backup, and nobody would look."""
    disk = make(s, 100, "late")
    fill(s, disk, 16)
    a = Alert(s, "backup:100", "Machine late has no recent backup", "warning")
    s.sh(f"chmod 000 {disk}")
    policy(s, 1)
    time.sleep(60)
    if copies(s, 100):
        raise RuntimeError("it was backed up without permission to read its disk")
    forward(s, 4)
    a.begins(400)
    s.sh(f"chmod 600 {disk}")
    s.must("POST", "/vms/100/backups", None, 300)
    a.ends(300)
    policy(s, None)
    gone(s, 100)


DOCUMENTS = r"""set -e; cd /var/tmp; rm -rf office.raw m; mkdir m
truncate -s 1G office.raw; echo 'start=2048, type=83' | sfdisk -q office.raw
l=$(losetup -fP --show office.raw); udevadm settle; mkfs.ext4 -q ${l}p1; mount ${l}p1 m; mkdir -p m/home/ana
for i in $(seq 60); do
  { if [ $((i % 2)) = 0 ]; then printf '%%PDF-1.7\n'; else printf 'PK\003\004'; fi; for n in $(seq 1500); do echo "line $n of document $i"; done; } >m/home/ana/paper-$i.$([ $((i % 2)) = 0 ] && echo pdf || echo docx)
done; sync; umount m; losetup -d $l"""
LOCKED = r"""set -e; cd /var/tmp; l=$(losetup -fP --show office.raw); udevadm settle; mount ${l}p1 m
for f in m/home/ana/*; do openssl enc -aes-256-ctr -pbkdf2 -pass pass:trial -nosalt -in $f -out $f.locked; rm $f; done
ls m/home/ana | head -3; sync; umount m; losetup -d $l"""
BACK = "qemu-img convert -O qcow2 /var/tmp/office.raw /var/tmp/office.qcow2 && cat /var/tmp/office.qcow2 >{0} && rm /var/tmp/office.qcow2"


def attack(s):
    """The documents of a machine are encrypted, as ransomware leaves them, between two automatic backups."""
    disk = make(s, 101, "office")
    s.sh(DOCUMENTS, 300)
    s.sh(BACK.format(disk), 120)
    a = Alert(s, "attack:101", "The last backup of machine office looks like an attack")
    policy(s, 1)
    forward(s, 2)
    until("the first automatic backup", lambda: copies(s, 101, True), 600, 3)
    say(s.sh(LOCKED, 300).strip().replace("\n", ", "))
    s.sh(BACK.format(disk), 120)
    forward(s, 2)
    until("the second automatic backup", lambda: len(copies(s, 101, True)) > 1, 600, 3)
    if a.begins(300):
        say("what was found:", json.dumps(s.must("GET", "/vms/101/looks"))[:1500])
        s.must("POST", "/vms/101/looks/accept")
        a.ends(300)
    policy(s, None)
    gone(s, 101)
    s.sh("rm -rf /var/tmp/office.raw /var/tmp/m")


def damaged(s):
    """A piece of a backup changes in its drive. It is known when it is verified."""
    disk = make(s, 102, "books")
    fill(s, disk, 32)
    s.sh("touch /var/tmp/mark; sleep 1")
    s.must("POST", "/vms/102/backups", None, 300)
    (old,) = copies(s, 102)
    piece = s.sh(f"find {DATA}/backups/chunks -type f -newer /var/tmp/mark -size +100k | head -1").strip()
    s.sh(f"test -n '{piece}'; printf 'spoiled' | dd of={piece} bs=1 seek=50000 conv=notrunc status=none")
    a = Alert(s, "backup:102", "Machine books has a damaged backup", "warning")
    say("verified:", s.task("POST", f"/backups/{old['id']}/verify"))
    a.begins(300)
    # As its text says: a new one, and the damaged one is deleted.
    s.must("POST", "/vms/102/backups", None, 300)
    new = copies(s, 102)[-1]
    v = s.must("POST", f"/backups/{new['id']}/verify", None, 300)
    check(new["id"] != old["id"] and v["state"] == "ok", "the new one is whole:", v)
    s.must("DELETE", f"/backups/{old['id']}")
    a.ends(300)
    gone(s, 102)


def store(s):
    """The record of one backup, and then the folder of all of them."""
    make(s, 103, "notes")
    s.must("POST", "/vms/103/backups", None, 300)
    (one,) = copies(s, 103)
    at = f"{DATA}/backups/backups/{one['id']}.json"
    a = Alert(s, "backup_store:records", "Some backups are unreadable", "warning")
    s.sh(f"cp -a {at} /var/tmp/record; echo spoiled >{at}")
    # One minute, or ten in the versions before.
    a.begins(900)
    s.sh(f"cat /var/tmp/record >{at}")
    a.ends(300)
    a = Alert(s, "backup_store:location", "The backups cannot be read", "warning")
    s.sh(f"chmod 000 {DATA}/backups")
    a.begins(900)
    s.sh(f"chmod 700 {DATA}/backups")
    a.ends(300)
    gone(s, 103)


# ---- Space, services and the log ----

def space(s):
    """A drive of its own that fills up, and that later is not there."""
    s.sh("""truncate -s 2G /var/tmp/small.raw; mkfs.ext4 -q -m 0 /var/tmp/small.raw; mkdir -p /srv/small; mount -o loop /var/tmp/small.raw /srv/small; chown oxhive /srv/small
        mkdir -p /etc/systemd/system/oxhive.service.d; printf '[Service]\\nReadWritePaths=-/srv/small\\n' >/etc/systemd/system/oxhive.service.d/small.conf; systemctl daemon-reload; systemctl restart oxhive""")
    page(s)
    s.must("POST", "/storage", {"name": "small", "path": "/srv/small"})
    a = Alert(s, "disk_space:location-small", "The drive of storage location small is running out of space")
    s.sh("runuser -u oxhive -- fallocate -l 1900M /srv/small/filler; df -h /srv/small")
    a.begins(600)
    s.sh("rm /srv/small/filler")
    a.ends(900)
    a = Alert(s, "disk_space:location-small", "The drive of storage location small is not available")
    # As a server that starts without that drive.
    s.sh("systemctl stop oxhive; umount /srv/small; systemctl start oxhive", 120)
    page(s)
    a.begins(600)
    s.sh("systemctl stop oxhive; mount -o loop /var/tmp/small.raw /srv/small; systemctl start oxhive", 120)
    page(s)
    a.ends(900)


def module(s):
    """A service that ends again and again."""
    a = Alert(s, "module:advice", "Module advice keeps failing", "warning")
    kill(s, "advice")
    say("it is now", state(s, "advice"))
    a.begins(300)
    until("it is started again, some minutes later", lambda: state(s, "advice") == "running", 500, 3)
    a.ends(1500)


def audit(s):
    """The drive of the log of what is done is full."""
    folder = f"{DATA}/audit"
    make(s, 104, "kept")
    s.sh(f"""test -d {folder}; systemctl stop oxhive; truncate -s 16M /var/tmp/audit.raw; mkfs.ext4 -q -m 0 /var/tmp/audit.raw
        mv {folder} {folder}.before; mkdir {folder}; mount -o loop /var/tmp/audit.raw {folder}; cp -a {folder}.before/. {folder}/; chown oxhive:oxhive {folder}; chmod 700 {folder}; systemctl start oxhive""", 120)
    page(s)
    a = Alert(s, "audit:log", "The audit log cannot be written")
    s.run(f"dd if=/dev/zero of={folder}/filler bs=4k; sync; df {folder}")

    def written():
        s.api("PUT", "/vms/104", s.must("GET", "/vms/104")["settings"] | {"note": f"at {time.time()}"})
    for _ in range(60):
        written()
    if a.begins(300):
        code, v = s.task("DELETE", "/vms/104")
        check(code >= 400 or code == 202 and v["state"] != "ok", "meanwhile nothing is deleted:", code, v)
    s.sh(f"rm {folder}/filler")
    written()
    a.ends(300)
    s.sh(f"systemctl stop oxhive; cp -a {folder}/. {folder}.before/; umount {folder}; rmdir {folder}; mv {folder}.before {folder}; systemctl start oxhive", 120)
    page(s)
    check(s.task("DELETE", "/vms/104")[1]["state"] == "ok", "and afterwards it is deleted")


def silent(s):
    """The service that knows the machines ends again and again: the page is gone too, and only the message tells."""
    a = Alert(s, "no_data:vm", "The machine manager does not answer")
    kill(s, "vm")
    a.begins(400, page=False)
    page(s)
    a.ends(600)


# ---- Drives ----

def from_page(s):
    """A destination added in the page, with the secret as the page gives it. The first one, because the second factor needs the right hour."""
    if not s.must("GET", "/alerts")["data"].get("from_page"):
        skipped.append("from_page")
        say("SKIPPED", "this version does not add destinations from its page")
        return
    secret, there = "whsec_" + base64.b64encode(os.urandom(24)).decode(), f"{HOOK}/second"
    s.sh(f"mkdir -p {there}; cat >{there}/hook.secret", input=secret + "\n")
    s.sh(f"""sed 's/9000/9001/' {HOOK}/hook.py >{there}/hook.py
        systemd-run -q --unit=of-trial-second -p WorkingDirectory={there} -p StandardOutput=append:{there}/out python3 {there}/hook.py""")
    r = subprocess.run(["node", f"{HERE}/from-page.mjs", "webhook", "tickets", "http://127.0.0.1:9001/oxhive"], env=os.environ | {"PAGE": s.page(), "PASSWORD": s.first_password(), "SECRET": secret}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "a webhook is added, tried and removed in the page", "" if r.returncode == 0 else "\n" + r.stdout[-3000:])
    got = s.sh(f"cat {there}/out").strip()
    check(got == block(72, "started | warning | Test message").strip(), "the program of the chapter takes the secret that the page gives:", got)
    check("tickets" not in json.dumps(s.must("GET", "/alerts")["data"]["destinations"]), "and it is no longer in the list")
    s.sh("systemctl stop of-trial-second")


def health(s, words):
    return next((d for d in s.must("GET", "/drives")["data"]["drives"] if words in json.dumps(d)), None)


def drives(s):
    """One that is too hot, the same one without spare space, and another one that says itself that it fails. They end when they are taken out."""
    s.sh("modprobe scsi_debug dev_size_mb=64; udevadm settle; sleep 2")
    name = s.sh("basename $(ls -d /sys/bus/pseudo/drivers/scsi_debug/adapter*/host*/target*/*/block/* | head -1)").strip()
    until("Oxhive sees both", lambda: health(s, "NVMe") and health(s, "scsi_debug"), 900, 10)
    say("before:", *(json.dumps(health(s, w))[:500] for w in ("NVMe", "scsi_debug")))
    worn = Alert(s, "drive_worn:", "is wearing out", "warning")
    s.qmp("qom-set", path="/machine/peripheral/worn", property="smart_critical_warning", value=2)
    s.sh(f"sdparm --quiet --page=ie --set=TEST=1,DEXCPT=0,MRIE=6 /dev/{name}")
    said = s.run(f"smartctl -H /dev/{name}")[1]
    itself = "FAIL" in said.upper()
    say("the second one says:", said.strip().split("\n")[-1])
    if not itself:
        broke.append(f"the drive of scsi_debug does not say that it fails, so only the other one is tried: {said[-400:]}")
        say("BROKE", broke[-1])
    second = Alert(s, "drive_failing:", "scsi_debug", "critical")
    worn.begins(900)
    if itself:
        second.begins(900)
    first = Alert(s, "drive_failing:", "NVMe", "critical")
    s.qmp("qom-set", path="/machine/peripheral/worn", property="smart_critical_warning", value=1)
    first.begins(900)
    s.qmp("device_del", id="worn")
    s.sh(f"echo 1 >/sys/block/{name}/device/delete")
    until("they are out", lambda: s.run(f"test ! -e /sys/block/{name} && ! ls /sys/block | grep -q nvme")[0] == 0, 60)
    say("both drives were taken out. Their alerts end after one hour without them")
    later.extend([worn, first, *([second] if itself else [])])


def drives_end(s):
    for a in later:
        a.ends(5400)


# ---- What only newer versions have ----

def containers(s):
    if not has(s, "container_stopped", "container_space"):
        return
    image = "docker.io/library/busybox:1.37"
    s.sh("systemctl enable --now oxhive-box")
    until("its containers", lambda: s.must("GET", "/containers")["state"] == "ok", 90)
    s.must("POST", "/containers/images", {"reference": image}, 400)

    def run(name, command):
        s.must("POST", "/containers", {"image": image, "settings": {"name": name, "cpu": 20, "memory_mib": 64, "disk_gib": 1, "restart": False, "command": ["sh", "-c", command]}}, 200)
        (one,) = [c for c in s.must("GET", "/containers")["data"] if c["settings"]["name"] == name]
        s.must("POST", f"/containers/{one['id']}/power/start")
        return one["id"]
    full = Alert(s, "container_space:", "The disk of container hoard is almost full")
    hoard = run("hoard", "dd if=/dev/zero of=/fill bs=1M; sync; sleep 900; rm /fill; sync; sleep 100000")
    fell = Alert(s, "container_stopped:", "Container brief ended by itself")
    brief = run("brief", "sleep 20; exit 3")
    if fell.begins(300):
        press(s, "press", fell.title, "It is meant to be stopped")
        fell.ends(300)
    full.begins(700)
    full.ends(2400)
    for id in (hoard, brief):
        s.task("POST", f"/containers/{id}/power/stop")
        s.task("DELETE", f"/containers/{id}")


def memory(s):
    """The system ends the process of a machine that takes more memory than it may."""
    if not has(s, "vm_memory"):
        return
    make(s, 105, "greedy")
    s.must("POST", "/vms/105/power/start")
    group = s.sh("find /sys/fs/cgroup -type d -name machine-105").strip()
    if not group:
        raise RuntimeError("the machine has no control group of its own")
    a = Alert(s, "vm_memory:105", "The system stopped machine greedy: its process took too much memory")
    s.sh(f"echo 0 >{group}/memory.swap.max 2>/dev/null; echo 8M >{group}/memory.max")
    until("its process is ended", lambda: "oom_kill 0" not in s.sh(f"cat {group}/memory.events 2>/dev/null || echo gone"), 60)
    if a.begins(200):
        press(s, "press", a.title, "I have seen it")
        a.ends(300)
    check(not [l for l in told(s)[a.before:] if "greedy stopped by itself" in l], "and it is not told twice, as a machine that stopped")
    gone(s, 105)


def scheduled(s):
    """A rule has to start a machine that cannot start."""
    if not has(s, "scheduled"):
        return
    disk = make(s, 106, "stuck")
    s.sh(f"chmod 000 {disk}")
    date, hour = s.sh("date -u -d '+2 minutes' '+%F %H:%M'").split()
    a = Alert(s, "scheduled:", "The rule early did not do everything", "warning")
    s.must("POST", "/actions", {"name": "early", "on": {"machines": [106]}, "when": {"kind": "once", "act": "start", "date": date, "at": hour}, "zone": "UTC", "cut_minutes": None})
    if a.begins(500):
        (key,) = [x["key"] for x in under_way(s) if x["key"].startswith("scheduled:")]
        s.must("POST", f"/actions/{key.split(':', 1)[1]}/dismiss")
        a.ends(300)
    s.sh(f"chmod 600 {disk}")
    gone(s, 106)


# ---- Capacity ----

def capacity(s):
    """Advice is put away and brought back, the prices are set, and the summary comes on Monday."""
    for id, name in ((107, "web-1"), (108, "shop")):
        make(s, id, name)
        s.must("POST", f"/vms/{id}/power/start")
    s.must("PUT", "/vms/107?at=next-start", s.must("GET", "/vms/107")["settings"] | {"memory_mib": 128})
    title = "The new size of web-1 waits for its next start"

    def said():
        s.api("POST", "/advice/refresh", {})
        return next((a for a in s.must("GET", "/advice")["data"]["advice"] if a["title"] == title), None)
    until("the advice", said, 200, 5)
    press(s, "put-away", title, "On Friday night")
    v = s.must("GET", "/advice")["data"]
    check([d["reason"] for d in v["dismissed"]] == ["On Friday night"] and title not in [a["title"] for a in v["advice"]], "it is put away, with its reason:", v["dismissed"])
    press(s, "bring-back", title)
    v = s.must("GET", "/advice")["data"]
    check(not v["dismissed"] and title in [a["title"] for a in v["advice"]], "and brought back")

    press(s, "prices", "web-1", "shop")
    v = s.must("GET", "/advice/costs")["data"]
    node = v["costs"]["node"]
    say("the costs:", json.dumps(v)[:1500])
    check(abs(node["hardware"] - 20) < 0.01, "a node of 1200 that lasts 5 years is 20 a month:", node)
    check("Office" in v["costs"]["groups"] and {m["name"] for m in v["costs"]["machines"]} >= {"web-1", "shop"}, "each machine and the group have their cost")
    group, sum_of = v["costs"]["groups"]["Office"], sum(m["month"]["total"] for m in v["costs"]["machines"] if m["name"] in ("web-1", "shop"))
    check(abs(group["total"] - sum_of) < 0.02, f"the group is the sum of its two machines, {sum_of:.2f}:", group)

    before = len(told(s))
    s.sh("date -u -s \"$(date -u -d 'next monday 08:00' '+%F %T')\" >/dev/null")
    say("it is Monday:", s.sh("date -u '+%A %F %T'").strip())
    try:
        line = until("the summary", lambda: next((l for l in told(s)[before:] if l.startswith("notice | ")), None), 900, 5)
        check(True, "the summary of the week arrived:", line)
    except Failed:
        check(False, "no summary of the week in 15 minutes:", told(s)[before:])
    gone(s, 107, 108)


# `drives` is early and `drives_end` late, so that their hour goes by while the rest is done. In between the server is not switched off.
PARTS = [from_page, missing, attack, drives, damaged, store, space, module, audit, silent, containers, memory, scheduled, capacity, drives_end]


def prepare(s):
    """The program of the chapter that receives the alerts, and the lines that it gives for the node."""
    s.packages("sdparm", "smartmontools", "e2fsprogs", "fdisk", "openssl", "qemu-utils", "runc", "xz-utils", "dmsetup", "nftables")
    s.sh(f"mkdir -p {HOOK}; cat >{HOOK}/hook.py", input=block(72, "class Hook"))
    s.sh(f"""head -c 24 /dev/urandom | base64 >{HOOK}/hook.secret; install -o root -g oxhive -m 640 {HOOK}/hook.secret /etc/oxhive/hook.secret
        systemd-run -q --unit=of-trial-hook -p WorkingDirectory={HOOK} -p StandardOutput=append:{HOOK}/out python3 {HOOK}/hook.py""")
    s.sh("cat >>/etc/oxhive/watch.toml; systemctl restart oxhive", input="\n" + block(72, 'name = "operations"'))
    page(s)
    s.must("POST", "/alerts/destinations/operations/test")
    until("a test message", lambda: any("Test message" in l for l in told(s)), 90)
    rules = s.must("GET", "/alerts")["data"]["rules"]
    say("this version has", len(rules), "kinds of alert:", *(r["name"] for r in rules))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    # Behind a port of its own, or it could not be taken out while the server runs.
    nvme = f"{A.work}-nvme.raw"
    with open(nvme, "wb") as f:
        f.truncate(64 << 20)
    more = ["-drive", f"file={os.path.abspath(nvme)},format=raw,if=none,id=worndrive", "-device", "pcie-root-port,id=wornport,chassis=9", "-device", "nvme,id=worn,bus=wornport,drive=worndrive,serial=TRIAL0001"]
    try:
        with Servers(["north"], image=A.image, memory=4096, cpus=2, root_size="24G", qemu={"north": more}, work=A.work) as S:
            s = S["north"]
            S.install(A.deb)
            prepare(s)
            S.need("sdparm", "smartctl", "sfdisk", "losetup", "openssl", "qemu-io", "qemu-img", "fallocate", "pgrep", "runc", on=[s])
            for part in PARTS:
                if part.__name__ not in only:
                    continue
                say(f"== {part.__name__}")
                try:
                    part(s)
                except (Exception, SystemExit):
                    broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                    say("BROKE", broke[-1])
                    say("under way:", json.dumps(under_way(s))[:1500], "told:", told(s)[-8:])
    except (Exception, SystemExit):
        broke.append(f"what the parts need was not ready, or the servers did not end: {traceback.format_exc()}")
        say("BROKE", broke[-1])
    finally:
        os.unlink(nvme)
    say(f"{len(failed)} failed, {len(broke)} broke, {len(skipped)} skipped")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke), *(("SKIPPED", x) for x in skipped)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
