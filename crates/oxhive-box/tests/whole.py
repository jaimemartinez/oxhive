"""The three programs together, with real containers and a real network.

whole.py FOLDER_OF_THE_PROGRAMS WORK_FOLDER: oxhive-vm runs as a user without privileges and is asked
only through its API; oxhive-box and oxhive-net run as root. It needs the internet for the images, and a
computer that is thrown away afterwards (see real.sh, which calls it). Its page is pressed with Node 22 and Chrome.
"""
import base64, json, os, pwd, secrets, shutil, signal, subprocess, sys, time, traceback, urllib.error, urllib.request

BIN, WORK = (os.path.abspath(p) for p in sys.argv[1:3])
RUN, PORT, PAGE, NET = "/run/obt-whole", 18433, 18434, "10.78.0"
USER = pwd.getpwnam("nobody")
SECRET = "hush-" + secrets.token_hex(8)
password, cookie = secrets.token_hex(12), ""


def folder(path, mode, user=False):
    os.makedirs(path, exist_ok=True)
    os.chmod(path, mode)
    if user:
        os.chown(path, USER.pw_uid, USER.pw_gid)


shutil.rmtree(WORK, ignore_errors=True)
folder(WORK, 0o711)
folder(RUN, 0o755)
folder(f"{WORK}/box", 0o711)
folder(f"{WORK}/net", 0o700)
folder(f"{WORK}/vm", 0o700, True)
log = open(f"{WORK}/log", "w")
box = [f"{BIN}/oxhive-box", "--data", f"{WORK}/box", "--run-dir", RUN, "--vm-user", str(USER.pw_uid), "--prefix", "obt", "--network", "10.218.0.0", "--first-user", "2300000000", "--reserve-mib", "200"]
vm = ["setpriv", "--reuid", str(USER.pw_uid), "--regid", str(USER.pw_gid), "--clear-groups", "--no-new-privs", "env", f"HOME={WORK}/vm", f"{BIN}/oxhive-vm", "--data", f"{WORK}/vm"]
ORDERS = {
    "net": [f"{BIN}/oxhive-net", "--data", f"{WORK}/net", "serve", "--restore", "--node", "node", "--listen", "127.0.0.1:18435", "--vm-user", str(USER.pw_uid), "--vm-socket", f"{RUN}/net.sock"],
    "box": [*box, "serve"],
    "vm": [*vm, "serve", "--listen", f"127.0.0.1:{PORT}", "--accel", "tcg", "--boxes", f"{RUN}/vm.sock", "--net", f"{RUN}/net.sock", "--backup-dir", f"{WORK}/vm/backups"],
}
running = {}


def begin(*names):
    for n in names:
        running[n] = subprocess.Popen(ORDERS[n], stdin=subprocess.DEVNULL, stdout=log, stderr=log)


def die(*names):
    for n in names:
        running[n].send_signal(signal.SIGKILL)
        running[n].wait()


def call(method, path, body=None):
    global cookie
    data = None if body is None else json.dumps(body).encode()
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/api{path}", data, {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie}, method=method)
    try:
        with urllib.request.urlopen(r, timeout=120) as a:
            cookie = (a.headers.get("set-cookie") or cookie).split(";")[0]
            text = a.read()
            return json.loads(text) if text else None
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"{method} {path}: {e.code} {e.read().decode()[:600]}") from None


def task(method, path, body=None):
    """The error that it ends with, or None."""
    began, t = time.time(), call(method, path, body)["task"]
    while (s := call("GET", f"/tasks/{t}"))["state"] == "running":
        time.sleep(0.1)
    print(f"{method} {path}: {s['state']} in {time.time() - began:.1f} s", s.get("message") or "", flush=True)
    return None if s["state"] == "ok" else s.get("message") or "error"


def good(*order):
    error = task(*order)
    assert error is None, error


def until(what, test, seconds=60):
    began, last = time.time(), None
    while time.time() - began < seconds:
        try:
            if last := test():
                print(f"{what}: after {time.time() - began:.1f} s", flush=True)
                return last
        except (OSError, RuntimeError) as e:
            last = e
        time.sleep(0.3)
    raise AssertionError(f"timed out: {what}: {last}")


