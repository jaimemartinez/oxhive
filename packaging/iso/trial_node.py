#!/usr/bin/env python3
"""Trials of a node that the image installed, some time after.

    sudo packaging/iso/trial_node.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

    update  --packages DIR, with what packages.sh leaves there. Its version changes with a machine running, comes back
            by hand and by itself, and the plug is pulled in the middle.
    older   --old IMAGE, that of an earlier version, and --packages. A node that it installed gets the version of today,
            goes back, and gets it again.
    move    with the same package installed here, on a system with an older QEMU. Machines go and come between both.

It needs the same as trial.py. Only for a computer that is thrown away after."""
import argparse, glob, json, os, re, subprocess, sys, time, urllib.parse

sys.dont_write_bytecode = True
import trial as t
from trial import check, sh, wait


def machines(run):
    """The processes of QEMU of a node, with the moment when they started: that no other took its number."""
    return sorted(run('for p in /proc/[0-9]*; do [ "$(cat $p/comm 2>/dev/null)" = qemu-system-x86 ] && echo $(basename $p) $(cut -d" " -f22 $p/stat); done; true').split("\n"))


# ---- another version ----

# Files of one version, whole, and nothing running with those of another. What the installer wrote in /etc is not a fault.
WHOLE = r"""dpkg --verify oxhive | grep -vE "^[^ ]+ +c "; dpkg --audit
for p in /proc/[0-9]*; do e=$(readlink $p/exe); case $e in /usr/lib/oxhive/*deleted*) echo $e;; esac; done 2>/dev/null; true"""


class Updates:
    def __init__(self, m, folder):
        self.m = m
        self.files = {re.search(r"_(.*)_", os.path.basename(f))[1]: f for f in glob.glob(f"{folder}/*.deb")}
        (self.new,), (self.bad,) = ([v for v in self.files if v.endswith(x)] for x in ("+trial1", "+trial2"))

    def state(self):
        s, v = self.m.api("GET", "/updates")
        return v["data"] if s == 200 and v.get("data") else None

    def put(self, version, change=lambda b: b):
        f = self.files[version]
        with open(f, "rb") as x, open(f + ".minisig") as y:
            b, q = change(x.read()), urllib.parse.urlencode({"size": os.path.getsize(f), "signature": y.read()})
        return self.m.api("PUT", "/updates/package?" + q, raw=b, seconds=180)

    def ended(self, seconds=600):
        """The page is not there while its own module changes."""
        def seen():
            if self.m.api("GET", "/vms")[0] != 200:
                self.m.login(5)
            v = self.state()
            return v if v and v["job"]["phase"] in ("done", "returned", "stuck") else None
        time.sleep(2)
        return wait(seen, seconds, 1)

    def whole(self):
        """What is wrong, or nothing. The service of the updates changes itself a moment after the end."""
        now = lambda: self.m.run(WHOLE)[1]
        wait(lambda: not now(), 30, 2)
        return now() or ("" if self.m.all_run() else f"modules: {self.m.modules()}")

    def goes(self, what, ask, phase, version):
        print_, before = self.m.fingerprint(), machines(lambda c: self.m.run(c)[1])
        start = time.time()
        # The first time it makes the installed version into a package again, to be able to come back.
        s, v = ask()
        if not check(s == 204, "update", what, "begins", f"{time.time() - start:.0f} s" if s == 204 else (s, v)):
            return False
        v = self.ended()
        took = f"{time.time() - start:.0f} s"
        good = v and v["job"]["phase"] == phase and v["installed"]["version"] == version
        good = check(good, "update", what, f"ends {phase}, with {version}", took, "" if good else json.dumps(v))
        bad = self.whole()
        good &= check(not bad, "update", what, "its files are of one version and all the modules run", bad)
        after = machines(lambda c: self.m.run(c)[1])
        good &= check(before == after and before != [""], "update", what, "the machine went on running", "" if before == after else (before, after))
        return good & check(self.m.fingerprint() == print_, "update", what, "the page has the same certificate")


