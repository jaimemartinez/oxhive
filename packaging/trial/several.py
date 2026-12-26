#!/usr/bin/env python3
"""Does what the chapters 60 to 63 of the guide say, with three separate servers and a fourth one that serves their drive: the page is pressed in a
browser, and the commands are read from the chapters.

    sudo packaging/trial/several.py --deb FILE --image IMAGE [--debug PROGRAM] [--only nodes,moves,...] [--rehearse]

The servers are those of servers.py. In a cut they lose what they had not flushed. IMAGE is a Debian or Ubuntu for the cloud. --debug is the
oxhive-vm built for tests, the only one that stops in the middle of a move where it is told; without it, that case is not tried. It ends
with 0 if everything was as the chapters say."""
import glob, json, os, re, statistics, subprocess, sys, time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from installed import wait
from servers import Failed, Servers, Trial, check, pace, running, runs_again, say, small_machine, until
from servers import protect as protected, together

GUIDE = os.path.join(HERE, "../../docs/guide")
DATA = "/var/lib/oxhive"
MIB = pace(1500, 600)
WEB, DB, OWN = 100, 101, 102


def block(chapter, words):
    """The piece of the chapter that has this text in it, as whoever reads it would copy it."""
    (page,) = glob.glob(f"{GUIDE}/{chapter}-*.md")
    found = [m[1] for m in re.finditer(r"^ *```\w+\n(.*?)^ *```$", open(page).read(), re.S | re.M) if words in m[1]]
    if len(found) != 1:
        raise Failed(f"chapter {chapter} has {len(found)} pieces with {words!r}")
    return found[0].strip()


