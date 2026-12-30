#!/usr/bin/env python3
"""The rules that act when something happens, with the package installed, its service of alerts, real Linux machines and the page.

    sudo packaging/trial/reactions.py --deb OXHIVE.deb --image debian-13-generic-amd64.qcow2 --work DIR

The server is a virtual machine (servers.py), and the machines run inside it. One of them starts from the cloud image: it
is restarted by a rule, shut down from inside, and ended by the kernel for its memory. The others have an empty drive. The
rules are made in the page, in a real Chrome. Whoever is told is a small web server in this computer, which checks the
signature of each message. At the end the power of the server is cut while a message waits. It needs KVM, root and
chromedriver, and takes about a quarter of an hour. It ends with 1 if Oxhive did not do what it should (FAIL), and with 2
if the trial could not see it (BROKE).

In a server that is virtual itself, on some AMD processors, each start of a system takes longer than the one before. So it
waits for a system only twice, and what needs none goes first.

With --rehearse, all the steps with an empty drive in place of the system: its processes are ended instead of shutting it
down from inside, and that it began again is seen in them. It takes some minutes, and tries the trial more than Oxhive."""
import argparse, base64, hashlib, hmac, http.client, http.server, json, os, re, sys, threading, time, traceback

sys.dont_write_bytecode = True
from browser import Browser
from servers import NET, Failed, Servers, check, failed, say, until

WEB1, WEB2, SMALL, LATE = 100, 101, 102, 103
SECRET, broke, came = os.urandom(24).hex(), [], []
REHEARSE = "--rehearse" in sys.argv
# How long the first start of the system took, once it answered.
first = None


class Broke(Exception):
    """The trial did not get to see whether it does it."""


class Hook(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["content-length"]))
        id, at = self.headers["webhook-id"], self.headers["webhook-timestamp"]
        want = "v1," + base64.b64encode(hmac.new(SECRET.encode(), f"{id}.{at}.".encode() + body, hashlib.sha256).digest()).decode()
        good = hmac.compare_digest(want, self.headers["webhook-signature"] or "")
        came.append((time.time(), id, good, json.loads(body)))
        self.send_response(204 if good else 401)
        self.end_headers()

    def log_message(self, *_):
        pass


def told(rule):
    """What a rule said, once for each identifier: the same one may arrive twice."""
    return list({id: a for _, id, _, m in came for a in m["alerts"] if a["key"] == "notice" and a["title"].startswith(f"{rule}: ")}.values())


def alerted(key):
    return [a for *_, m in came for a in m["alerts"] if a["key"].startswith(key) and a["status"] == "started"]


def main(o):
    receiver = http.server.ThreadingHTTPServer(("0.0.0.0", 0), Hook)
    threading.Thread(target=receiver.serve_forever, daemon=True).start()
    with Servers(["a"], memory=6144, cpus=4, image=o.image, work=f"{o.work}/servers") as s, Browser(f"{o.work}/browser.log") as web:
        a = s["a"]
        a.install(o.deb)
        s.need("qemu-img", "ssh", "chattr", on=[a])
        say(a.sh("grep -m1 '^model name' /proc/cpuinfo; uname -r").replace("\n", " | "))
        prepare(a, receiver.server_port)
        web.enter(a.page(), a.password)
        for f in (backup_fails, too_many, sign_ins, system, restarts, stops_inside, for_its_memory, power_cut):
            say("--", f.__name__)
            try:
                f(a, web, o.work, *([s, o.image] if f is system else []))
            except Broke as e:
                broke.append(f"{f.__name__}: {e}")
                say("BROKE", e)
            except (Failed, SystemExit) as e:
                check(False, f.__name__, e)
                web.shot(f"{o.work}/{f.__name__}-failed.png")
                # What it was doing does not cover the next one.
                web.go("about:blank")
        check(came and all(good for _, _, good, _ in came), "every message came with a good signature", len(came))
        for t, _, _, m in came:
            say(f"message {time.strftime('%H:%M:%S', time.gmtime(t))}:", "; ".join(f"[{x['key']} {x['status']}] {x['title']}" for x in m["alerts"]))