def signed_in():
    call("POST", "/login", {"user": "admin", "password": password, "code": ""})
    return True


def look(id):
    return call("GET", f"/containers/{id}")


def boxes():
    """All of them, or what the server says instead."""
    v = call("GET", "/containers")
    assert v["state"] == "ok", f"the server does not know the containers: {v}"
    return v["data"]


def output(id):
    return base64.b64decode(call("GET", f"/containers/{id}/logs")["data"]).decode(errors="replace")


def page():
    return b"nginx" in urllib.request.urlopen(f"http://127.0.0.1:{PAGE}/", timeout=5).read()


def create(name, image, **more):
    before = {c["id"] for c in boxes()}
    good("POST", "/containers", {"image": image, "settings": {"name": name, "cpu": 100, "memory_mib": 128, "disk_gib": 1, **more}})
    return next(c["id"] for c in boxes() if c["id"] not in before)


def networks(change):
    now = call("GET", "/networks")
    assert now["state"] == "ok", now
    intent = now["data"]["intent"]
    change(intent)
    good("PUT", "/networks", {"revision": now["data"]["revision"], "intent": intent})
    # Only what could cut the node off has to be confirmed: rules do not.
    waits = call("GET", "/networks")["data"]["pending"]
    if waits:
        good("POST", "/networks/confirm", {"id": waits["id"]})


def seen(id, wanted):
    """What the last two rounds of the client say, if it is what is wanted."""
    rounds = output(id).split("round")[1:-1][-2:]
    return len(rounds) == 2 and all(("open80" in r, "open81" in r) == wanted for r in rounds)


def pull(name):
    good("POST", "/containers/images", {"reference": name})
    return next(i["digest"] for i in call("GET", "/containers/images") if name.split(":")[0] in i["name"])


def network(image):
    networks(lambda i: i["networks"].append({"name": "lan", "kind": {"local": {"node": "node"}}, "cidrs": [f"{NET}.0/24"]}))
    card = lambda n: [{"mode": "named", "network": "lan", "address": f"{NET}.{n}"}]
    server = create("server", image, networks=card(2), command=["/bin/sh", "-c", "nc -lk -p 81 -e echo open81 & exec nc -lk -p 80 -e echo open80"])
    ask = f"while :; do echo round; for p in 80 81; do nc -w 2 {NET}.2 $p </dev/null; done; sleep 1; done"
    client = create("client", image, networks=card(3), command=["/bin/sh", "-c", ask])
    for id in (server, client):
        good("POST", f"/containers/{id}/power/start")
    until("nobody gets in without a rule", lambda: seen(client, (False, False)))

    def allow(*services):
        def change(i):
            i["groups"] = [{"name": "web", "vms": [f"vm-{server}"]}, {"name": "people", "vms": [f"vm-{client}"]}]
            i["rules"] = [{"name": "page", "from": {"group": "people"}, "to": "web", "services": list(services)}]
        networks(change)

    allow("tcp/80", "tcp/81")
    until("a rule lets in both ports", lambda: seen(client, (True, True)))
    allow("tcp/80")
    until("the rule lets in only its port", lambda: seen(client, (True, False)))
    before = look(server)["started"]
    die("net", "box", "vm")
    begin("net", "box", "vm")
    until("the server answers again", signed_in)
    until("they are found again", lambda: look(server)["state"] == "running")
    assert look(server)["started"] == before, "it was started again"
    time.sleep(8)
    until("the rule is the same without anybody starting them again", lambda: seen(client, (True, False)))
    good("POST", f"/containers/{server}/power/restart")
    until("also after starting it again", lambda: seen(client, (True, False)))
    # Another one with its address and another card, as one that is restored: whoever talked to the first finds it at once.
    good("POST", f"/containers/{server}/power/stop")
    good("DELETE", f"/containers/{server}")
    server = create("server", image, networks=card(2), command=["nc", "-lk", "-p", "80", "-e", "echo", "open80"])
    allow("tcp/80")
    good("POST", f"/containers/{server}/power/start")
    began, rounds = time.time(), len(output(client).split("round"))
    until("the client finds the one that took the place of the first", lambda: any("open80" in r for r in output(client).split("round")[rounds:]))
    took = time.time() - began
    assert took < 10, f"it took {took:.0f} s: the client went on calling the card of the first"
    # Another one cannot take its address.
    try:
        create("taker", image, networks=card(2))
        raise AssertionError("it took the address of one that runs")
    except RuntimeError as e:
        assert "is the address of server" in str(e), e
    # Made while the other one is off, it may have the same one, and only one of the two runs.
    good("POST", f"/containers/{server}/power/stop")
    taker = create("taker", image, networks=card(2))
    good("POST", f"/containers/{server}/power/start")
    error = task("POST", f"/containers/{taker}/power/start")
    assert error and "address" in error, f"two with one address: {error}"
    rounds = len(output(client).split("round"))
    until("the one that runs keeps its address", lambda: any("open80" in r for r in output(client).split("round")[rounds + 1:]))
    for id in (client, server):
        good("POST", f"/containers/{id}/power/stop")