def press(server, *what, good=True):
    """In the page of that server. What was read there."""
    r = subprocess.run(["node", f"{HERE}/several.mjs", *map(str, what)], env=os.environ | {"PAGE": server.page(), "PASSWORD": server.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    fine = r.returncode == 0
    check(fine == good, f"page of {server.name}:", *what, "" if fine == good else "\n" + r.stdout[-3000:])
    got = [json.loads(x) for x in re.findall(r"^READ (.*)$", r.stdout, re.M)]
    for g in got:
        say("    ", str(g).replace("\n", " | ")[:1200])
    return got


def fingerprint(server):
    return server.must("GET", "/nodes")["fingerprint"]


def where(id, *those):
    return [x.name for x in those if x.on and running(x, id)]


def ha(server):
    v = server.must("GET", "/ha")
    return v["ha"]["data"]


def told(server, id):
    """What high availability says of a machine."""
    m = next((m for m in ha(server)["machines"] if m["id"] == id), None)
    return m and m["text"]


def last(server, action):
    return next((t for t in sorted(server.must("GET", "/tasks"), key=lambda t: -t["id"]) if t["action"] == action), None)


def moved(server, id):
    """The task of the move that was just asked for, once it ends."""
    def ended():
        t = last(server, "migrate")
        return t and t["state"] in ("ok", "error") and t["started"] >= began and t
    began = time.time() - 60
    return until(f"machine {id} is moved", ended, 400)


# ---- Chapter 60 ----

def nodes(north, south, east, nas):
    for x in (north, south):
        got = press(x, "let-in")
        check(got == ["8445"], "it proposes the port 8445")
    keys = {x: press(x, "key")[0][-1] for x in (north, south)}
    check(all(keys[x] == fingerprint(x) for x in keys), "the key of the page is the one of the node")
    at = f"/at/{keys[south]}"
    press(north, "pair", "south", f"{south.ip}:8445", keys[south])
    time.sleep(8)
    say("paired on one side only:", north.api("GET", f"{at}/vms"))
    press(south, "pair", "north", f"{north.ip}:8445", keys[north])
    s, v = until("south refuses with its reason", lambda: (r := north.api("GET", f"{at}/vms"))[0] >= 400 and r, 30)
    check(v == json.loads(block(60, "south does not let this node manage it")), "before the third step:", s, v)
    press(north, "nodes", "Does not let itself be managed from here")
    press(south, "manage", "north", "As a viewer")
    check(until("north sees south", lambda: north.api("GET", f"{at}/vms")[0] == 200, 30), "as a viewer it looks")
    body = {"settings": {"name": "far", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]}
    s, v = north.api("POST", f"{at}/vms", body)
    check(s == 403, "and it makes nothing:", s, v)
    press(south, "manage", "north", "As an administrator")
    until("an administrator", lambda: north.must("GET", f"{at}/me"), 30)
    # Its task is in the node that does it, and there it is asked for, as the page does.
    s, v = north.api("POST", f"{at}/vms", body)
    if s != 202:
        raise RuntimeError(f"north makes a machine in south: {s} {v}")
    done = until("the machine is made in south", lambda: (t := north.api("GET", f"{at}/tasks/{v['task']}")[1])["state"] in ("ok", "error") and t, 120)
    check(done["state"] == "ok", "as an administrator north makes a machine in south:", done)
    t = last(south, "create")
    check(t and t["user"] == "admin@north", "what north does in south is written there under", t and t["user"])
    with_a_script(north, south)
    s, v = north.api("GET", f"{at}/users")
    check(s >= 400, "the users of south are not managed from north:", s, v)
    for m in south.must("GET", "/vms"):
        if m["settings"]["name"] in ("far", "far-too"):
            south.must("DELETE", f"/vms/{m['id']}")
    press(north, "nodes", "Reachable")
    s, v = north.api("DELETE", "/nodes/listen")
    check(s >= 400, "with a paired node the port is not closed:", v)
    south.shut_down()
    began = time.time()
    press(north, "nodes", "Not reachable", 90)
    say(f"not reachable {time.time() - began:.0f} s after it was off:", north.api("GET", f"{at}/vms"))
    south.start()
    until("south answers again", lambda: north.api("GET", f"{at}/vms")[0] == 200, 60)
    # The firewall of the other one.
    south.sh("nft 'add table inet trial; add chain inet trial in { type filter hook input priority 0; }; add rule inet trial in tcp dport 8445 drop'")
    until("the wall is noticed", lambda: north.api("GET", f"{at}/vms", limit=60)[0] != 200, 90)
    say("behind a firewall that drops:", north.api("GET", f"{at}/vms", limit=60))
    south.sh("nft delete table inet trial")
    code, said = north.run(f"curl -vk --max-time 10 https://{south.ip}:8445 2>&1")
    check(code == 35 and "no application protocol" in said, "curl gets there, and it is refused as the chapter says:", said.strip().split("\n")[-1])
    until("south answers again", lambda: north.api("GET", f"{at}/vms")[0] == 200, 60)
    east.sh("systemd-run -q --unit=taken python3 -m http.server 8445")
    # Before asking: if Oxhive is first, the port is its own.
    until("the port is taken", lambda: ":8445 " in east.sh("ss -ltn"), 20)
    s, v = east.api("PUT", "/nodes/listen", {"port": 8445})
    check(s >= 400 and "already uses port 8445" in str(v), "a port in use:", v)
    east.sh("systemctl stop taken")
    north.all.pair(north, south, east)
    press(north, "nodes", "east")


def with_a_script(north, south):
    """The two functions of chapter 72, in north, with something that south does: they follow the task where it is."""
    s, v = north.api("POST", "/account/tokens", {"password": north.first_password(), "name": "far", "days": 2, "access": {"role": "administrator", "vms": None}})
    key = next((x for x in v.values() if isinstance(x, str) and x.startswith("oxh_")), None) if isinstance(v, dict) else None
    if not key:
        raise RuntimeError(f"no token: {s}")
    north.sh("umask 077; cat >/root/oxhive.curl", input=f'header = "Authorization: Bearer {key}"\n')
    north.sh("cat >/root/ox.sh", input=block(72, "ox_do() {") + "\n")
    ask = lambda name: north.run(f"""export HOME=/root OXHIVE=http://127.0.0.1:8080; bash -c '. /root/ox.sh; ox_do POST /at/{fingerprint(south)}/vms "$1"; echo "code $?"' - '{json.dumps({"settings": {"name": name, "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})}'""", 120)[1].strip()
    said = ask("far-too")
    check("create: ok" in said and said.endswith("code 0"), "a script of north makes a machine in south, and waits until it is made:", said)
    check([m for m in south.must("GET", "/vms") if m["settings"]["name"] == "far-too"], "and it is there")
    said = ask("not a name")
    check(not said.endswith("code 0"), "what south refuses is not taken for done:", said)


# ---- Chapter 61 ----

def drive(north, south, east, nas):
    north.all.nfs(nas, on=[north, south, east], name="shared")
    small_machine(north, WEB, "web", location="shared")
    small_machine(north, DB, "db", location="shared")
    north.must("POST", "/vms", {"id": OWN, "settings": {"name": "own", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 3}]})
    disk = north.sh(f"find {DATA}/vms/{OWN} -name '*.qcow2'").strip()
    # What does not compress: the copy lasts, and it is known if it arrives whole.
    north.sh(f"head -c {MIB}M /dev/urandom >/var/tmp/data; chmod 644 /var/tmp/data; runuser -u oxhive -- qemu-io -f qcow2 -c 'write -s /var/tmp/data 64M {MIB}M' {disk}", 600)
    north.must("POST", f"/vms/{OWN}/power/start")


def moves(north, south, east, nas):
    check(where(WEB, north, south, east) == ["north"], "web runs in north")
    press(north, "migrate", WEB, "south")
    t = moved(north, WEB)
    check(t["state"] == "ok" and where(WEB, north, south, east) == ["south"], "web is now only in south:", t["message"])
    press(south, "migrate", WEB, "north")
    t = moved(south, WEB)
    check(t["state"] == "ok" and where(WEB, north, south, east) == ["north"], "and back:", t["message"])
    pauses = {}
    here, there = north, south
    for mbit in (None, 1000):
        for x in (north, south, nas):
            x.slow_wire(mbit)
        for _ in range(pace(8, 2)):
            r = here.must("POST", f"/vms/{WEB}/migrate", {"node": fingerprint(there)}, 400)
            pauses.setdefault(mbit, []).append(int(re.search(r"stopped for (\d+) ms", r["message"])[1]))
            here, there = there, here
    for mbit, p in pauses.items():
        say(f"pauses with {mbit or 'no'} limit of Mbit/s: median {statistics.median(p):.0f} ms, worst {max(p)} ms:", *p)
    for x in (north, south, nas):
        x.slow_wire()
    check(where(WEB, north, south, east) == ["north"], "web is in north")

    s, v = north.api("POST", f"/vms/{OWN}/migrate/check", {"node": fingerprint(south)}, 60)
    check(s == 200 and not v["reasons"] and "data folder of this node" in str(v), "own can move, and its disk is copied:", v)
    sums = north.sh("sha256sum </var/tmp/data", 120)
    # The network is cut in the middle of the copy.
    north.slow_wire(300)
    press(north, "migrate", OWN, "south")
    until("it copies", lambda: (north.must("GET", f"/vms/{OWN}").get("migration") or {}).get("done", 0) > 100 << 20, 120)
    began = time.time()
    north.all.cut_between(north, south)
    t = moved(north, OWN)
    check(t["state"] == "error" and where(OWN, north, south, east) == ["north"], f"cut in the middle, it is given up after {time.time() - began:.0f} s and own goes on in north:", t["message"])
    check(north.must("GET", f"/vms/{OWN}")["status"] == "running", "it runs, and it is not stopped halfway")
    north.all.mend_between(north, south)
    north.slow_wire()
    until("south keeps nothing of it", lambda: not south.must("GET", "/nodes")["moves"] and OWN not in [m["id"] for m in south.must("GET", "/vms")], 200)
    press(north, "migrate", OWN, "south")
    t = moved(north, OWN)
    check(t["state"] == "ok" and where(OWN, north, south, east) == ["south"], "the second time it arrives:", t["message"])
    south.must("POST", f"/vms/{OWN}/power/stop")
    disk = south.sh(f"find {DATA}/vms/{OWN} -name '*.qcow2'").strip()
    south.sh(f"qemu-img convert -O raw {disk} /var/tmp/raw", 300)
    check(south.sh(f"dd if=/var/tmp/raw bs=1M skip=64 count={MIB} status=none | sha256sum", 200) == sums, "with all its data")
    check(north.run(f"ls {DATA}/vms/{OWN}")[0] != 0, "and north keeps no disk of it")
    south.sh("rm -f /var/tmp/raw")
    south.must("POST", f"/vms/{OWN}/snapshots", {"name": "before"})
    s, v = south.api("POST", f"/vms/{OWN}/migrate/check", {"node": fingerprint(north)}, 60)
    check("It has snapshots, which would be lost: before. Delete them first" in str(v), "with a snapshot it says so:", v.get("reasons") if isinstance(v, dict) else v)
    south.must("DELETE", f"/vms/{OWN}")
    north.sh("rm -f /var/tmp/data")


def unsettled(north, south, east, nas):
    """One node is lost in the very moment of handing over, and does not come back."""
    if not A.debug:
        raise RuntimeError("without --debug, no move is stopped halfway")
    for x in (north, south):
        x.sh("cp /usr/lib/oxhive/oxhive-vm /root/oxhive-vm; systemctl stop oxhive")
        x.put(A.debug, "/usr/lib/oxhive/oxhive-vm")
        x.sh("chmod 755 /usr/lib/oxhive/oxhive-vm; systemctl start oxhive")
        until("its page", lambda: x.api("GET", "/vms")[0] == 200, 90)
    vm = 110
    small_machine(north, vm, "handed", location="shared")

    def runs(*those):
        """Where its processor goes. There may be a QEMU that is stopped, waiting for the other node: that one does not run."""
        said = {x.name: x.api("GET", f"/vms/{vm}") for x in those if x.on}
        return [name for name, (s, v) in said.items() if s == 200 and v["status"] == "running"]
    for point, stops, lost, left, at, button in (("source handed", north, south, north, "unsettled", "Keep it here"), ("target received", south, north, south, "arrived", "Start it here")):
        if not runs(north):
            here = next(x for x in (north, south) if vm in [m["id"] for m in x.must("GET", "/vms")])
            if here is south:
                here.must("POST", f"/vms/{vm}/migrate", {"node": fingerprint(north)}, 400)
            if not runs(north):
                north.must("POST", f"/vms/{vm}/power/start")
        stops.sh(f"echo -n '{point}' >{DATA}/stop-at; chown oxhive {DATA}/stop-at; rm -f {DATA}/stopped-at")
        north.api("POST", f"/vms/{vm}/migrate", {"node": fingerprint(south)})
        until(point, lambda: stops.run(f"test -e {DATA}/stopped-at")[0] == 0, 200)
        lost.cut_power()
        left.sh(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
        time.sleep(pace(20, 4))
        check(runs(north, south) == [], f"{point}, and the other one is lost: it runs nowhere", runs(north, south), "with a QEMU that waits in", where(vm, north, south))
        press(left, at, vm)
        s, v = left.api("POST", f"/vms/{vm}/power/start")
        time.sleep(5)
        check(not runs(left), "nobody can start it by mistake:", s, v, last(left, "start"))
        press(left, at, vm, button)
        time.sleep(5)
        if not runs(left):
            left.must("POST", f"/vms/{vm}/power/start")
        check(runs(left) == [left.name], f"after {button!r} it runs in {left.name}")
        lost.start()
        lost.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
        time.sleep(pace(60, 10))
        check(runs(north, south) == where(vm, north, south) == [left.name], "the other one is back, and the machine runs once, where it was decided:", where(vm, north, south))
        has = [x.name for x in (north, south) if vm in [m["id"] for m in x.must("GET", "/vms")]]
        check(has == [left.name], "and only one node has it:", has)
    for x in (north, south):
        for m in x.must("GET", "/vms"):
            if m["id"] == vm:
                x.task("POST", f"/vms/{vm}/power/stop")
                x.must("DELETE", f"/vms/{vm}")
        x.sh("systemctl stop oxhive; cp /root/oxhive-vm /usr/lib/oxhive/oxhive-vm; systemctl start oxhive")
        until("its page", lambda: x.api("GET", "/vms")[0] == 200, 90)


# ---- Chapter 62 ----

def cluster(north, south, east, nas):
    """With the commands of the chapter, and nothing else than the addresses changed."""
    ours = lambda text: text.replace("192.0.2.11", north.ip).replace("192.0.2.12", south.ip)
    shown = press(north, "commands", "/cluster", "How to make a cluster…")
    check(shown and any("oxhive-cluster --data /var/lib/oxhive/cluster init --name north" in t for t in shown[0]), "the page gives the command to make it")
    add = lambda x, text: x.sh("cat >>/etc/oxhive/oxhive.toml; systemctl restart oxhive", input="\n" + text + "\n")
    code, said = north.run(block(62, "oxhive/cluster invite"))
    check(code != 0, "an invitation before there is a cluster:", said.strip())
    said = north.sh(ours(block(62, " init --name north")))
    check(said.strip() == block(62, "Cluster created."), "the first one:", said.strip())
    code, said = north.run(block(62, "oxhive/cluster invite"))
    check("start `oxhive-cluster serve` first" in said, "an invitation before its service:", said.strip())
    add(north, block(62, 'name = "cluster"'))
    for x in (south, east):
        invite = until("an invitation", lambda: north.sh(block(62, "oxhive/cluster invite"))).strip()
        say("the invitation says:", re.sub(r"\S{40,}", "(hidden)", invite).replace("\n", " | "))
        line = max(invite.split(), key=len)
        join = ours(block(62, " join - ")).replace("--name south", f"--name {x.name}").replace(south.ip, x.ip)
        code, said = x.run(join, 90, input=line[:-9] + "\n")
        check(code != 0 and "copy all of it" in said, "a piece of the invitation is not enough:", said.strip())
        said = x.sh(join, 90, input=line + "\n")
        say(f"{x.name} joins:", said.strip().replace("\n", " | "))
        add(x, block(62, 'name = "cluster"'))
    north.all.wait_cluster(north, south, east)
    press(north, "cluster", "Has quorum, 3 nodes, tolerates 1 failure")
    shown = press(north, "commands", "/availability", "How to turn it on…")
    check(shown and block(62, 'name = "ha"') in [t.strip() for t in shown[0]], "the page gives the same lines as the chapter")
    for x in (north, south, east):
        add(x, block(62, 'name = "ha"'))
    north.all.wait_cluster(north, south, east)
    until("high availability answers in all", lambda: all(x.must("GET", "/ha")["ha"]["state"] == "ok" for x in (north, south, east)), 90)
    # What each one gives, asked in another node than the one that says it.
    gives = lambda x: next(n["capacity"]["memory_mib"] for n in east.must("GET", "/cluster")["data"]["nodes"] if n["name"] == x.name)
    has = int(south.sh("awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo"))
    check(gives(south) == has, "without a figure it gives what it has:", gives(south), has)
    for said, wanted in ((block(62, " memory 32768").replace("32768", "2000"), 2000), (block(62, " memory 32768").replace("32768", "automatic"), has)):
        say(south.sh(said).strip())
        check(wait(lambda: gives(south) == wanted, 90), "in a minute the others know it, and nothing was restarted:", gives(south), wanted)


def protect(north, south, east, nas):
    for id, name, order in ((WEB, "web", 5), (DB, "db", 1)):
        if where(id, north) != ["north"]:
            north.must("POST", f"/vms/{id}/power/start")
        press(north, "protect", name, order)
    settle(north, south, east)
    press(north, "availability", "2 of 2 machines would start on another node now", 90)
    say(json.dumps(ha(north))[:1500])


def settle(*those, count=2, limit=240):
    """Everybody votes, the nodes that came back can receive, and all the protected machines run once with somewhere to go."""
    s = those[0].all
    s.wait_cluster(*those)
    until("all are protected and have somewhere to go", lambda: (l := ha(those[0])["machines"]) and len(l) == count and all(m["could_start_on"] for m in l) and all(len(where(m["id"], *those)) == 1 for m in l), limit, 1)


def holder(id, *those):
    return next(x for x in those if where(id, x))


def losing(north, south, east, nas):
    all = (north, south, east)
    took = []
    for turn in range(pace(3, 1)):
        x = holder(WEB, *all)
        rest = [o for o in all if o is not x]
        x.cut_power()
        began = time.time()
        say("what was not flushed:", x.root.lost())
        time.sleep(8)
        say(f"  {told(rest[0], WEB)}")
        y, after = runs_again(WEB, *rest, since=began)
        took.append(after)
        say(f"{x.name} without power: web runs in {y} after {took[-1]:.0f} s")
        until("and db runs", lambda: where(DB, *rest), 200)
        if not turn:
            press(rest[0], "availability", "If one more", 60)
            say(str(rest[0].must("GET", "/ha"))[:200])
        x.start()
        settle(*all)
        check(len(where(WEB, *all)) == len(where(DB, *all)) == 1, f"{x.name} is back, and each machine runs once")
    # Not half a minute: the server of the drive keeps the locks of a node that lost its power for 90 s more (docs/HA.md).
    check(max(took) < 180, "it took, in seconds:", *(f"{t:.0f}" for t in took))

    # The network of one: it ends its machines before anybody else starts them.
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    seen = {}
    x.cut_wire()
    began = time.time()
    while time.time() - began < 200 and not ("there" in seen and "ended" in seen):
        here, there = where(WEB, x), where(WEB, *rest)
        now = time.time() - began
        if here and there:
            check(False, "it runs in two nodes at once")
        if not here:
            seen.setdefault("ended", now)
        if there:
            seen.setdefault("there", now)
        time.sleep(0.1)
    check(seen.get("ended", 99) < seen.get("there", 0), "with its network cut, its node ended it and then another one started it, after", {k: round(v, 1) for k, v in seen.items()})
    say("  the node that is cut off says:", told(x, WEB), "|", str(ha(x)["problems"])[:600])
    x.mend_wire()
    settle(*all)
    check(len(where(WEB, *all)) == 1, "with its network again, it runs once")


def majority(north, south, east, nas):
    all = (north, south, east)
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    north.all.cut_power(*rest)
    began = time.time()
    until("its own node ends it", lambda: not where(WEB, x), 60, 0.2)
    say(f"two of three without power: {x.name} ended web after {time.time() - began:.0f} s")
    time.sleep(10)
    s, t = x.task("POST", f"/vms/{WEB}/power/start")
    check(s >= 400 or t["state"] == "error", "and nobody starts it there:", t)
    check(not where(WEB, x), "it does not run")
    began = time.time()
    north.all.start(*rest)
    until("both run again", lambda: len(where(WEB, *all)) == len(where(DB, *all)) == 1, 300, 0.5)
    say(f"the two are back: both machines run by themselves {time.time() - began:.0f} s after they were switched on")
    settle(*all)

    north.all.cut_power(*all)
    time.sleep(5)
    began = time.time()
    north.all.start(*all)
    until("both run again", lambda: len(where(WEB, *all)) == len(where(DB, *all)) == 1, 300, 0.5)
    say(f"all without power and back: both run {time.time() - began:.0f} s after the servers were switched on")
    settle(*all)

    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    north.all.cut_power(*all)
    began = time.time()
    north.all.start(*rest)
    y, took = runs_again(WEB, *rest, since=began)
    runs_again(DB, *rest, since=began)
    say(f"all without power, and the node of web stays off: it runs in {y} {took:.0f} s after the servers were switched on")
    x.start()
    settle(*all)
    check(len(where(WEB, *all)) == len(where(DB, *all)) == 1, "each one runs once")


def all_undecided(server):
    return all(m["undecided"] for m in ha(server)["machines"])


def hear(nas, *those):
    """The program of chapter 72 in another computer, and its lines in each node. What it wrote, when it is called."""
    nas.sh("mkdir -p /srv/hook; cat >/srv/hook/hook.py", input=block(72, "class Hook").replace('("127.0.0.1", 9000)', '("0.0.0.0", 9000)') + "\n")
    nas.sh("""head -c 24 /dev/urandom | base64 >/srv/hook/hook.secret
        systemd-run -q --unit=of-trial-hook -p WorkingDirectory=/srv/hook -p StandardOutput=append:/srv/hook/out python3 /srv/hook/hook.py""")
    lines, secret = block(72, 'name = "operations"').replace("127.0.0.1", nas.ip), nas.sh("cat /srv/hook/hook.secret")
    for x in those:
        x.sh("install -o root -g oxhive -m 640 /dev/stdin /etc/oxhive/hook.secret", input=secret)
        # One after another, because the machines of a protected node stop if it is closed for long.
        x.sh("cat >>/etc/oxhive/watch.toml; systemctl restart oxhive", input="\n" + lines + "\n")
        until(f"the alerts of {x.name}", lambda: x.api("GET", "/alerts")[1]["state"] == "ok", 120)
        x.must("POST", "/alerts/destinations/operations/test")
    told = lambda: nas.sh("cat /srv/hook/out 2>/dev/null; true").splitlines()
    until("a test message of each one", lambda: len([l for l in told() if "Test message" in l]) >= len(those), 120)
    return told


def trouble(north, south, east, nas):
    """The part 11 of chapter 80: what each node says of a wire, a node and a disk that fail, and why a machine would not start elsewhere."""
    all = (north, south, east)

    def says(server, words, limit=60):
        seen = [""]

        def there():
            seen[0] = json.dumps([server.api("GET", x)[1] for x in ("/nodes", "/cluster", "/ha", "/alerts")])
            return words in seen[0]
        try:
            good = until(words, there, pace(limit, min(limit, 90)), 1)
        except Exception:
            good = False
        return check(good, f"{server.name} says {words!r}", "" if good else seen[0][-1500:], lasting=limit > 90)

    told = hear(nas, *all)
    settle(*all)

    since = [0]

    def arrives(status, severity, title, limit):
        """The message, and not only the page: one that came after what was caused now."""
        try:
            line = until(title, lambda: next((l for l in told()[since[0]:] if l.startswith(f"{status} | {severity} | ") and title in l), None), pace(limit, min(limit, 90)), 2)
        except Failed:
            line = None
        check(line, "it was told in a message:", status, title, "" if line else told()[-6:], lasting=limit > 90)

    # Only two of them do not see each other.
    north.all.cut_between(north, south)
    ping = lambda a, b: a.run(f"ping -c 1 -W 2 {b.ip}")[0] == 0
    check(not ping(north, south) and ping(north, east) and ping(south, east), "from a third one it is seen that the fault is between two")
    time.sleep(pace(40, 6))
    say("north, of the others:", json.dumps(north.must("GET", "/nodes"))[:900])
    check(len(where(WEB, *all)) == len(where(DB, *all)) == 1, "each machine runs once", told(east, WEB))
    north.all.mend_between(north, south)
    settle(*all)

    # One that is hung: its machines may only start elsewhere when it can no longer be running them.
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    x.freeze()
    began = time.time()
    _, took = runs_again(WEB, *rest, since=began)
    say(f"{x.name} hung: web runs in another after {took:.0f} s")
    x.thaw()
    until("the one that wakes up ends its own", lambda: not where(WEB, x), 60, 0.1)
    settle(*all)
    check(len(where(WEB, *all)) == 1, "it runs once")

    # A disk that takes long to write.
    x = next(o for o in all if o is not holder(WEB, *all))
    since[0] = len(told())
    x.slow_disk("root", writes=6)
    says(x, f"The disk of {x.name} is too slow for the cluster", 400)
    arrives("started", "warning", f"The disk of {x.name} is too slow for the cluster", 200)
    x.slow_disk("root")
    settle(*all)

    # All the disks that vote: they hear each other, and nothing is saved.
    for o in all:
        o.slow_disk("root", writes=1)
    says(x, "The cluster does not save changes", 400)
    arrives("started", "critical", "The cluster does not save changes", 200)
    for o in all:
        o.slow_disk("root")
    settle(*all)

    arrives("ended", "critical", "The cluster does not save changes", 300)
    arrives("ended", "warning", "is too slow for the cluster", 700)

    # With one node off, one more is too many.
    x = next(o for o in all if o not in (holder(WEB, *all), holder(DB, *all)))
    seen = holder(WEB, *all)
    since[0] = len(told())
    x.shut_down()
    until("it is known that nobody could decide", lambda: all_undecided(seen), 120, 1)
    press(seen, "availability", "Too few nodes would be left to decide it", 60)
    check(len(where(WEB, *all)) == 1, "and meanwhile the machines run")
    # Others were off before, so by its name.
    arrives("started", "critical", f"Node {x.name} does not answer", 300)
    x.start()
    settle(*all)
    arrives("ended", "critical", f"Node {x.name} does not answer", 300)

    # Why a machine has nowhere to go.
    def why(id):
        m = next(m for m in ha(north)["machines"] if m["id"] == id)
        return json.dumps([m["text"], m["cannot"]])

    def reason(id, words):
        try:
            good = until(words, lambda: words in why(id), 90, 1)
        except Exception:
            good = False
        check(good, f"machine {id}, why not: {words!r}", "" if good else why(id))
    north.must("POST", "/vms", {"id": 150, "settings": {"name": "alone", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    said = north.api("PUT", "/ha/machines/150", {"order": 9})
    check(said[0] == 409 and "it is off: start it first" in str(said[1]), "one that is off is not protected:", said)
    north.must("POST", "/vms/150/power/start")
    said = north.api("PUT", "/ha/machines/150", {"order": 9})
    check("it is off" not in str(said[1]), "and one that has just started is not taken for one that is off:", said)
    time.sleep(5)
    if "it is off" in str(said[1]):
        said = north.api("PUT", "/ha/machines/150", {"order": 9})
    say("protecting one whose disk is in the data folder:", said)
    if said[0] < 300:
        reason(150, "is in the data folder of this node, which no other node sees")
    else:
        check("is in the data folder of this node, which no other node sees" in str(said[1]), "it says why")
    north.must("POST", "/vms", {"id": 151, "settings": {"name": "keys", "cores": 1, "memory_mib": 256, "networks": [], "firmware": "uefi"}, "disks": [{"size_gib": 1, "location": "nas"}]})
    north.must("PUT", "/vms/151/security", {"secure_boot": False, "tpm": True})
    north.must("POST", "/vms/151/power/start")
    time.sleep(5)
    said = north.api("PUT", "/ha/machines/151", {"order": 9})
    say("protecting one with a TPM:", said)
    if said[0] < 300:
        reason(151, "It has a TPM, and its keys are only on this node")
    else:
        check("It has a TPM, and its keys are only on this node" in str(said[1]), "it says why")

    # A location that only one node has.
    nas.sh("mkdir -p /srv/oxhive/few && chown $(stat -c %u /srv/oxhive/nas) /srv/oxhive/few && echo '/srv/oxhive/few 10.213.78.0/24(rw,sync,no_subtree_check)' >>/etc/exports && exportfs -ra")
    north.must("POST", "/shares", {"name": "few", "kind": "nfs", "server": nas.ip, "folder": "/srv/oxhive/few", "safe_writes": "yes"})
    # Its disk is empty, so it writes nothing: one that writes would be stopped by what is done to its file below.
    north.must("POST", "/vms", {"id": 152, "settings": {"name": "few", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1, "location": "few"}]})
    north.must("POST", "/vms/152/power/start")
    protected(north, 152, 9)
    reason(152, "This node does not have the storage location of disk 0")
    for o in (south, east):
        o.must("POST", "/shares", {"name": "few", "kind": "nfs", "server": nas.ip, "folder": "/srv/oxhive/few", "safe_writes": "yes"})
    until("connected there too, it could start", lambda: next(m for m in ha(north)["machines"] if m["id"] == 152)["could_start_on"], 90, 1)
    say("connected there too, it could start in", next(m for m in ha(north)["machines"] if m["id"] == 152)["could_start_on"])

    # Another user number: the server of the drive does not let it write.
    disk = nas.sh("find /srv/oxhive/few -name 'few-0-*.qcow2'").strip()
    owner = nas.sh(f"stat -c %u:%a {disk}").strip().split(":")
    nas.sh(f"chown 4321 {disk}; chmod 600 {disk}")
    reason(152, "Disk 0 cannot be opened to write")
    nas.sh(f"chown {owner[0]} {disk}; chmod {owner[1]} {disk}")
    until("with its own number again, it could start", lambda: next(m for m in ha(north)["machines"] if m["id"] == 152)["could_start_on"], 90, 1)

    # Two nodes that say the same name to the server of the drive: one gets the name of the other, and both start again.
    south.sh("hostnamectl set-hostname north")
    south.restart()
    north.all.wait_cluster(*all)
    reason(152, "the same host name for the NFS server")
    south.sh("hostnamectl set-hostname south")
    south.restart()
    until("with a name of its own again, it could start", lambda: "south" in next(m for m in ha(north)["machines"] if m["id"] == 152)["could_start_on"], 120, 1)
    for id in (150, 151, 152):
        north.api("DELETE", f"/ha/machines/{id}")
        until(f"{id} is no longer protected", lambda: id not in [m["id"] for m in ha(north)["machines"]], 60)
        north.must("POST", f"/vms/{id}/power/stop")
        north.must("DELETE", f"/vms/{id}")
    settle(*all)


def orders(north, south, east, nas):
    """An ordered shutdown, a machine that somebody switches off, and one that fails with its node well."""
    all = (north, south, east)
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    began = time.time()
    x.shut_down()
    off = time.time() - began
    _, took = runs_again(WEB, *rest, since=began)
    say(f"`systemctl poweroff` of {x.name}: it was off after {off:.0f} s, and web ran in another after {took:.0f} s")
    x.start()
    settle(*all)
    x = holder(WEB, *all)
    x.must("POST", f"/vms/{WEB}/power/stop")
    time.sleep(pace(60, 8))
    check(not where(WEB, *all), "one that somebody switches off stays off:", told(x, WEB))
    x.must("POST", f"/vms/{WEB}/power/start")
    settle(*all)
    # Its process ends by itself, one time after another. It is one of these machines, inside of one of these servers.
    seen = []
    for _ in range(pace(5, 2)):
        x = holder(WEB, *all)
        began = time.time()
        x.sh(f"kill -9 $(pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{WEB}( |$)')")
        until("it is gone", lambda: not where(WEB, x) or time.time() - began > 3, 10, 0.1)
        until("it starts again", lambda: where(WEB, *all), 400, 0.3)
        seen.append(f"{holder(WEB, *all).name} after {time.time() - began:.0f} s")
        time.sleep(3)
    say("it failed in", x.name, "and it started again in:", *seen)
    settle(*all, limit=600)


# ---- Chapter 63 ----

def maintenance(north, south, east, nas):
    all = (north, south, east)
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    if where(DB, x) != [x.name]:
        o = holder(DB, *all)
        s, v = o.task("POST", f"/vms/{DB}/migrate", {"node": fingerprint(x)})
        check("protected here by high availability" in str(v), "a protected machine is not moved by hand:", v)
        o.must("DELETE", f"/ha/machines/{DB}")
        until("it can be moved", lambda: not o.must("POST", f"/vms/{DB}/migrate/check", {"node": fingerprint(x)})["reasons"], 60)
        o.must("POST", f"/vms/{DB}/migrate", {"node": fingerprint(x)}, 400)
        protected(x, DB)
        settle(*all)
    x.must("POST", f"/vms/{DB}/disks/0/move", {"location": None}, 400)
    (said,) = press(x, "plan")
    check("db (101) cannot leave" in said and "is in the data folder of this node" in said, "with the disk of db in the data folder, it cannot be emptied")
    press(x, "availability", "It would stay off")
    x.must("POST", f"/vms/{DB}/disks/0/move", {"location": "shared"}, 400)
    settle(*all)
    said = press(x, "empty")
    check(said and "without stopping it" in said[0], "after moving it, there is a plan")
    began, lines = time.time(), []

    def empty():
        m = ha(x)["maintenance"].get(str(ha(x)["node"]))
        if m and m["note"] not in lines:
            lines.append(m["note"])
        return m and m["phase"] in ("ready", "Ready") and m
    until("it is empty", empty, 400, 0.3)
    say(f"empty after {time.time() - began:.0f} s:", *(f"\n        {l}" for l in lines))
    press(x, "availability", "Empty: it can be switched off")
    check(where(WEB, x) == where(DB, x) == [] and len(where(WEB, *rest)) == len(where(DB, *rest)) == 1, "both run elsewhere")
    x.shut_down()
    time.sleep(pace(40, 6))
    check(len(where(WEB, *rest)) == len(where(DB, *rest)) == 1, "it is really off, and the machines go on")
    press(rest[0], "availability", "Not seen")
    x.start()
    north.all.wait_cluster(*all)
    press(x, "availability", "Empty: it can be switched off", 90)
    press(x, "end", x.name)
    press(x, "availability", "Working")
    time.sleep(pace(70, 8))
    check(not where(WEB, x) and not where(DB, x), "nothing returned by itself")


def waiting(north, south, east, nas):
    """A container, and a machine that could leave when the plan was made and later cannot."""
    all = (north, south, east)
    x = holder(WEB, *all)
    rest = [o for o in all if o is not x]
    settle(*all)
    box(x)
    (said,) = press(x, "plan")
    check("cache" in said, "the plan names the container")
    # The other two stop receiving moves: their firewall drops the port of the paired nodes, not the one of the cluster.
    plan = x.must("POST", "/ha/plan")
    check(not plan["blockers"], "there is a plan", plan["blockers"])
    for o in rest:
        o.sh("nft 'add table inet trial; add chain inet trial in { type filter hook input priority 0; }; add rule inet trial in tcp dport 8445 drop'")
    x.must("POST", "/ha/maintenance", {"plan": plan["id"], "accept_risk": True})
    press(x, "availability", "Waiting for you", 400)
    check(where(WEB, x) == [x.name], "it was not shut down")
    began = time.time()
    press(x, "shut-down", x.name)
    until("it runs elsewhere", lambda: where(WEB, *rest), 200, 0.2)
    say(f"shut down and started elsewhere, {time.time() - began:.0f} s after it was asked for")
    for o in rest:
        o.sh("nft delete table inet trial")
    press(x, "availability", "still runs here", 300)
    until("nothing else runs in it", lambda: not where(DB, x), 300)
    (one,) = [c for c in x.must("GET", "/containers")["data"] if c["settings"]["name"] == "cache"]
    x.must("POST", f"/containers/{one['id']}/power/stop")
    press(x, "availability", "Empty: it can be switched off", 120)
    press(x, "end", x.name)
    settle(*all)


def box(x):
    x.sh("systemctl enable --now oxhive-box || true")
    x.must("POST", "/containers/images", {"reference": "docker.io/library/redis:7-alpine"}, 400)
    x.must("POST", "/containers", {"image": "docker.io/library/redis:7-alpine", "settings": {"name": "cache", "cpu": 50, "memory_mib": 128, "disk_gib": 1}}, 200)
    (one,) = [c for c in x.must("GET", "/containers")["data"] if c["settings"]["name"] == "cache"]
    x.must("POST", f"/containers/{one['id']}/power/start")


def apart(north, south, east, nas):
    """The end of chapter 60: without cluster it would be only this. Here, what the page says."""
    press(north, "unpair", "east")
    press(east, "unpair", "north")
    check(len(north.must("GET", "/nodes")["nodes"]) == 1, "east is no longer paired with north")
    s, v = north.api("GET", f"/at/{fingerprint(east)}/vms")
    check(s >= 400, "and north does not reach it:", s, v)
    say("where the machines are:", where(WEB, north, south, east), where(DB, north, south, east))
    check(len(where(WEB, north, south, east)) == 1, "its machines are not touched")


PARTS = [nodes, drive, moves, unsettled, cluster, protect, losing, majority, trouble, orders, maintenance, waiting, apart]
# Without these, what comes after proves nothing.
BASE = [drive, cluster, protect]
NEEDS = {moves: [drive], unsettled: [drive], protect: [drive, cluster], apart: [drive], **{f: BASE for f in (losing, majority, trouble, orders, maintenance, waiting)}}


def joined(north, south, east, nas):
    """What `nodes` leaves for the parts after it, without its page, when it did not get to its end."""
    three = (north, south, east)
    if off := [x for x in three if not x.on]:
        north.all.start(*off)
    for x in three:
        x.run("nft delete table inet trial; systemctl stop taken")
        until(f"the page of {x.name}", lambda: x.api("GET", "/nodes")[0] == 200, 120)
    north.all.pair(*three)
    for x in three:
        for o in x.must("GET", "/nodes")["nodes"]:
            x.must("PUT", f"/nodes/{o['fingerprint']}/manage", {"role": "administrator"})
    until("each one reaches the others", lambda: all(x.api("GET", f"/at/{fingerprint(o)}/vms")[0] == 200 for x in three for o in three if x is not o), 90)


if __name__ == "__main__":
    T = Trial(__doc__, PARTS, needs=NEEDS, minutes=30, debug="the oxhive-vm built for tests")
    A = T.options

    def after(part, those, good):
        if part is nodes and not good:
            joined(*those)
        elif not good:
            for x in those[:3]:
                if x.on:
                    x.thaw()
                    x.slow_disk("root")
                    say(x.name, json.dumps(x.api("GET", "/ha"))[:1500])
            # What it cut, slowed or left without power would break the next one too.
            S.pairs.clear()
            for x in those:
                x.mend_wire()
                x.slow_wire()
            if off := [x for x in those[:3] if not x.on]:
                S.start(*off)
            for x in those[:3]:
                x.run("nft delete table inet trial")
            if protect in T.done and protect not in T.lost:
                settle(*those[:3])
    with T, Servers(["north", "south", "east", "nas"], image=T.image, memory={"nas": 1024, None: 3072}, cpus={"nas": 1, None: 2}, work=T.work, root_forgets=0.5) as S:
        those = [S[n] for n in ("north", "south", "east", "nas")]
        S.install(T.deb, on=those[:3])
        # What the chapters and docs/CONTAINERS.md ask for, and is not in the package: a firewall, and containers.
        together(lambda x: x.packages("nftables", "curl", "runc", "xz-utils", "dmsetup", "jq"), those[:3])
        S.need("nft", "curl", "jq", "ping", "runc", "xz", "dmsetup", "python3", "pgrep", "qemu-io", "qemu-img", "swtpm", "systemd-run", on=those[:3])
        say("three servers with Oxhive, and one with a drive; machines inside have KVM:", those[0].kvm)
        if not T.wants(nodes):
            joined(*those)
        T.run(*those, after=after)
    T.end()
