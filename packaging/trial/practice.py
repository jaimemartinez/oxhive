#!/usr/bin/env python3
"""The exercises of the guide, done in the way that their answers say, with a Linux inside the machines. The fourth one, which is a script, is in
everyday.py, where a person has their token. The sixth is on paper.

    sudo packaging/trial/practice.py --deb FILE --image DEBIAN [--only copies,shop,monday,electrician]

Separate servers of servers.py: one for the first three, and a cluster of three with a network drive for the fifth. It ends with 1 if something was
not as the chapter says (FAIL), and with 2 if the trial itself broke and proves nothing (BROKE)."""
import argparse, json, os, secrets, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import installed
from inside import OBEYS, Inside, image, machine
from servers import Failed, Servers, check, failed, protect, running, say, small_machine, until

installed.failed = failed
broke = []
WEB, TESTS = 100, 101
WAY = lambda id: [{"mode": "user", "forwards": [{"host": 20000 + id, "guest": 99}]}]


def order(s, id, command, limit=60):
    """Inside of a machine, through its published port."""
    s.sh(f"cat >/root/order-{id}", input=command)
    return s.run(f"curl -sS -m {limit} -D /root/head-{id} --data-binary @/root/order-{id} http://127.0.0.1:{20000 + id}/ && grep -qi '^x-code: 0' /root/head-{id}", limit + 10)


def boots(s, id):
    until(f"machine {id} obeys", lambda: order(s, id, "true", 5)[0] == 0, 600, 2)


def gone(s, *ids):
    for id in ids:
        s.task("POST", f"/vms/{id}/power/stop")
        s.must("DELETE", f"/vms/{id}")


# ---- 1. The file that was in no copy ----

def copies(s):
    machine(s, 110, "shop", WAY(110), 768)
    s.must("POST", "/vms/110/power/start")
    boots(s, 110)
    orders = lambda id=110: order(s, id, "cat /root/orders")[1].split("\n")[:-1]
    write = lambda n: order(s, 110, f"echo order {n} >>/root/orders; sync")
    last = lambda: max((b for b in s.must("GET", "/backups")["items"] if b["vm"] == 110), key=lambda b: b["created"])["id"]
    order(s, 110, "head -c 100000 /dev/urandom | base64 >/root/invoices; sync")
    sum_of = lambda: order(s, 110, "sha256sum </root/invoices")[1].split()[0]
    want = sum_of()
    write(1)
    s.must("POST", "/vms/110/snapshots", {"name": "before"})
    write(2)
    s.must("POST", "/vms/110/backups", None, 900)
    first = last()
    write(3)
    order(s, 110, "rm /root/invoices; sync")

    # The file by itself, out of the backup.
    volumes = s.must("GET", f"/backups/{first}/files")
    look = lambda n, node=None: s.must("GET", f"/backups/{first}/files/{n}" + (f"?node={node}" if node is not None else ""))["items"]
    n, root = next((n, i) for n, v in enumerate(volumes) if not v.get("problem") for i in look(n) if i["name"] == "root")
    file = next(i for i in look(n, root["node"]) if i["name"] == "invoices")
    s.api("GET", "/vms")
    s.sh(f"cat >/root/cookie && curl -sS --fail -K /root/cookie -o /root/invoices 'http://127.0.0.1:8080/api/backups/{first}/files/{n}/{file['node']}?name=invoices'; rm /root/cookie", input=f'header = "cookie: {s.cookie}"\n')
    check(s.sh("sha256sum </root/invoices").split()[0] == want, "the file of the backup is the one that was deleted")
    check(orders() == ["order 1", "order 2", "order 3"], "and the machine lost nothing meanwhile:", orders())
    # In pieces: an order is one argument of a program, and Linux takes at most 128 KiB in one.
    s.sh("rm -f /root/part-*; split -b 60000 /root/invoices /root/part-")
    for f in s.sh("ls /root/part-*").split():
        code, said = order(s, 110, f"base64 -d >>/root/invoices <<'END'\n{s.sh(f'base64 {f}')}\nEND")
        if code:
            raise Failed(f"{f} did not get into the machine: {said}")
    order(s, 110, "sync")
    check(sum_of() == want, "it is in the machine again")
    s.must("POST", "/vms/110/backups", None, 900)

    # What each of the other ways would have taken away.
    s.must("POST", f"/backups/{first}/restore", {"id": 111}, 900)
    status, v = s.task("POST", "/vms/111/power/start")
    check(status != 202 or v["state"] != "ok", "two that are the same do not run together:", v)
    s.must("POST", "/vms/110/power/stop")
    s.must("POST", "/vms/111/power/start")
    until("the restored one obeys", lambda: order(s, 110, "true", 5)[0] == 0, 600, 2)
    check(orders() == ["order 1", "order 2"], "the first backup has two orders:", orders())
    s.must("POST", "/vms/111/power/stop")
    s.must("DELETE", "/vms/111")
    s.must("POST", "/vms/110/snapshots/before/rollback")
    s.must("POST", "/vms/110/power/start")
    boots(s, 110)
    check(orders() == ["order 1"], "and the snapshot has one:", orders())

    # The whole machine.
    newest = last()
    gone(s, 110)
    s.must("POST", f"/backups/{newest}/restore", {}, 900)
    s.must("POST", "/vms/110/power/start")
    boots(s, 110)
    check(orders() == ["order 1", "order 2", "order 3"], "deleted and restored, it has the three orders:", orders())
    check(sum_of() == want, "and the file")
    check('"before"' not in json.dumps(s.must("GET", "/vms/110/snapshots")), "and not its snapshots")
    gone(s, 110)


