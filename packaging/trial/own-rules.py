#!/usr/bin/env python3
"""The rules that a machine has of its own, for its backups and its snapshots, when it changes server: moved from the page
while it runs and while it is off, to a server with an earlier Oxhive and back, started by high availability after the
power of its server was cut, moved off by maintenance, and after the earlier version is installed again. Also
those of a copy and of a backup restored without its original.

    sudo packaging/trial/own-rules.py --deb NEW.deb --before OLD.deb --image debian-13.qcow2 --work DIR

Each server is a virtual machine with its own kernel, disk and network (servers.py), and cutting its power is ending it
with no notice. Three of them make a cluster and share a drive; the fourth one has the earlier version. The page is
pressed in a real Chrome. It needs KVM, root, chromedriver and 14 GiB of memory, and takes about half an hour."""
import argparse, json, os, sys, time

sys.dont_write_bytecode = True
from browser import Browser
from servers import Failed, Servers

GENERAL = {"every_hours": 24, "keep": 7, "protect_days": None}
SNAPS = {"every_hours": 12, "keep": {"last": 5, "daily": 0, "weekly": 0, "monthly": 0, "yearly": 0}}
LOCAL, SHARED = 100, 101
failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def until(what, f, seconds=180):
    end, v = time.time() + seconds, None
    while time.time() < end:
        try:
            v = f()
            if v:
                return v
        except (OSError, KeyError, TypeError, StopIteration) as e:
            v = repr(e)
        time.sleep(1)
    raise SystemExit(f"never: {what} ({v})")


def get(s, path):
    status, v = s.api("GET", path)
    if status != 200:
        raise OSError(f"{s.name} {path}: {status} {v}")
    return v


def do(s, method, path, body=None):
    return s.must(method, path, body, 900)


def rules(n):
    """Different ones each time, so that old ones are told apart."""
    keep = {"last": n, "daily": 0, "weekly": 0, "monthly": 6, "yearly": 0}
    return {"keep": keep, "protect_days": 20}, {"every_hours": 6, "keep": keep}


def give(s, vm, n):
    b, k = rules(n)
    do(s, "PUT", f"/vms/{vm}/backups/policy", {"rule": b})
    do(s, "PUT", f"/vms/{vm}/snapshot-rule", {"rule": k})


def take(s, vm):
    do(s, "PUT", f"/vms/{vm}/backups/policy", {"rule": None})
    do(s, "PUT", f"/vms/{vm}/snapshot-rule", {"rule": None})


def own(s, vm):
    return get(s, "/backups")["own_rules"].get(str(vm)), get(s, f"/vms/{vm}/snapshot-rule")["rule"]


def written(s):
    """How many own rules there are in the files of a server, whether their machines are there or not."""
    n = 0
    for f in ("backup-rules.json", "snapshot-rules.json"):
        code, text = s.run(f"cat /var/lib/oxhive/{f}")
        n += len(json.loads(text)["machines"]) if code == 0 else 0
    return n


def there(s, vm):
    return any(v["id"] == vm for v in get(s, "/vms"))


def told(s, vm, action, word=""):
    """The last thing that the Activity of a server says of a machine, once it has ended."""
    def one():
        t = next(t for t in get(s, "/tasks") if t["vm"] == vm and t["action"] == action and t["state"] != "running")
        return t if word in (t["message"] or "") else None
    t = until(f"{s.name} tells {action!r} of {vm}, with {word!r}", one)
    return f"{t['state']}: {t['message']}"


def by_page(web, a, b, vm, words, shot):
    """The dialog of the page: what it says before, and the button."""
    web.go(f"{a.page()}/#/vm/{vm}")
    web.press("More actions", exact=True)
    web.press("Migrate")
    web.choose("node", b.name)
    web.reads("It can be moved")
    said = web.text()
    web.shot(shot)
    for w in words:
        check(w in said, f"{a.name} to {b.name}: the page says before moving:", w)
    # What it would be without there has to be accepted, or the button is off.
    if "Move it all the same" in said:
        print("accepted, to move it:", said, flush=True)
        web.js("document.querySelector('dialog[open]:last-of-type label.check input').click()")
    web.press("Migrate", exact=True)
    until(f"{vm} is on {b.name}", lambda: there(b, vm) and not there(a, vm), 600)