def prepare(a, port):
    conf = f'[[webhooks]]\nname = "team"\nurl = "http://{NET}.1:{port}/told"\nsecret_file = "hook.secret"\nallow_private = true\n'
    a.sh("cat >/etc/oxhive/watch.toml", input=conf)
    a.sh("cat >/etc/oxhive/hook.secret", input=SECRET)
    a.sh("cd /etc/oxhive && chgrp oxhive watch.toml hook.secret && chmod 640 watch.toml hook.secret && systemctl restart oxhive")
    until("the alerts know whom to tell", lambda: any(d["name"] == "team" for d in a.must("GET", "/actions")["destinations"]), 180)
    blank(a, WEB2, "web-2")
    blank(a, SMALL, "small")


# ---- What is done to the machines ----

def ssh(a, id, line, limit=60):
    return a.run(f"ssh -i /root/guest.key -p {22000 + id} -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o BatchMode=yes -o ConnectTimeout=5 trial@127.0.0.1 '{line}'", limit)


def guest(a, id, line, limit=60, ok=False):
    code, text = ssh(a, id, line, limit)
    if code and not ok:
        raise Broke(f"in machine {id}, {line}: {code} {text}")
    return text.strip()


def blank(a, id, name):
    a.must("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": 128, "networks": []}, "disks": [{"size_gib": 1}]})


def group(a, id, line):
    """In the control group of a machine that runs."""
    return a.sh(f"set -e; g=$(find /sys/fs/cgroup/system.slice -maxdepth 3 -type d -name machine-{id}); test -n \"$g\"; cd $g; {line}").strip()


def processes(a, id):
    return until(f"{id} has processes", lambda: group(a, id, "cat cgroup.procs"), 60)


def end(a, id):
    """As its system does when it shuts down, or its QEMU when it breaks: its processes end."""
    group(a, id, "kill -9 $(cat cgroup.procs)")


def boot(a, web, limit):
    """Which start of its system this is, once it answers. If it does not, what its console says."""
    global first
    if REHEARSE:
        return processes(a, WEB1)
    def one():
        code, text = ssh(a, WEB1, "cat /proc/sys/kernel/random/boot_id", 20)
        return text.strip() if code == 0 else None
    try:
        return until(f"the system of {WEB1} answers", one, limit, 2)
    except Failed as e:
        first = None
        say(f"the console of {WEB1}:", console(a, web, WEB1))
        raise Broke(e)


def console(a, web, id):
    """The end of what its serial port has said, as the page would show it."""
    try:
        web.go(a.page())
        web.js("""window.said = ''; const s = new WebSocket(`${location.origin.replace('http', 'ws')}/api/vms/${arguments[0]}/serial`), d = new TextDecoder();
            s.binaryType = 'arraybuffer'; s.onmessage = (e) => window.said += typeof e.data === 'string' ? e.data : d.decode(e.data, { stream: true });""", id)
        time.sleep(5)
        return re.sub(r"\x1b\[[0-9;?]*[A-Za-z]|\r", "", web.js("return window.said"))[-3000:] or "nothing"
    except Exception as e:
        return f"not known: {e}"


def runs(a, id):
    """That it was started and stays so. Its drive is empty, so there is no system to ask."""
    until(f"{id} runs", lambda: a.must("GET", f"/vms/{id}")["status"] == "running", 240)
    was = processes(a, id)
    time.sleep(15)
    check(a.must("GET", f"/vms/{id}")["status"] == "running" and group(a, id, "cat cgroup.procs") == was, f"{id} goes on running, with the same processes:", was.split())


def on(a, id):
    if a.must("GET", f"/vms/{id}")["status"] != "running":
        a.must("POST", f"/vms/{id}/power/start")


def off(a, id):
    if a.must("GET", f"/vms/{id}")["status"] != "stopped":
        a.must("POST", f"/vms/{id}/power/stop")


# ---- The rules ----

def make(a, name, event, how, what, machine=None, of=None):
    """Without the page, for those that it already showed that it can make."""
    a.must("POST", "/actions", {"name": name, "on": {"machines": of} if of else {"all": True}, "zone": "UTC", "when": {"kind": "event", "event": event, "how": how},
           "then": {"what": what, "machine": machine, "destination": "team" if what == "tell" else None}})