# ---- 2. A shop, its data and three people ----

def shop(s):
    s.packages("nftables", "curl")
    s.sh("systemctl enable --now oxhive-net")
    until("its networks", lambda: s.must("GET", "/networks")["state"] == "ok", 90)
    now = lambda: s.must("GET", "/networks")["data"]

    def change(f):
        v = now()
        f(v["intent"])
        s.must("PUT", "/networks", {"revision": v["revision"], "intent": v["intent"], "accept_risk": True})
        if p := now().get("pending"):
            s.must("POST", "/networks/confirm", {"id": p["id"]})
    node = now()["node"]
    change(lambda i: i["networks"].extend({"name": n, "kind": {"local": {"node": node}}, "cidrs": [c], "dhcp": {}} for n, c in (("office", "10.8.0.0/24"), ("inside", "10.10.0.0/24"))))
    named = lambda n: {"mode": "named", "network": n}
    desk, web, db = Inside(s, 120, "desk", "office"), Inside(s, 121, "web", "office", [named("inside")]), Inside(s, 122, "db", "inside")
    for m in (desk, web, db):
        m.start()
    for m in (desk, web, db):
        if not check(m.ready(900), m.name, "has started"):
            raise Failed(f"{m.name} did not start: " + s.run("uptime; ps -eo pcpu,etime,args ww --sort=-pcpu | cut -c1-90 | head")[1])
    ports = now()["ports"]
    address = {(p["vm"], p["network"]): (p["ips"][0], p["mac"]) for p in ports}
    ip = lambda m, n: address[f"vm-{m.id}", n][0]
    for m, those in ((desk, ["office"]), (web, ["office", "inside"]), (db, ["inside"])):
        for n in those:
            a, mac = address[f"vm-{m.id}", n]
            m.run(f"c=$(basename $(dirname $(grep -il {mac} /sys/class/net/*/address))); ip addr flush dev $c; ip addr add {a}/24 dev $c; ip link set $c up")
        # A small page and a small database.
        m.run("for p in 443 5432 22; do ss -ltn | grep -q \":$p \" || setsid python3 -m http.server $p >/dev/null 2>&1 & done; sleep 3")

    def reaches(one, to, port):
        return one.run(f"python3 -c \"import socket; socket.create_connection(('{to}', {port}), 4)\"")[0] == 0
    web_office, web_inside, data = ip(web, "office"), ip(web, "inside"), ip(db, "inside")
    check(not reaches(desk, web_office, 443) and not reaches(web, data, 5432), "without rules, nobody is reached")

    def rules(i):
        i["groups"] += [{"name": n, "vms": [f"vm-{m.id}"]} for n, m in (("desks", desk), ("webs", web), ("data", db))]
        i["rules"] += [{"name": "page", "from": {"group": "desks"}, "to": "webs", "services": ["tcp/443"]}, {"name": "sql", "from": {"group": "webs"}, "to": "data", "services": ["tcp/5432"]}]
    change(rules)
    closed = "No rule allows it and inbound traffic is denied by default"
    for one, to, service, words, really in (
            (desk, web, "tcp/443", "allowed", reaches(desk, web_office, 443)), (web, db, "tcp/5432", "allowed", reaches(web, data, 5432)),
            (desk, db, "tcp/5432", "They share no network and Oxhive does not route between networks", not reaches(desk, data, 5432)),
            (db, web, "tcp/443", closed, not reaches(db, web_inside, 443)), (desk, web, "tcp/22", closed, not reaches(desk, web_office, 22))):
        v = s.must("POST", "/networks/explain", {"from": f"vm-{one.id}", "to": f"vm-{to.id}", "service": service})
        check(words in json.dumps(v) and really, one.name, to.name, service, "it says it, and it is so:", v["summary"], really)
    try:
        change(lambda i: i["rules"].append({"name": "mistake", "from": {"group": "desks"}, "to": "data", "services": ["tcp/5432"]}))
    except Failed as e:
        say("that rule is not even accepted:", e)
    desk.run("ip route add 10.10.0.0/24 dev $(ip route | grep 10.8.0.0 | sed 's/.* dev \\([^ ]*\\).*/\\1/')")
    check(not reaches(desk, data, 5432), "a rule written by mistake opens nothing between two networks")

    # Each person, with their own user.
    people = {}
    for name, role, id in (("marta", "operator", 121), ("ana", "administrator", 122)):
        word = secrets.token_urlsafe(16)
        s.must("POST", "/users", {"name": name, "password": word, "access": {"role": role, "vms": [id]}})
        people[name] = word

    def of(name, *calls):
        """What that person gets of each call, as a list."""
        mine, s.cookie = s.cookie, None
        try:
            s._call("POST", "/login", {"user": name, "password": people[name]}, 60)
            return [s._call(m, p, b, 60) for m, p, b in calls]
        finally:
            s.cookie = mine
    settings = {id: s.must("GET", f"/vms/{id}")["settings"] for id in (121, 122)}
    seen, hidden, restart, edit = of("marta", ("GET", "/vms", None), ("GET", "/vms/122", None), ("POST", "/vms/121/power/reset", None), ("PUT", "/vms/121", settings[121] | {"cores": 2}))
    check([v["id"] for v in seen[1]] == [121] and hidden[0] == 404, "marta sees web, and db is not there:", seen[0], hidden)
    check(restart[0] == 202 and edit[0] == 403, "she can restart it and not change it:", restart, edit)
    seen, note, no = of("ana", ("GET", "/vms", None), ("PUT", "/vms/122", settings[122] | {"note": "of ana"}), ("POST", "/vms/121/power/stop", None))
    check([v["id"] for v in seen[1]] == [122] and note[0] == 202 and no[0] == 404, "ana manages db and nothing else:", seen[0], note, no)
    s.must("PUT", "/users/marta", {"access": {"role": "viewer", "vms": [121]}, "disabled": False})
    (no,) = of("marta", ("POST", "/vms/121/power/reset", None))
    check(no[0] == 403, "as a viewer she could not restart it:", no)
    gone(s, 120, 121, 122)