def names(image):
    """A network that gives addresses, names and IPv6: a container has all of it without asking."""
    networks(lambda i: i["networks"].append({"name": "auto", "kind": {"local": {"node": "node"}}, "cidrs": ["198.51.100.0/24"], "ipv6": {"cidr": "2001:db8:77::/64"}, "dhcp": {"names": True}}))
    card = [{"mode": "named", "network": "auto"}]
    shop = create("shop", image, networks=card, command=["nc", "-lk", "-p", "80", "-e", "echo", "open"])
    good("POST", f"/containers/{shop}/power/start")
    held = look(shop)["held"][0]
    print(held, flush=True)
    assert held["name"] == "shop.auto.internal" and held["address"].startswith("198.51.100.") and held["address6"].startswith("2001:db8:77:"), held
    ask = f"while :; do echo round; for t in shop shop.auto.internal {held['address6']}; do echo $t $(nc -w 2 $t 80 </dev/null); done; ip -6 route; cat /etc/resolv.conf; sleep 1; done"
    buyer = create("buyer", image, networks=card, command=["/bin/sh", "-c", ask])

    def allow(i):
        i["groups"] = i.get("groups", []) + [{"name": "shops", "vms": [f"vm-{shop}"]}, {"name": "buyers", "vms": [f"vm-{buyer}"]}]
        i["rules"] = i.get("rules", []) + [{"name": "buy", "from": {"group": "buyers"}, "to": "shops", "services": ["tcp/80"]}]

    networks(allow)
    good("POST", f"/containers/{buyer}/power/start")
    # It says what it sees in each round, for the log of a failure.
    until("it is found by its names and by IPv6", lambda: any(r.count(" open") == 3 for r in output(buyer).split("round")[1:-1][-1:]))
    # The same address after starting again, however many times: its old card goes away an instant after it stops.
    for _ in range(8):
        good("POST", f"/containers/{shop}/power/restart")
    assert look(shop)["held"] == [held], look(shop)["held"]
    for id in (buyer, shop):
        good("POST", f"/containers/{id}/power/stop")