def rule(a, name):
    for r in a.must("GET", "/actions")["rules"]:
        if r["name"] == name:
            return r
    raise Broke(f"there is no rule {name!r}: what makes it did not get there")


def acted(a, name, times=1, limit=240):
    """Once it has acted so many times and all of them ended: what the last one says."""
    def one():
        t = rule(a, name)["times"]
        return t if len(t) >= times and all(x["end"] for x in t) else None
    t = until(f"the rule {name!r} acted {times} times", one, limit)
    check(len(t) == times and all(x["ok"] for x in t), f"{name}: it acted {times} times and it went well:", t)
    return t[0]["end"]


def by_page(a, web, shot, name, event, words, of=(), what=None, machine=None, reason=False):
    web.go(f"{a.page()}/#/scheduled")
    web.press("When something happens")
    web.write("name", name)
    web.choose("event", event)
    if of:
        web.choose("over", "The ones I choose")
        for id in of:
            e = web.until(f"the box of {id}", lambda: web.js("return document.querySelector(`dialog[open] input[name='vm'][value='${arguments[0]}']`)", id))
            web.ask("POST", f"{web.at}/element/{next(iter(e.values()))}/click", {})
    if what:
        web.choose("what", what)
    if machine:
        web.choose("machine", machine)
    if reason:
        web.tick("reason")
    web.reads(words)
    web.shot(shot)
    web.press("Make the rule", exact=True)
    web.until("the rule in its list", lambda: not web.js("return document.querySelector('dialog[open]')") and name in web.text())


def last_times(a, web, shot, name, words):
    web.go(f"{a.page()}/#/scheduled")
    web.press(f"Actions for {name}", exact=True)
    web.press("The last times")
    web.reads(words)
    web.shot(shot)
    web.press("Close", exact=True)


# ---- What is tried ----

def backup_fails(a, web, work):
    by_page(a, web, f"{work}/1-backup.png", "Bad backup", "A backup of one of its machines fails", "When a backup of a machine fails, tell team", reason=True)
    a.must("POST", f"/vms/{SMALL}/backups")
    # Nothing can be written there, not even by root.
    a.sh("chattr -R +i /var/lib/oxhive/backups")
    try:
        _, t = a.task("POST", f"/vms/{SMALL}/backups")
    finally:
        a.sh("chattr -R -i /var/lib/oxhive/backups")
    if t["state"] != "error":
        raise Broke(f"the backup did not fail: {t}")
    check("team was told" in acted(a, "Bad backup"), "it says who was told")
    m = until("the message", lambda: told("Bad backup"), 60)
    check(len(m) == 1 and "a backup of small (102) fails" in m[0]["title"], "one message, with the machine:", m)
    check(t["message"][:30] in m[0]["detail"], "and why, because the rule asks for it:", t["message"], m[0]["detail"])
    last_times(a, web, f"{work}/1-times.png", "Bad backup", "team was told")
    a.must("POST", f"/vms/{SMALL}/backups")
    check(len(rule(a, "Bad backup")["times"]) == 1, "one that goes well is not told")


def system(a, web, work, s, image):
    """The machine with a system, and the rules that look at its starts and its stops, before anything of that happens."""
    global first
    if REHEARSE:
        blank(a, WEB1, "web-1")
    else:
        a.put(f"{s.work}/key", "/root/guest.key")
        c = http.client.HTTPConnection("127.0.0.1", a.port, timeout=900)
        with open(image, "rb") as f:
            c.request("PUT", "/api/imports/web-1.qcow2", f, {"x-oxhive": "1", "cookie": a.cookie, "content-length": str(os.path.getsize(image))})
            r = c.getresponse()
        if r.status >= 300:
            raise Broke(f"the image is not taken: {r.status} {r.read()[:500]}")
        a.must("POST", "/imports/web-1.qcow2", {"id": WEB1, "name": "web-1", "cores": 1, "memory_mib": 768, "bus": "virtio",
               "guest": {"hostname": "web-1", "user": "trial", "ssh_keys": [s.key], "agent": False, "network": {"mode": "dhcp"}}}, 900)
        v = a.must("GET", f"/vms/{WEB1}")["settings"]
        v["networks"] = [{"mode": "user", "slot": v["networks"][0]["slot"], "forwards": [{"host": 22000 + WEB1, "guest": 22}]}]
        a.must("PUT", f"/vms/{WEB1}", v)
    began = time.time()
    on(a, WEB1)
    boot(a, web, 420)
    first = time.time() - began
    say(f"MEASURE the first start of the system: {first:.0f} s")
    if REHEARSE:
        # So that its start is well before the rules.
        time.sleep(20)
    else:
        guest(a, WEB1, "sudo cloud-init status --wait", 300, ok=True)
    by_page(a, web, f"{work}/2-stops.png", "Second one", "One of its machines stops without being asked to", "When web-1 stops without being asked to, start web-2", of=[WEB1],
            what="Start a machine", machine=f"web-2 ({WEB2})")
    make(a, "Any start", "started", "ok", "tell")