# ---- 3. Everything is slow on Mondays ----

def monday(s):
    cores = int(s.sh("nproc"))
    for id, name in ((130, "shop"), (131, "reports")):
        machine(s, id, name, WAY(id), 512)
        s.must("PUT", f"/vms/{id}", s.must("GET", f"/vms/{id}")["settings"] | {"cores": cores})
        s.must("POST", f"/vms/{id}/power/start")
    share = lambda id: s.must("GET", f"/vms/{id}").get("share") or {}
    give = lambda id, **r: s.must("PUT", f"/vms/{id}", s.must("GET", f"/vms/{id}")["settings"] | {"resources": {"importance": "normal", **r}})
    waits = lambda id: share(id).get("cpu_waited") or 0
    for id in (130, 131):
        boots(s, id)
        # The one of the chapter, once for each core.
        order(s, id, f"for i in $(seq {cores}); do setsid sh -c 'while :; do :; done' >/dev/null 2>&1 & done")
    time.sleep(60)
    before = waits(130), waits(131)
    say("both normal:", share(130), share(131))
    check(before[0] > 20, "shop waits for the processor, and its page says how much:", before)
    give(130, importance="critical")
    time.sleep(60)
    after = waits(130), waits(131)
    say("shop critical:", share(130), share(131))
    check(after[0] < before[0] / 2 and after[1] > before[1], "with more importance shop waits less, and reports more:", after)
    give(130)
    give(131, cpu_limit=30)
    time.sleep(60)
    say("reports with a limit:", share(130), share(131))
    check(waits(130) < before[0] / 2, "with a limit to reports, shop waits less too")
    order(s, 130, "pkill -f 'while :'")
    time.sleep(45)
    check((share(131).get("cpu_held") or 0) > 20, "and reports stays at its limit though shop sleeps:", share(131))
    give(131)
    give(131, importance="background")
    time.sleep(45)
    check(waits(131) < 20 and not share(131).get("cpu_held"), "in the background it uses the whole node when shop sleeps:", share(131))
    check(order(s, 131, "pkill -f 'while :'; sleep 1; ! pgrep -f 'while [:];'")[0] == 0, "and the line of the chapter ends them")
    gone(s, 130, 131)


# ---- 5. The day of the electrician ----