def main(o):
    names = ["a", "b", "c", "old"]
    with Servers(names, memory=3072, cpus=2, image=o.image, work=f"{o.work}/servers") as s, Browser(f"{o.work}/browser.log") as web:
        a, b, c, old = (s[n] for n in names)
        s.install(o.deb, on=[a, b, c])
        s.install(o.before, on=[old])
        s.cluster(a, b, c)
        s.pair(a, b, c, old)
        s.nfs(server=c, on=[a, b, c], name="nas")
        settings = lambda name: {"name": name, "cores": 1, "memory_mib": 128, "networks": []}
        do(a, "POST", "/vms", {"id": LOCAL, "settings": settings("travels"), "disks": [{"size_gib": 1}]})
        do(a, "POST", "/vms", {"id": SHARED, "settings": settings("protected"), "disks": [{"size_gib": 1, "location": "nas"}]})
        # Only this server makes backups and snapshots by itself: in the others everything is protected less.
        do(a, "PUT", "/backups/policy", GENERAL)
        do(a, "PUT", "/snapshot-rule", SNAPS)
        for vm in (LOCAL, SHARED):
            do(a, "POST", f"/vms/{vm}/power/start")
        web.enter(a.page(), a.password)

        less = "On b it is less protected: no automatic backups are made, and it had one every 24 hours"
        give(a, LOCAL, 9)
        by_page(web, a, b, LOCAL, ["Its own rules for backups and snapshots go with it", less], f"{o.work}/1-running.png")
        check(own(b, LOCAL) == rules(9), "running: they are on b, whole", own(b, LOCAL))
        check(get(b, f"/vms/{LOCAL}")["status"] == "running", "it goes on running")
        check(written(a) == 0, "nothing of it stays on a", written(a))
        check(less in told(a, LOCAL, "migrate"), "the Activity of a says that b protects it less", told(a, LOCAL, "migrate"))
        check("came with it. It is less protected here" in told(b, LOCAL, "receive machine"), "and that of b", told(b, LOCAL, "receive machine"))

        do(b, "POST", f"/vms/{LOCAL}/power/stop")
        give(b, LOCAL, 11)
        web.enter(b.page(), b.password)
        by_page(web, b, a, LOCAL, ["Its own rules for backups and snapshots go with it"], f"{o.work}/2-off.png")
        check(own(a, LOCAL) == rules(11), "off: it comes back with the last ones, and not with those that it left with", own(a, LOCAL))
        check(written(b) == 0 and written(a) == 2, "once each", written(a), written(b))

        # A copy, and a backup restored as new once its original is gone, are other machines: each has the rules, and says so.
        web.enter(a.page(), a.password)
        web.go(f"{a.page()}/#/vm/{LOCAL}")
        web.press("More actions", exact=True)
        web.press("Copy")
        web.write("name", "copied")
        web.press("Create", exact=True)
        copy = until("the copy is there", lambda: next(v["id"] for v in get(a, "/vms") if v["settings"]["name"] == "copied"), 300)
        do(a, "POST", f"/vms/{copy}/backups")
        backup = until("its backup is there", lambda: next(b["id"] for b in get(a, "/backups")["items"] if b["vm"] == copy))
        # Only the backup says it now.
        take(a, copy)
        do(a, "DELETE", f"/vms/{copy}")
        before = {v["id"] for v in get(a, "/vms")}
        do(a, "POST", f"/backups/{backup}/restore", {})
        back = until("it is restored", lambda: next(v["id"] for v in get(a, "/vms") if v["id"] not in before), 300)
        check(own(a, back) == rules(11), "a copy, and then its backup without it: the new machine has the rules", own(a, back))
        web.go(f"{a.page()}/#/vm/{back}")
        web.reads("What the original had")
        said = web.text()
        web.shot(f"{o.work}/2b-had.png")
        check("Automatic snapshots every 6 h, and those that stay: 11 newest, 6 monthly" in said, "its page lists them")
        web.press("Do not show it again", exact=True)
        web.until("the list goes", lambda: "What the original had" not in web.text())
        check(own(a, back) == rules(11) and own(a, LOCAL) == rules(11), "and the rules stay, in both", own(a, back))
        take(a, back)
        do(a, "DELETE", f"/vms/{back}")

        no = "Its own rules for backups and snapshots do not go: the Oxhive of old is older"
        by_page(web, a, old, LOCAL, [no], f"{o.work}/3-older.png")
        check(no in told(a, LOCAL, "migrate"), "the Activity says that they do not go", told(a, LOCAL, "migrate"))
        check(own(old, LOCAL) == (None, None), "the earlier version has the machine, and not its rules", own(old, LOCAL))
        here = next(n for n in get(old, "/nodes")["nodes"] if n["name"] == "a")
        do(old, "POST", f"/vms/{LOCAL}/migrate", {"node": here["fingerprint"]})
        check("old did not say whether it had rules of its own" in told(a, LOCAL, "receive machine", "old"), "coming from the earlier version is told too", told(a, LOCAL, "receive machine"))
        check(own(a, LOCAL) == rules(11), "and those that nobody else had are still there", own(a, LOCAL))

        give(a, SHARED, 21)
        do(a, "PUT", f"/ha/machines/{SHARED}", {"order": 0})
        def ready():
            m = next(m for m in get(a, "/ha")["ha"]["data"]["machines"] if m["id"] == SHARED)
            return m["armed"] and m["running"] and len(m["could_start_on"]) == 2
        until("it is protected, and could start on the other two", ready)
        # Changed when it is already protected, and at once the power goes: nobody can ask this server any more.
        give(a, SHARED, 23)
        a.cut_power()
        new = until("it starts on another server", lambda: next((n for n in (b, c) if there(n, SHARED) and get(n, f"/vms/{SHARED}")["status"] == "running"), None), 300)
        check(own(new, SHARED) == rules(23), f"its server died: {new.name} knows its rules", own(new, SHARED))
        said = told(new, SHARED, "start by high availability")
        # The first tries may fail, while the drive still keeps the locks of the one that died.
        check("came with it" in said and "less protected" in said, "and tells it", said, [(t["state"], t["message"]) for t in get(new, "/tasks") if t["vm"] == SHARED])
        give(new, SHARED, 25)
        a.start()
        until("a is back and gives it up", lambda: not there(a, SHARED), 300)
        # The ones of the machine that did not leave are the only ones.
        until("nothing of it stays on a", lambda: written(a) == 2, 60)
        check(own(a, LOCAL) == rules(11), "those of the other machine survived the cut", own(a, LOCAL))
        check(own(new, SHARED) == rules(25), "the ones of now count, and not those that came back with a", own(new, SHARED))

        # The first ones that can take it protect it less than this one.
        do(new, "PUT", "/backups/policy", GENERAL)
        until("all is well again", lambda: get(new, "/ha")["ha"]["data"]["problems"] == [], 300)
        until("it can go elsewhere", lambda: len(next(m for m in get(new, "/ha")["ha"]["data"]["machines"] if m["id"] == SHARED)["could_start_on"]) == 2)
        web.enter(new.page(), new.password)
        web.go(f"{new.page()}/#/availability")
        web.press("Empty for maintenance")
        web.reads("Nothing has been touched")
        plan = web.text()
        web.shot(f"{o.work}/4-maintenance.png")
        target = next((n for n in (a, b, c) if f"On {n.name} it is less protected" in plan), None)
        # Towards a, which makes them as often as this one, there is nothing to say.
        check(target or "to a" in plan, "the plan says where it is less protected", plan)
        if "I accept these risks" in plan:
            web.tick("accept")
        web.press("Start maintenance", exact=True)
        at = until("it is somewhere else", lambda: next((n for n in (a, b, c) if n is not new and there(n, SHARED) and not there(new, SHARED)), None), 300)
        check(own(at, SHARED) == rules(25), f"emptied by maintenance: {at.name} has them", own(at, SHARED))
        check(written(new) == 0, f"and {new.name} does not", written(new))

        # Whoever goes back a version loses only what is new.
        a.put(o.before, "/root/before.deb")
        # Its file has the modules of the cluster, and each version brings another one: `apt` would ask, and the answer is to keep it.
        a.sh("DEBIAN_FRONTEND=noninteractive apt-get install -qy --allow-downgrades -o Dpkg::Options::=--force-confold /root/before.deb", 600)
        check("9.0.1" in a.sh("dpkg-query -W oxhive"), "the earlier version is installed", a.sh("dpkg-query -W oxhive"))
        until("the earlier version answers", lambda: get(a, "/vms"))
        check(own(a, LOCAL) == rules(11), "with the earlier version again, the rules are still there", own(a, LOCAL))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("deb", "before", "image", "work"):
        p.add_argument(f"--{name}", required=True, type=os.path.abspath)
    o = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    os.makedirs(o.work, exist_ok=True)
    try:
        main(o)
    except (SystemExit, Failed) as e:
        check(False, e)
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))