def answers():
    """Without another long wait for a system that did not start before."""
    if first is None:
        raise Broke("the system did not start before, so this is not tried")


def restarts(a, web, work):
    answers()
    before, was = boot(a, web, 60), processes(a, WEB1)
    make(a, "Fresh", "snapshot", "ok", "restart", of=[WEB1])
    a.must("POST", f"/vms/{WEB1}/snapshots", {"name": "by-hand"})
    if REHEARSE:
        # Nothing inside would hear that it is asked to shut down.
        until("the rule is at it", lambda: rule(a, "Fresh")["doing"], 60, 0.2)
        time.sleep(3)
        end(a, WEB1)
    check("web-1 (100) was restarted" in acted(a, "Fresh", limit=420), "it says what it did")
    check(processes(a, WEB1) != was, "it has other processes")
    began = time.time()
    # The second start was seen to take up to twice the first one.
    check(boot(a, web, max(300, 2.5 * first)) != before, "its system began again")
    say(f"MEASURE the second start of the system: {time.time() - began:.0f} s")
    time.sleep(35)
    check(not rule(a, "Second one")["times"] and not told("Any start"), "what a rule restarts sets off no other rule:", rule(a, "Second one")["times"], told("Any start"))


def stops_inside(a, web, work):
    answers()
    boot(a, web, 60)
    began = time.time()
    if REHEARSE:
        end(a, WEB1)
    else:
        ssh(a, WEB1, "sudo systemctl poweroff", 20)
    until("web-2 runs", lambda: a.must("GET", f"/vms/{WEB2}")["status"] == "running", 240)
    say(f"MEASURE web-2 was started {time.time() - began:.0f} s after web-1 began to stop")
    check("web-2 (101) was started" in acted(a, "Second one"), "it says what it did")
    runs(a, WEB2)
    last_times(a, web, f"{work}/2-times.png", "Second one", "web-2 (101) was started")
    on(a, SMALL)
    until("a person who starts one is told", lambda: told("Any start"), 90)
    time.sleep(35)
    m = told("Any start")
    check(len(m) == 1 and "small" in m[0]["title"] and "web-" not in m[0]["title"] + m[0]["detail"], "what a rule starts sets off no other rule:", m)
    off(a, SMALL)


def for_its_memory(a, web, work):
    before = len(rule(a, "Second one")["times"])
    off(a, WEB2)
    # Nobody asks its system anything, so it is not waited for: only until it uses memory.
    on(a, WEB1)
    # Until the alert of the first time has ended, that it stops again is not news.
    until("the earlier alert ended", lambda: not any(x["key"] == f"vm_stopped:{WEB1}" for x in a.must("GET", "/alerts")["data"]["alerts"]), 180)
    make(a, "No memory", "vm_memory", "begins", "tell")
    time.sleep(35)
    uses = lambda: int(group(a, WEB1, "awk '$1 == \"anon\" {print $2}' memory.stat"))
    least = (4 if REHEARSE else 64) << 20
    try:
        used = until("it uses memory", lambda: (n := uses()) >= least and n, 240, 2)
        # Its group cannot have what the machine already uses, so the kernel ends it.
        group(a, WEB1, f"echo 0 > memory.swap.max; echo {used // 2} > memory.max")
        until("the kernel ends it", lambda: a.must("GET", f"/vms/{WEB1}")["status"] == "stopped", 90)
    except Failed as e:
        raise Broke(e)
    m = until("somebody is told", lambda: told("No memory"), 150)
    check(len(m) == 1 and "the system stops web-1 (100) for its memory" in m[0]["title"], "the message says it:", m)
    acted(a, "Second one", before + 1)
    runs(a, WEB2)