def electrician(*all):
    nodes = list(all)
    x = nodes[0]
    ha = lambda o: o.must("GET", "/ha")["ha"]["data"]
    where = lambda id, those=nodes: [o for o in those if o.on and running(o, id)]

    def protected(o):
        m = next((m for m in ha(o)["machines"] if m["id"] == WEB), None)
        return m and m["could_start_on"]
    small_machine(x, WEB, "web")
    small_machine(x, TESTS, "tests")
    protect(x, WEB)
    until("web is protected", lambda: protected(x), 300, 1)

    # 1. Emptied, and off.
    plan = x.must("POST", "/ha/plan")
    say("the plan:", json.dumps(plan)[:1500])
    x.must("POST", "/ha/maintenance", {"plan": plan["id"], "accept_risk": True})
    until("north is empty", lambda: not where(WEB, [x]) and not where(TESTS, [x]), 400, 1)
    check(len(where(WEB)) == 1 and len(where(TESTS)) == 1, "both left while they ran, also the one that is not protected:", *where(WEB), *where(TESTS))
    trips = [t for o in nodes for t in o.must("GET", "/tasks") if t.get("action") == "migrate"]
    say("the moves:", [t.get("message") for t in trips])
    check(trips and all("stopped for" in (t.get("message") or "") for t in trips), "and each one stopped for an instant")
    x.shut_down()
    time.sleep(30)
    check(len(where(WEB)) == 1, "with north off, web goes on")
    x.start()
    nodes[0].all.wait_cluster(*nodes)
    for id in list(ha(x)["maintenance"]):
        x.must("DELETE", f"/ha/maintenance/{id}")

    # 2. The one of web fails when north has just come back.
    (dead,) = where(WEB)
    had = where(TESTS) == [dead]
    until("web could start in another", lambda: protected(dead), 200, 1)
    began = time.time()
    dead.cut_power()
    until("web starts in another", lambda: where(WEB), 200, 0.2)
    took = time.time() - began
    # The server of the drive keeps the locks of that node for 90 s more (docs/HA.md).
    check(took < 180, f"the power of its node fails, and web runs in another after {took:.0f} s")
    time.sleep(15)
    check(bool(where(TESTS)) != had, "tests is off only if it was there:", had)

    # 3. And another one, before it is repaired. The one that is left has web, and tests if it can be.
    left = where(WEB)[0]
    if not where(TESTS, [left]):
        say("tests was in another node, so another one that is not protected takes its place")
        small_machine(left, 102, "tests-2")
    alone = TESTS if where(TESTS, [left]) else 102
    other = next(o for o in nodes if o is not left and o is not dead)
    began = time.time()
    other.cut_power()
    until("web is ended", lambda: not where(WEB, [left]), 60, 0.2)
    took = time.time() - began
    check(took <= 21, f"one of three is left, and it ends web after {took:.1f} s")
    time.sleep(40)
    check(not where(WEB) and where(alone, [left]), "web stays off, and the one that is not protected goes on")

    # 4. The power is back.
    began = time.time()
    left.all.start(other, dead)
    until("web runs again", lambda: where(WEB), 400, 0.5)
    say(f"web runs again {time.time() - began:.0f} s after the power is back")
    time.sleep(60)
    check(len(where(WEB)) == 1 and running(where(WEB)[0], WEB) == 1, "once, in one node:", *where(WEB))


ONE, THREE = [copies, shop, monday], [electrician]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in ONE + THREE))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in ONE + THREE]

    def do(parts, *servers):
        for part in parts:
            if part.__name__ not in only:
                continue
            say(f"== {part.__name__}")
            try:
                part(*servers)
            except (Exception, SystemExit):
                broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                say("BROKE", broke[-1])
                # What it left running would slow down the next part.
                for x in servers:
                    if x.on:
                        say(x, x.run("uptime; free -m; ps -eo pcpu,args ww --sort=-pcpu | cut -c1-90 | head -8")[1])
                if part in ONE:
                    for v in servers[0].must("GET", "/vms"):
                        servers[0].task("POST", f"/vms/{v['id']}/power/stop")
                        servers[0].task("DELETE", f"/vms/{v['id']}")

    # One after the other, so that the computer has room.
    if any(f.__name__ in only for f in ONE):
        with Servers(["one"], image=A.image, memory=6144, cpus=4, work=f"{A.work}/one") as S:
            S.install(A.deb)
            S.need("python3", "base64", "pgrep", "pkill", "ss", on=[S["one"]], system=A.image)
            image(S["one"], A.image, OBEYS, f"{A.work}/inside")
            do(ONE, S["one"])
    if any(f.__name__ in only for f in THREE):
        with Servers(["north", "south", "east", "nas"], image=A.image, memory={"nas": 1024, None: 2560}, cpus={"nas": 1, None: 2}, work=f"{A.work}/three") as S:
            nodes = [S[n] for n in ("north", "south", "east")]
            S.install(A.deb, on=nodes)
            S.cluster(*nodes)
            S.pair(*nodes)
            S.nfs(S["nas"], on=nodes)
            do(THREE, *nodes)
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