def update():
    # On two drives, that are a mirror. The other trials are on one.
    disks = [(t.disk("update"), "DISK1"), (t.disk("update-other"), "DISK2")]
    if not t.installs("update", disks, "uefi", more=t.as_root(), drive=("DISK1", "DISK2")):
        return
    m = t.Machine("update-node", disks, "uefi")
    try:
        if not check(m.login(300) and m.root(), "update", "the page answers, and root comes in by the console"):
            return t.tail(m)
        u = Updates(m, PACKAGES)
        old = u.state()["installed"]["version"]
        s, v = u.put(u.new)
        check(s == 409 and "no key" in str(v), "update", "without a key nothing is taken", s, v)
        with open(f"{PACKAGES}/trial.pub") as f:
            m.run(f"mkdir -p /etc/oxhive/update-keys; cat >/etc/oxhive/update-keys/trial.pub <<'E'\n{f.read().strip()}\nE")
        s, v = u.put(u.new, lambda b: b[:-1] + bytes([b[-1] ^ 1]))
        check(s == 409 and "changed" in str(v), "update", "a changed package is refused", s, v)
        good, v = m.task("POST", "/vms", {"id": 111, "settings": {"name": "small", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
        good = good and m.task("POST", "/vms/111/power/start")[0]
        time.sleep(10)
        check(good and m.api("GET", "/vms/111")[1]["status"] == "running", "update", "a machine runs", "" if good else v)

        # The image has what networks and containers need, and they stay as they were with each version.
        parts = "systemctl is-enabled oxhive-net oxhive-box; systemctl is-active oxhive-net oxhive-box"
        check(m.run(parts)[1].split() == ["disabled"] * 2 + ["inactive"] * 2, "update", "networks and containers come turned off", m.run(parts))
        for part in ("networks", "containers"):
            s, v = m.api("POST", "/setup/parts", {"part": part, "to": "on"}, seconds=120)
            check(s == 200 and v["on"], "update", part, "are turned on from the page", s, v)
        on = lambda: m.run(parts)[1].split() == ["enabled"] * 2 + ["active"] * 2

        s, v = u.put(u.new)
        check(s == 200, "update", "the new version is taken", "" if s == 200 else (s, v))
        if not u.goes("to the new one", lambda: m.api("POST", "/updates/start", {"version": u.new}, seconds=180), "done", u.new):
            t.tail(m)
        check(wait(on, 60), "update", "networks and containers are on with the new version", m.run(parts))
        u.goes("back by hand", lambda: m.api("POST", "/updates/back", {"version": old}, seconds=180), "done", old)
        check(wait(on, 60), "update", "and when it goes back", m.run(parts))
        s, v = u.put(u.bad)
        check(s == 200, "update", "one that does not work is taken", "" if s == 200 else (s, v))
        u.goes("to one that does not work", lambda: m.api("POST", "/updates/start", {"version": u.bad}, seconds=180), "returned", old)
        print("     it said:", (u.state() or {}).get("job", {}).get("why"), flush=True)

        for n, after in enumerate((0.3, 1.5, 4, 8, 15, 30)):
            name = f"the plug is pulled after {after} s"
            if u.state()["installed"]["version"] != old:
                m.api("POST", "/updates/back", {"version": old}, seconds=180)
                u.ended()
            s, v = u.put(u.new)
            s, v = m.api("POST", "/updates/start", {"version": u.new}, seconds=180) if s == 200 else (s, v)
            check(s == 204, "update", name, "it had begun", "" if s == 204 else (s, v))
            time.sleep(after)
            m.cut()
            m = u.m = t.Machine(f"update-cut-{n}", disks, "uefi")
            if not check(m.login(400) and m.root(), "update", name, "the page answers"):
                return t.tail(m, 80)
            # Whether it is seen or not depends on which of the two takes longer: the order is what counts.
            order = m.run("systemctl show -P After oxhive-update; systemctl is-active var-lib-oxhive.mount")[1]
            check("var-lib-oxhive.mount" in order and re.search(r"(?m)^active", order), "update", name, "the volume of the data is waited for before it is looked at", order)
            # Before the first thing is written down there was no update.
            v = wait(lambda: (x := u.state()) and x["job"]["phase"] in ("done", "returned", "idle") and x, 300, 2)
            bad = u.whole()
            if not check(v and v["installed"]["version"] in (old, u.new) and not bad, "update", name, "one version, whole", v and (v["job"]["phase"], v["installed"]["version"]), bad):
                print("     it said:", (u.state() or {}).get("job", {}).get("why"), flush=True)
                print(m.run("journalctl -b --no-pager -o short-monotonic -u oxhive-update | tail -30; ls -l /var/lib/oxhive-update/*; df -h / /var/lib/oxhive")[1], flush=True)
                # The next ones would only say the same.
                return

        if u.state()["installed"]["version"] != u.new:
            u.put(u.new)
            m.api("POST", "/updates/start", {"version": u.new}, seconds=180)
            u.ended()
        m.qmp("system_powerdown")
        check(m.ended(240), "update", "with the new version it turns off in order")
        m.cut()
        m = u.m = t.Machine("update-after", disks, "uefi")
        check(m.login(300) and m.root() and u.state()["installed"]["version"] == u.new and not u.whole(), "update", "and it starts with it")
        check(wait(on, 60), "update", "networks and containers are still on", m.run(parts))
        good, v = m.task("POST", "/vms/111/power/start")
        check(good, "update", "the machine starts again", "" if good else v)
        said = m.run("/usr/lib/oxhive/oxhive-mirror start --look --whole", 300)
        check(said[0] == 0, "update", "both drives have the same to start with", said[1])
    finally:
        m.cut()


# What stays of a node: its settings, its machines, and how it lets people in.
KEPT = "cat /etc/timezone /etc/hostname /etc/systemd/network/* 2>/dev/null; sha256sum /etc/oxhive/* /etc/shadow 2>/dev/null; true"


def older():
    disks, today = [(t.disk("older"), "DISK1")], t.IMAGE
    t.IMAGE = os.path.abspath(OLD)
    try:
        if not t.installs("older", disks, "uefi", more=t.as_root()):
            return
    finally:
        t.IMAGE = today
    m = t.Machine("older-node", disks, "uefi")
    services = lambda: set(m.run("dpkg -L oxhive | grep -oE 'oxhive[a-z-]*[.](service|socket)$' | sort -u")[1].split())
    # Of another version, or that failed.
    astray = lambda: sorted({l.split()[0] for l in m.run("systemctl list-units --all --plain --no-legend 'oxhive*.service' 'oxhive*.socket' | grep -v ' inactive '")[1].splitlines()} - services()) + m.run("systemctl --failed --plain --no-legend")[1].splitlines()
    try:
        if not check(m.login(300) and m.root(), "older", "the page answers, and root comes in by the console"):
            return t.tail(m)
        u = Updates(m, PACKAGES)
        old, had, before = u.state()["installed"]["version"], services(), m.run(KEPT)[1]
        print(f"     from {old} to {u.new}", flush=True)
        with open(f"{PACKAGES}/trial.pub") as f:
            m.run(f"mkdir -p /etc/oxhive/update-keys; cat >/etc/oxhive/update-keys/trial.pub <<'E'\n{f.read().strip()}\nE")
        good, v = m.task("POST", "/vms", {"id": 111, "settings": {"name": "small", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
        good = good and m.task("POST", "/vms/111/power/start")[0]
        time.sleep(10)
        check(good and m.api("GET", "/vms/111")[1]["status"] == "running", "older", "a machine runs", "" if good else v)

        def today_works(when):
            check(services() >= had and not wait_none(astray), "older", when, "the services are those of its version", sorted(services() - had), astray())
            s, v = m.api("GET", "/encryption")
            check(s == 200 and v["state"] == "never", "older", when, "what is new answers: the encrypted disks", s, v)
            seen = lambda: v if isinstance(v := m.api("GET", "/setup")[1], dict) else {}
            check(wait(lambda: seen().get("state") == "ok", 60, 2), "older", when, "and what looks at the node", str(seen())[:300])

        for turn in ("the first time", "again"):
            s, v = u.put(u.new)
            if not check(s == 200, "older", turn, "the version of today is taken", "" if s == 200 else (s, v)):
                return
            if not u.goes(f"from the older one, {turn}", lambda: m.api("POST", "/updates/start", {"version": u.new}, seconds=180), "done", u.new):
                print(m.run("journalctl --no-pager -n 80 -u oxhive-update")[1], flush=True)
                return
            today_works(turn)
            if turn == "again":
                break
            if not u.goes("back to the older one", lambda: m.api("POST", "/updates/back", {"version": old}, seconds=180), "done", old):
                return
            check(services() == had and not wait_none(astray), "older", "nothing of the version of today stays", sorted(services() ^ had), astray())
        after = m.run(f"rm -rf /etc/oxhive/update-keys/trial.pub; {KEPT}")[1]
        check(set(before.splitlines()) <= set(after.splitlines()), "older", "its settings are the same", sorted(set(before.splitlines()) - set(after.splitlines())))
        m.qmp("system_powerdown")
        check(m.ended(240), "older", "it turns off in order")
        m.cut()
        m = u.m = t.Machine("older-after", disks, "uefi")
        if check(m.login(300) and m.root() and u.state()["installed"]["version"] == u.new and not u.whole(), "older", "it starts with the version of today"):
            today_works("after a restart")
        good, v = m.task("POST", "/vms/111/power/start")
        check(good, "older", "the machine starts again", "" if good else v)
    finally:
        m.cut()


def wait_none(what, seconds=60):
    """What is still there at the end, or nothing."""
    wait(lambda: not what(), seconds, 2)
    return what()


# ---- between two versions of QEMU ----

TAP, HERE, THERE, PORT = "trial0", "192.0.2.1", "192.0.2.10", 8445
KINDS = {
    101: ("with BIOS", {"memory_mib": 256}),
    102: ("with UEFI", {"memory_mib": 256, "firmware": "uefi"}),
    103: ("with Secure Boot and TPM", {"memory_mib": 512, "firmware": "uefi", "secure_boot": True, "tpm": True}),
}


# If a migration did not move a TPM it would have to say it.
TPM_MOVES = True


class Side:
    """One of the two nodes: its page, and how to give it a command."""

    def __init__(self, name, page, run):
        self.name, self.page, self.run = name, page, run
        self.qemu = re.search(r"version (\d+\.\d+)", run("qemu-system-x86_64 --version"))[1]

    def has(self, id):
        s, v = self.page.api("GET", f"/vms/{id}")
        return v["status"] if s == 200 else None

    def why(self, id):
        """What it left behind, for whoever reads that it failed."""
        print(self.run(f"cd /var/lib/oxhive/vms/{id} && ls -l . tpm; tail -n 30 qemu.log; echo; tail -n 20 tpm.log; dmesg | grep -i denied | tail -n 5"), flush=True)

    def disk(self, id, what):
        """Writes something inside its disk, or looks for it."""
        return self.run(f"f=$(ls /var/lib/oxhive/vms/{id}/disk-0*.qcow2 | head -n 1); qemu-io -f qcow2 -c '{what} -P 0x5a 1M 4M' $f; echo ended $?")


def move():
    old = t.Page("127.0.0.1", 8080, None, https=False)
    here = lambda c: subprocess.run(["sh", "-c", c], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
    here(f"ip link del {TAP} 2>/dev/null")
    sh("ip", "tuntap", "add", TAP, "mode", "tap")
    sh("ip", "address", "add", f"{HERE}/24", "dev", TAP)
    sh("ip", "link", "set", TAP, "up")
    found = wait(lambda: re.search(r"Password: (\S+)", here("cat /var/lib/oxhive/logs/vm.log")), 60)
    if not check(found, "move", "Oxhive runs here"):
        return print(here("journalctl -u oxhive --no-pager | tail -20"))
    old.password = found[1]
    disks = [(t.disk("move"), "DISK1")]
    if not t.installs("move", disks, "uefi", more=t.as_root(), net=f'address = "{THERE}/24"\ngateway = "{HERE}"'):
        return
    m = t.Machine("move-node", disks, "uefi", tap=(TAP, THERE))
    try:
        if not check(m.login(300) and m.root(), "move", "the page answers at its own address, and root comes in by the console"):
            return t.tail(m)
        check(old.login(60), "move", "the page answers here too")
        for x in (old, m):
            s, v = x.api("GET", "/nodes")
            check(s == 200 and v["listen"] is None, "move", "closed to other nodes until somebody opens it", "" if s == 200 else v)
            s, v = x.api("PUT", "/nodes/listen", {"port": PORT})
            check(s == 204 and x.api("GET", "/nodes")[1]["listening"]["port"] == PORT, "move", "and it opens from the page", "" if s == 204 else v)
        m.cut()
        m = t.Machine("move-node", disks, "uefi", tap=(TAP, THERE))
        if not check(m.login(300) and m.root() and wait(lambda: m.api("GET", "/nodes")[1]["listen"], 30), "move", "after the plug is pulled it is still open"):
            return t.tail(m)
        a, b = Side("here", old, here), Side("there", m, lambda c: m.run(c, 120)[1])
        print(f"     QEMU {a.qemu} here and {b.qemu} there", flush=True)
        if not check(tuple(map(int, a.qemu.split("."))) < tuple(map(int, b.qemu.split("."))), "move", "the versions are different"):
            return
        for x in (a, b):
            x.id = x.page.api("GET", "/nodes")[1]["fingerprint"]
        for x, y, at in ((a, b, THERE), (b, a, HERE)):
            good, v = x.page.task("POST", "/nodes", {"name": y.name, "fingerprint": y.id, "address": f"{at}:{PORT}"})
            check(good, "move", f"{x.name} knows the other", "" if good else v)
        for id, (what, more) in KINDS.items():
            goes(a, b, id, what, more)
    finally:
        m.cut()
        here(f"ip link del {TAP}")


def goes(a, b, id, what, more):
    good, v = a.page.task("POST", "/vms", {"id": id, "settings": {"name": f"trial{id}", "cores": 1} | more, "disks": [{"size_gib": 1}]})
    if not check(good, "move", what, f"it is made with QEMU {a.qemu}", "" if good else v):
        return
    # Once started, its firmware and its TPM have something written too.
    good, v = a.page.task("POST", f"/vms/{id}/power/start")
    time.sleep(8)
    if not check(good and a.has(id) == "running", "move", what, "it starts there and goes on running", (v, a.has(id))):
        return a.why(id)
    good, v = a.page.task("POST", f"/vms/{id}/power/stop")
    check(good and wait(lambda: a.has(id) == "stopped", 30) and "ended 0" in a.disk(id, "write"), "move", what, "it stops, and has something on its disk", "" if good else v)
    if more.get("tpm") and not TPM_MOVES:
        s, v = a.page.api("POST", f"/vms/{id}/migrate/check", {"node": b.id}, seconds=90)
        check(s == 200 and any("It has a TPM" in r for r in v["reasons"]), "move", what, "it says before why it cannot move", v)
        good, v = a.page.task("POST", f"/vms/{id}/migrate", {"node": b.id})
        check(not good and "It has a TPM" in json.dumps(v) and a.has(id) == "stopped" and b.has(id) is None, "move", what, "it is refused, and stays where it was", v)
        good, v = a.page.task("POST", f"/vms/{id}/power/start")
        time.sleep(8)
        if not check(good and a.has(id) == "running", "move", what, "and it starts again there", (v, a.has(id))):
            a.why(id)
        a.page.task("POST", f"/vms/{id}/power/stop")
        # The TPM and the firmware of the other system, with its own AppArmor.
        good, v = b.page.task("POST", "/vms", {"id": id + 100, "settings": {"name": f"trial{id + 100}", "cores": 1} | more, "disks": [{"size_gib": 1}]})
        good, v = b.page.task("POST", f"/vms/{id + 100}/power/start") if good else (good, v)
        time.sleep(8)
        if not check(good and b.has(id + 100) == "running", "move", what, f"another one starts with QEMU {b.qemu}", (v, b.has(id + 100))):
            b.why(id + 100)
        b.page.task("POST", f"/vms/{id + 100}/power/stop")
        return
    for x, y in ((a, b), (b, a)):
        way = f"{what}, from {x.qemu} to {y.qemu}:"
        s, v = x.page.api("POST", f"/vms/{id}/migrate/check", {"node": y.id}, seconds=90)
        check(s == 200 and v == v | {"live": False, "reasons": []}, "move", way, "off, nothing prevents it", v)
        good, v = x.page.task("POST", f"/vms/{id}/migrate", {"node": y.id})
        if not check(good and wait(lambda: x.has(id) is None and y.has(id) == "stopped", 60), "move", way, "off, it moves", (v, x.has(id), y.has(id))):
            return
        said = y.disk(id, "read")
        check("ended 0" in said and "failed" not in said, "move", way, "its disk has the same", said[-200:])
        good, v = y.page.task("POST", f"/vms/{id}/power/start")
        time.sleep(8)
        if not check(good and y.has(id) == "running", "move", way, "it starts with the other QEMU", "" if good else v):
            return
        # Now running, from where it is to where it came from.
        back = f"{what}, from {y.qemu} to {x.qemu}:"
        if tuple(map(int, y.qemu.split("."))) < tuple(map(int, x.qemu.split("."))):
            # Each one says what it has when they speak, some seconds after it starts.
            wait(lambda: all(n["qemu"] for n in y.page.api("GET", "/processors")[1]["nodes"]), 60)
            s, v = y.page.api("POST", f"/vms/{id}/migrate/check", {"node": x.id}, seconds=90)
            check(s == 200 and v["live"] and not v["reasons"] and "it cannot come back" in str(v["note"]), "move", back, "running, it says before that it cannot come back", v)
            # What the QEMU that waits there says is deleted with its folder if it does not move.
            x.run(f"systemd-run --quiet --unit keep{id} sh -c 'while sleep 0.05; do cp /var/lib/oxhive/vms/{id}/qemu.log /run/said{id}; done'")
            good, v = y.page.task("POST", f"/vms/{id}/migrate", {"node": x.id})
            x.run(f"systemctl stop keep{id}")
            if not check(good and wait(lambda: y.has(id) is None and x.has(id) == "running", 60), "move", back, "running, it moves", v, y.has(id), x.has(id)):
                y.why(id)
                x.why(id)
                print(x.run(f"cat /run/said{id}; journalctl --no-pager -n 60 -u oxhive -u oxhive-machines; tail -n 60 /var/lib/oxhive/logs/vm.log; ls -l /var/lib/oxhive/vms; coredumpctl --no-pager 2>/dev/null | tail; dmesg | tail -n 15"), flush=True)
                print(y.run("tail -n 40 /var/lib/oxhive/logs/vm.log"), flush=True)
                return y.page.task("POST", f"/vms/{id}/power/stop")
            time.sleep(8)
            check(x.has(id) == "running", "move", back, "and it goes on running there", x.has(id))
            good, v = x.page.task("POST", f"/vms/{id}/power/stop")
            check(good and wait(lambda: x.has(id) == "stopped", 30), "move", back, "it is turned off", "" if good else v)
            continue
        before = machines(y.run)
        s, v = y.page.api("POST", f"/vms/{id}/migrate/check", {"node": x.id}, seconds=90)
        check(s == 200 and v["live"] and any("a running machine needs" in r for r in v["reasons"]), "move", back, "running, it says before why it cannot", v)
        good, v = y.page.task("POST", f"/vms/{id}/migrate", {"node": x.id})
        check(not good and "a running machine needs" in json.dumps(v), "move", back, "running, it is refused", v)
        check(machines(y.run) == before and y.has(id) == "running" and x.has(id) is None and wait(lambda: not x.page.api("GET", "/nodes")[1]["moves"], 30), "move", back, "and it goes on running where it was, without anything on the other side")
        good, v = y.page.task("POST", f"/vms/{id}/power/stop")
        check(good and wait(lambda: y.has(id) == "stopped", 30), "move", back, "it is turned off", "" if good else v)


CASES = {"update": update, "older": older, "move": move}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("--image", "--hash-with", "--work"):
        p.add_argument(x, required=True)
    p.add_argument("--packages")
    p.add_argument("--old")
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    PACKAGES, OLD = a.packages, a.old
    t.prepare(a.image, a.hash_with, a.work)
    t.everything(a.cases, CASES)