def too_many(a, web, work):
    make(a, "Keep one", "backup", "ok", "snapshot", of=[SMALL])
    for n in range(1, 4):
        a.must("POST", f"/vms/{SMALL}/backups")
        acted(a, "Keep one", n)
    a.must("POST", f"/vms/{SMALL}/backups")
    r = until("it pauses itself", lambda: (r := rule(a, "Keep one")) and r["halted"] and r, 60)
    check(r["paused"] and len(r["times"]) == 3, "the fourth time in an hour it does nothing and pauses itself:", r)
    taken = lambda: sum(x["name"].startswith("rule-") for x in a.must("GET", f"/vms/{SMALL}/snapshots"))
    check(taken() == 3, "there are three snapshots:", taken())
    until("there is an alert", lambda: alerted(f"scheduled:{r['id']}"), 120)
    web.go(f"{a.page()}/#/scheduled")
    web.reads("Paused itself")
    web.shot(f"{work}/5-paused.png")
    web.press("Actions for Keep one", exact=True)
    web.press("Go on with it")
    until("it goes on", lambda: not rule(a, "Keep one")["paused"], 30)
    a.must("POST", f"/vms/{SMALL}/backups")
    until("it acts again", lambda: taken() == 4, 60)


def sign_ins(a, web, work):
    status, v = a.api("POST", "/actions", {"name": "No", "on": {"all": True}, "zone": "UTC", "when": {"kind": "event", "event": "sign_in_failed", "how": "happens"}, "then": {"what": "stop", "machine": SMALL}})
    check(status == 400, "what anybody can cause touches no machine:", status, v)
    make(a, "Who is it", "sign_in_failed", "happens", "tell")
    # It begins with what comes after its first look.
    time.sleep(20)
    for _ in range(3):
        c = http.client.HTTPConnection("127.0.0.1", a.port, timeout=60)
        c.request("POST", "/api/login", json.dumps({"user": "nobody", "password": "not this one"}), {"x-oxhive": "1", "content-type": "application/json"})
        if (r := c.getresponse()).status != 401:
            raise Broke(f"a wrong password was answered with {r.status}")
    until("somebody is told", lambda: told("Who is it"), 120)
    time.sleep(40)
    m = told("Who is it")
    check(len(m) == 1 and "and 2 more" in m[0]["title"], "the three go in one message:", m)
    check("not this one" not in json.dumps(m), "without what was written as the password")


def power_cut(a, web, work):
    # One that runs when the power goes also stops without being asked to, and that is another matter.
    for v in a.must("GET", "/vms"):
        off(a, v["id"])
    make(a, "New one", "created", "ok", "tell")
    count = lambda: {r["name"]: len(r["times"]) for r in a.must("GET", "/actions")["rules"] if r["name"] != "New one"}
    before = count()
    blank(a, LATE, "late")
    time.sleep(3)
    a.cut_power()
    if told("New one"):
        raise Broke("the message had already gone when the power was cut")
    a.start()
    until("the page", lambda: a.api("GET", "/modules")[0] == 200, 240)
    m = until("what was waiting is told", lambda: told("New one"), 240)
    time.sleep(60)
    check(len(told("New one")) == 1 and "late (103) is created" in m[0]["title"], "once, after the cut:", told("New one"))
    check(before == count(), "and nothing of before is done again:", before, count())


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("deb", "image", "work"):
        p.add_argument(f"--{x}", required=True)
    p.add_argument("--rehearse", action="store_true")
    o = p.parse_args()
    os.makedirs(o.work, exist_ok=True)
    try:
        main(o)
    except (Failed, OSError, RuntimeError) as e:
        traceback.print_exc()
        broke.append(f"before or between the parts: {e}")
    say(f"FAIL: {len(failed)}, BROKE: {len(broke)}")
    for x in failed:
        say("FAIL", *x)
    for x in broke:
        say("BROKE", x)
    sys.exit(1 if failed else 2 if broke else 0)