def application(image):
    good("POST", "/containers/volumes", {"name": "site", "size_gib": 1})
    id = create("web", image, restart=True, mounts=[{"volume": "site", "path": "/srv/site"}], env=[{"name": "TOKEN", "value": SECRET, "secret": True}],
                networks=[{"mode": "nat", "ports": [{"host": PAGE, "guest": 80}]}])
    good("POST", f"/containers/{id}/power/start")
    until("the page answers", page)
    assert SECRET not in json.dumps(call("GET", "/containers")), "the secret is told"
    assert SECRET not in subprocess.run(["ps", "axww"], capture_output=True, text=True).stdout, "the secret is in the list of processes"
    before = look(id)["started"]
    good("POST", "/containers/volumes/site/resize", {"size_gib": 2})
    assert next(v for v in call("GET", "/containers/volumes") if v["name"] == "site")["size_gib"] == 2
    assert page() and look(id)["started"] == before, "it was stopped to grow its volume"
    die("box", "vm")
    assert page(), "the page goes on without us"
    begin("vm")
    until("the server answers without the module", signed_in)
    assert call("GET", "/containers")["state"] != "ok" and call("GET", "/vms") is not None
    begin("box")
    until("it is found again", lambda: look(id)["state"] == "running")
    assert look(id)["started"] == before
    good("POST", f"/containers/{id}/backups")
    backup = next(b for b in call("GET", "/backups")["items"] if b["vm"] == id)
    assert backup["container"] and backup["of"] == "own" and backup["verified"]["damaged"] == 0, backup
    # The original is still here with its name, its volume and its port: the restored one takes none.
    good("POST", f"/backups/{backup['id']}/restore", {})
    twin = next(c for c in boxes() if c["settings"]["name"].startswith("web-restored"))
    assert twin["settings"]["mounts"][0]["volume"].startswith("site-restored") and not twin["settings"]["networks"][0]["ports"], twin
    assert page(), "the original was touched"
    pid = json.load(open(f"{RUN}/b/{id}/made.json"))["pid"]
    os.kill(pid, signal.SIGKILL)
    until("it starts again by itself", lambda: look(id)["state"] == "running" and look(id)["started"] != before)
    good("POST", f"/containers/{id}/power/shutdown")
    good("DELETE", f"/containers/{id}")
    good("DELETE", "/containers/volumes/site")
    good("POST", f"/backups/{backup['id']}/restore", {})
    new = next(c for c in boxes() if c["settings"]["name"] == "web")
    assert new["id"] != id and new["missing"] == ["TOKEN"], new
    assert "TOKEN" in task("POST", f"/containers/{new['id']}/power/start")
    found = subprocess.run(["grep", "-rlF", SECRET, f"{WORK}/vm", f"{WORK}/log"], capture_output=True, text=True).stdout
    assert not found, f"the secret is written in {found}"


def member(image):
    """In the groups of the firewall where it was, only when this node saw the original go."""
    networks(lambda i: i["networks"].append({"name": "back", "kind": {"local": {"node": "node"}}, "cidrs": ["203.0.113.0/24"], "dhcp": {"names": True}}))
    id = create("member", image, networks=[{"mode": "named", "network": "back"}])
    networks(lambda i: i.update(groups=i.get("groups", []) + [{"name": n, "vms": [f"vm-{id}"]} for n in ("kept", "gone")]))
    groups_of = lambda n: [g["name"] for g in call("GET", "/networks")["data"]["intent"]["groups"] if f"vm-{n}" in g["vms"]]
    good("POST", f"/containers/{id}/backups")
    backup = next(b for b in call("GET", "/backups")["items"] if b["vm"] == id)

    def restore():
        before = {c["id"] for c in boxes()}
        good("POST", f"/backups/{backup['id']}/restore", {})
        return next(c for c in boxes() if c["id"] not in before)

    twin = restore()
    assert twin["was_in"] == ["gone", "kept"] and not groups_of(twin["id"]), "a copy beside the original is only offered to go in its groups"
    good("DELETE", f"/containers/{twin['id']}")
    good("DELETE", f"/containers/{id}")
    networks(lambda i: i.update(groups=[g for g in i["groups"] if g["name"] != "gone"]))
    new = restore()
    # The group that is gone is not made again.
    assert new["was_in"] == ["gone"] and groups_of(new["id"]) == ["kept"], (new, groups_of(new["id"]))
    call("POST", f"/networks/groups/{new['id']}/forget")
    assert look(new["id"])["was_in"] is None
    # It counts once: another copy is only offered to go there.
    second = restore()
    assert second["was_in"] == ["gone", "kept"] and not groups_of(second["id"]), (second, groups_of(second["id"]))


def machine(_):
    """The same with a machine that was put in its group after its backup was made: what counts is what this node saw."""
    networks(lambda i: i["networks"].append({"name": "red", "kind": {"local": {"node": "node"}}, "cidrs": ["203.0.114.0/24"]}))
    vms = lambda: {v["id"]: v for v in call("GET", "/vms")}
    groups_of = lambda n: [g["name"] for g in call("GET", "/networks")["data"]["intent"]["groups"] if f"vm-{n}" in g["vms"]]
    left = lambda n: next((l for l in call("GET", "/networks")["data"]["left_groups"] if l["vm"] == n), None)

    def restore(backup, order="restore", body={}):
        before = set(vms())
        good("POST", f"/backups/{backup['id']}/{order}", body)
        return next(v for id, v in vms().items() if id not in before)

    # Each node has them of its own kind.
    kind = {"arch": "aarch64", "firmware": "uefi"} if os.uname().machine == "aarch64" else {}
    good("POST", "/vms", {"settings": {**kind, "name": "guarded", "cores": 1, "memory_mib": 64, "networks": [{"mode": "named", "network": "red"}]}, "disks": [{"size_gib": 1}]})
    id = next(n for n, v in vms().items() if v["settings"]["name"] == "guarded")
    good("POST", f"/vms/{id}/backups")
    networks(lambda i: i.update(groups=i.get("groups", []) + [{"name": "guard", "vms": [f"vm-{id}"]}]))
    backup = next(b for b in call("GET", "/backups")["items"] if b["vm"] == id)
    assert vms()[id]["was_in"] is None and not vms()[id]["groups_unknown"]
    twin = restore(backup)
    assert twin["was_in"] == ["guard"] and not groups_of(twin["id"]) and "original is still" in left(twin["id"])["why"], (twin, left(twin["id"]))
    good("DELETE", f"/vms/{twin['id']}")
    good("DELETE", f"/vms/{id}")
    new = restore(backup)
    assert groups_of(new["id"]) == ["guard"] and new["was_in"] is None, (new, groups_of(new["id"]))
    second = restore(backup)
    assert second["was_in"] == ["guard"] and not groups_of(second["id"]) and "already" in left(second["id"])["why"], (second, left(second["id"]))

    # One that is copied and deleted while nothing says in which groups it is, after the server started again too.
    die("net", "vm")
    begin("vm")
    until("the server answers without the networks", signed_in)
    good("POST", f"/vms/{new['id']}/backups")
    blind = next(b for b in call("GET", "/backups")["items"] if b["vm"] == new["id"] and b["id"] != backup["id"])
    good("DELETE", f"/vms/{new['id']}")
    begin("net")
    until("the networks answer", lambda: call("GET", "/networks")["state"] == "ok")
    third = restore(blind)
    assert third["groups_unknown"] and third["was_in"] is None and not groups_of(third["id"]) and left(third["id"])["unknown"], (third, left(third["id"]))
    if os.uname().machine == "aarch64" and "CHROME" not in os.environ:
        return print("its page is not looked at: this computer has no browser")
    how = {"url": f"http://127.0.0.1:{PORT}", "password": password, "offered": second["id"], "unknown": third["id"], "name": second["settings"]["name"]}
    trial = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../packaging/trial/groups.mjs")
    assert subprocess.run(["node", trial], input=json.dumps(how), text=True, env={**os.environ, "SHOTS": "/var/tmp/oxhive-pictures"}).returncode == 0, "the page"
    assert groups_of(second["id"]) == ["guard"] and not groups_of(third["id"]) and left(second["id"]) is None and left(third["id"]) is None


def apart(image):
    """Restored while its original may be on another node: it starts without its networks, and a person connects it in the page."""
    networks(lambda i: i["networks"].append({"name": "sea", "kind": {"local": {"node": "node"}}, "cidrs": ["203.0.115.0/24"]}))
    say = "while :; do echo round; ip -4 addr; sleep 1; done"
    id = create("sailor", image, networks=[{"mode": "named", "network": "sea", "address": "203.0.115.9"}], command=["/bin/sh", "-c", say])
    good("POST", f"/containers/{id}/backups")
    backup = next(b for b in call("GET", "/backups")["items"] if b["vm"] == id)
    good("DELETE", f"/containers/{id}")
    # As if it had not ended here: this node forgets that it saw it go, and a node that does not answer may have it.
    die("vm")
    file = f"{WORK}/vm/identities.json"
    known = json.load(open(file))
    known["gone"] = {}
    with open(file, "w") as f:
        json.dump(known, f)
    begin("vm")
    until("the server answers", signed_in)
    far = "ab" * 32
    good("POST", "/nodes", {"name": "far", "fingerprint": far, "address": "127.0.0.1:1"})
    before = {c["id"] for c in boxes()}
    good("POST", f"/backups/{backup['id']}/restore", {})
    new = next(c for c in boxes() if c["id"] not in before)
    id = new["id"]
    assert "far did not say" in new["apart"], new
    has = lambda: "203.0.115.9" in output(id).split("round")[-2]
    good("POST", f"/containers/{id}/power/start")
    until("it runs", lambda: output(id).count("round") > 2)
    assert not has(), "it took the address without anybody saying so"
    if os.uname().machine == "aarch64" and "CHROME" not in os.environ:
        good("POST", f"/containers/{id}/power/stop")
        good("DELETE", f"/nodes/{far}")
        return print("its page is not looked at: this computer has no browser")
    how = {"url": f"http://127.0.0.1:{PORT}", "password": password, "id": id}
    trial = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../packaging/trial/apart.mjs")
    assert subprocess.run(["node", trial], input=json.dumps(how), text=True, env={**os.environ, "SHOTS": "/var/tmp/oxhive-pictures"}).returncode == 0, "the page"
    until("it has its address", lambda: look(id)["apart"] is None and look(id)["state"] == "running" and has())
    good("POST", f"/containers/{id}/power/stop")
    good("DELETE", f"/nodes/{far}")


def attempt(part, image):
    """One that fails does not hide what the other one finds."""
    try:
        part(pull(image))
        print(f"{part.__name__}: ok", flush=True)
        return True
    except Exception:
        print(f"{part.__name__}: FAILED\n{traceback.format_exc()}", flush=True)
        return False


worked = False
try:
    subprocess.run([*vm, "passwd"], input=password + "\n", text=True, check=True, capture_output=True)
    begin("net", "box", "vm")
    until("the server answers", signed_in)
    worked = all([attempt(network, "alpine:3.21"), attempt(names, "alpine:3.21"), attempt(member, "alpine:3.21"), attempt(machine, "alpine:3.21"), attempt(apart, "alpine:3.21"), attempt(application, "nginx:alpine")])
finally:
    if not worked:
        for c in subprocess.run(["sh", "-c", f"ls -d {WORK}/box/boxes/*/log"], capture_output=True, text=True).stdout.split():
            print(f"--- {c}\n", open(c, errors="replace").read()[-2000:])
        # From outside, with the tools of the node: an image may have none.
        for made in subprocess.run(["sh", "-c", f"ls {RUN}/b/*/made.json"], capture_output=True, text=True).stdout.split():
            inside = ["nsenter", "-t", str(json.load(open(made))["pid"]), "-n"]
            for order in (["ip", "-br", "addr"], ["ip", "-br", "link"], ["ip", "route"], ["ip", "-6", "route"], ["ip", "neigh"], ["ss", "-tan"]):
                r = subprocess.run([*inside, *order], capture_output=True, text=True)
                print(f"--- {made.split('/')[-2]}:", *order, "\n", r.stdout + r.stderr)
        for order in (["nft", "list", "ruleset"], ["ip", "-br", "addr"], ["bridge", "link"], ["ps", "axww"]):
            print("---", *order, "\n", "\n".join(subprocess.run(order, capture_output=True, text=True).stdout.splitlines()[-150:]))
    for p in running.values():
        p.kill()
        p.wait()
    print("--- log of the three\n", open(f"{WORK}/log").read()[-8000:].replace(password, "***").replace(SECRET, "***"))
    left = subprocess.run([*box, "stop-all"]).returncode
    assert left == 0 or not worked, "something was left"
sys.exit(0 if worked else "whole: failed")
