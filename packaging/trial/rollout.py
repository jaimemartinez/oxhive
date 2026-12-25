#!/usr/bin/env python3
"""The chapter "Updates" of the guide with several real nodes: a key and signatures of the real minisign, the page of one node updates the others
one after another and itself the last one, a version that does not work, going back, a power cut in the middle, and the Linux of a node.

    sudo packaging/trial/rollout.py --before DEB --now DEB --image DEBIAN [--only key,several,...]

Three separate servers of servers.py with high availability, and one more with their network drive. The two packages come from two real
commits. The others that it needs are the second one with another number, and one of them with a program that does not work.
The key is made here and thrown away with everything else. It ends with 1 if Oxhive did not do what the chapter says (FAIL), and with 2 if the trial
itself broke and proves nothing (BROKE)."""
import argparse, base64, json, os, re, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import NET, SHARES, Failed, Servers, check, failed, protect, running, say, sector, until

WEB = 100
AT = "/mnt/nas"
broke = []


def do(*a):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise Failed(f"{' '.join(a)}: {r.stdout[-1500:]}")
    return r.stdout


def press(server, *what, good=True):
    r = subprocess.run(["node", f"{HERE}/rollout.mjs", *map(str, what)], env=os.environ | {"PAGE": server.page(), "PASSWORD": server.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    fine = r.returncode == 0
    check(fine == good, f"page of {server.name}:", *what, "" if fine == good else "\n" + r.stdout[-3000:])
    for g in re.findall(r"^READ (.*)$", r.stdout, re.M):
        say("    ", str(json.loads(g)).replace("\n", " | ")[:1500])
    return r.stdout


def number(x):
    """Of the package, or of what is installed in a server."""
    return do("dpkg-deb", "-f", x, "Version").strip() if isinstance(x, str) else x.sh("dpkg-query -W -f '${Version}' oxhive").strip()


def sign(deb, key="trial"):
    do("minisign", "-S", "-s", f"{A.work}-keys/{key}.key", "-m", deb, "-t", f"oxhive {number(deb)}")
    return deb


def again(deb, more, spoil=False):
    """The same package with a higher number. Spoiled, its service of alerts ends as soon as it starts."""
    at, out = f"{A.work}-keys/tree", f"{A.work}-keys/oxhive_{more}.deb"
    do("rm", "-rf", at)
    do("dpkg-deb", "-R", deb, at)
    text = open(f"{at}/DEBIAN/control").read()
    open(f"{at}/DEBIAN/control", "w").write(re.sub(r"^Version: (.*)$", rf"Version: \g<1>{more}", text, flags=re.M))
    if spoil:
        file = f"{at}/usr/lib/oxhive/oxhive-watch"
        open(file, "w").write("#!/bin/sh\nexit 1\n")
        sums = open(f"{at}/DEBIAN/md5sums").read()
        new = do("md5sum", file).split()[0]
        open(f"{at}/DEBIAN/md5sums", "w").write(re.sub(r"^\w+(  usr/lib/oxhive/oxhive-watch)$", rf"{new}\1", sums, flags=re.M))
    do("dpkg-deb", "--root-owner-group", "--build", at, out)
    return out


def drive(nas, those):
    """The network drive as whoever has the version before did it: that one does not add them from its page. The system mounts it, the service
    may write there, and the folder is a location. It stays so after the update."""
    (user,) = {x.sh("id -u oxhive") for x in those}
    nas.packages("nfs-kernel-server")
    nas.sh(f"mkdir -p {SHARES}/nas && chown {user} {SHARES}/nas && echo '{SHARES}/nas {NET}.0/24(rw,sync,no_subtree_check)' >>/etc/exports && exportfs -ra && systemctl is-active nfs-server")
    for x in those:
        x.packages("nfs-common")
        x.sh(f"""mkdir -p {AT} /etc/systemd/system/oxhive.service.d
            echo '{nas.ip}:{SHARES}/nas {AT} nfs rw,hard,nofail,_netdev 0 0' >>/etc/fstab; systemctl daemon-reload; mount {AT}
            printf '[Service]\\nReadWritePaths=-{AT}\\n' >/etc/systemd/system/oxhive.service.d/override.conf; systemctl daemon-reload; systemctl restart oxhive""", 120)
        until(f"the page of {x.name}", lambda: x.api("GET", "/storage")[0] == 200, 120)

        def added():
            """A server of NFS that has just started gives no locks for up to 90 s, and until then a location cannot be added."""
            if not any(s["name"] == "nas" for s in x.must("GET", "/storage")):
                x.must("POST", "/storage", {"name": "nas", "path": AT})
            return any(s["name"] == "nas" and s["ready"] for s in x.must("GET", "/storage"))
        until(f"the drive is a location of {x.name}", added, 240, 5)


def protected(x):
    """A machine without a system that writes all the time in that drive, and that starts elsewhere if its node fails."""
    x.must("POST", "/vms", {"id": WEB, "settings": {"name": "web", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1, "location": "nas"}]})
    (disk,) = x.sh(f"cd / && runuser -u oxhive -- find {AT} -name 'web-0-*.qcow2'").split()
    x.sh(f"base64 -d >/tmp/sector && chmod 644 /tmp/sector && runuser -u oxhive -- qemu-io -f qcow2 -c 'write -s /tmp/sector 0 512' {disk}", input=base64.b64encode(sector(A.work)))
    x.must("POST", f"/vms/{WEB}/power/start")
    protect(x, WEB)


def ha(server):
    return server.must("GET", "/ha")["ha"]["data"]


def where(*those):
    return [x.name for x in those if x.on and running(x, WEB)]


def well(*those, limit=300):
    those[0].all.wait_cluster(*those)
    until("web is protected and has somewhere to go", lambda: all(m["could_start_on"] for m in ha(those[0])["machines"]) and ha(those[0])["machines"] and len(where(*those)) == 1, limit, 1)


def states(*those):
    return {x.name: (number(x), len(ha(x)["maintenance"])) for x in those}


def follow(first, those, limit=2400):
    """Looks all the time, until the update of the nodes ends: what each one is doing, and where the machine runs."""
    order, seen, none, two, began = [], [], 0.0, 0, time.time()
    before = time.time()
    while time.time() - began < limit:
        n = len(where(*those))
        now = time.time()
        none, two, before = none + (now - before if n == 0 else 0), two + (n > 1), now
        s, v = first.api("GET", "/updates")
        r = v.get("nodes") if s == 200 and isinstance(v, dict) else None
        if r:
            for x in r["nodes"]:
                if (x["name"], x["stage"]) not in seen:
                    seen.append((x["name"], x["stage"]))
                    say(f"    {now - began:5.0f} s  {x['name'] or 'this node'}: {x['stage']}")
                    if x["stage"] == "updating":
                        order.append(x["name"])
            if r["state"] in ("done", "stopped"):
                say(f"it ended after {now - began:.0f} s: {r['state']}, {r.get('why')}")
                return r, order, none, two
        time.sleep(0.5)
    raise Failed(f"the update of the nodes did not end in {limit} s")


# ---- The parts ----

def key(north, south, east, nas):
    """A key of our own, and what is refused."""
    press(north, "refused", "This node trusts no key yet")
    for name in ("trial", "other"):
        do("minisign", "-G", "-W", "-p", f"{A.work}-keys/{name}.pub", "-s", f"{A.work}-keys/{name}.key")
    say(do("minisign", "-v").strip(), "made a key and signed", sign(A.now))
    for x in (north, south, east):
        x.sh("mkdir -p /etc/oxhive/update-keys")
        x.put(f"{A.work}-keys/trial.pub", "/etc/oxhive/update-keys/trial.pub")
        x.sh("chmod 644 /etc/oxhive/update-keys/trial.pub")
    until("the page knows the key", lambda: north.must("GET", "/updates")["data"]["keys"] == 1, 60)
    press(north, "upload", A.now, "", "Both files are needed: the one that ends in .deb and the one that ends in .minisig")
    # Signed by somebody else, and changed after it was signed.
    do("cp", A.now, f"{A.work}-keys/theirs.deb")
    sign(f"{A.work}-keys/theirs.deb", "other")
    press(north, "upload", f"{A.work}-keys/theirs.deb", f"{A.work}-keys/theirs.deb.minisig", "it was signed with a key that this node does not trust")
    changed = bytearray(open(A.now, "rb").read())
    changed[len(changed) // 2] ^= 1
    open(f"{A.work}-keys/changed.deb", "wb").write(changed)
    press(north, "upload", f"{A.work}-keys/changed.deb", f"{A.now}.minisig", "the package is not the one that was signed: it was changed or did not arrive whole")
    check(all(number(x) == number(A.before) for x in (north, south, east)), "nothing was installed")


def several(north, south, east, nas):
    """From the page of one, with a protected machine that has to move out of each one."""
    all = (north, south, east)
    well(*all)
    press(north, "upload", A.now, f"{A.now}.minisig", "")
    press(north, "nodes")
    r, order, none, two = follow(north, all)
    check(r["state"] == "done" and all_have(all, A.now), "all of them have the new version:", states(*all))
    check(order[-1:] == [r["nodes"][-1]["name"]] and len(order) == 3, "one after another, and the one of the page the last:", order)
    check(two == 0, "the machine never ran twice")
    say(f"it was seen in none of them for {none:.1f} s in all, while it passed from one to another")
    check(all_out(all), "none is still in maintenance:", states(*all))
    press(north, "says", f"All the nodes have {number(A.now)}")
    well(*all)
    check(not any(m in ("failed", "backoff") for x in all for m in modules(x).values()), "and all their services work:", [modules(x) for x in all])


def all_have(those, deb):
    return all(number(x) == number(deb) for x in those)


def all_out(those):
    return all(not ha(x)["maintenance"] for x in those)


def modules(x):
    return {m["name"]: m["state"] for m in x.must("GET", "/modules")["data"]["modules"]}


def back(north, south, east, nas):
    """Returning to the version before in one node, and coming again."""
    press(east, "return", number(A.before))
    until("it is back", lambda: number(east) == number(A.before) and east.must("GET", "/updates")["data"]["job"]["phase"] in ("done", "returned"), 400, 2)
    check(number(east) == number(A.before), "east has the version before:", number(east))
    well(north, south, east)
    press(east, "upload", A.now, f"{A.now}.minisig", "")
    press(east, "one", number(A.now))
    check(number(east) == number(A.now), "and the new one again:", number(east))
    well(north, south, east)


def spoiled(north, south, east, nas):
    """A version that does not work: the first node goes back by itself, and the others are not touched."""
    all = (north, south, east)
    bad = sign(again(A.now, "+bad1", spoil=True))
    press(north, "upload", bad, f"{bad}.minisig", "")
    press(north, "nodes")
    r, order, none, two = follow(north, all)
    check(r["state"] == "stopped" and len(order) == 1, "it stopped at the first one:", order, r["why"])
    first = r["nodes"][0]
    check("it went back" in (first["why"] or ""), "and says why:", first["why"])
    check(all_have(all, A.now), "all of them have the version that works:", states(*all))
    press(north, "says", f"The update of the nodes to {number(bad)} stopped")
    x = next(o for o in all if o.name == first["name"])
    press(x, "says", f"Version {number(bad)} did not work, and {number(A.now)} is back")
    check(ha(north)["maintenance"], "that node is still in maintenance, for somebody to look at it")
    for id in list(ha(north)["maintenance"]):
        x.must("DELETE", f"/ha/maintenance/{id}")
    well(*all)


def stop(north, south, east, nas):
    """Stop after this node, and then go on with the rest."""
    all = (north, south, east)
    third = sign(again(A.now, "+more1"))
    press(north, "upload", third, f"{third}.minisig", "")
    press(north, "nodes")
    until("the first one is under way", lambda: north.must("GET", "/updates")["nodes"]["nodes"][0]["stage"] in ("emptying", "updating"), 120)
    press(north, "stop")
    r, order, none, two = follow(north, all)
    have = [x.name for x in all if number(x) == number(third)]
    check(r["state"] == "stopped" and len(have) == 1, "only one has the new version:", have, r["why"])
    well(*all)
    press(north, "nodes")
    r, *_ = follow(north, all)
    check(r["state"] == "done" and all_have(all, third), "asked again, all have it:", states(*all))
    well(*all)


def cut(north, south, east, nas):
    """The power goes in the middle of an update. What the server had not flushed is lost."""
    x = next(o for o in (north, south, east) if not running(o, WEB))
    last = sign(again(A.now, "+more2"))
    good = {number(last), number(x)}
    for after in (1, 4, 12):
        if number(x) == number(last):
            break
        if (x.must("GET", "/updates")["data"].get("ready") or {}).get("version") != number(last):
            press(x, "upload", last, f"{last}.minisig", "")
        x.must("POST", "/updates/start", {"version": number(last)})
        time.sleep(after)
        x.cut_power()
        x.start()
        until("it says how it ended", lambda: x.must("GET", "/updates")["data"]["job"]["phase"] in ("done", "returned", "stuck", "idle"), 400, 2)
        v = x.must("GET", "/updates")["data"]["job"]
        code, wrong = x.run("dpkg -V oxhive")
        check(number(x) in good and not wrong.strip(), f"cut after {after} s: it has {number(x)}, whole:", v["phase"], v.get("why"), wrong)
        check(v["phase"] != "stuck" and not any(m in ("failed", "backoff") for m in modules(x).values()), "and everything works:", modules(x))
        well(north, south, east)


def linux(north, south, east, nas):
    """With the commands of the chapter: a new kernel, and another QEMU in one node only."""
    x = next(o for o in (north, south, east) if not running(o, WEB))
    y = next(o for o in (north, south, east) if o is not x and not running(o, WEB))
    x.sh("rm -f /var/run/reboot-required; DEBIAN_FRONTEND=noninteractive apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y", 900)
    before = x.sh("uname -r").strip()
    x.sh("DEBIAN_FRONTEND=noninteractive apt-get install -y linux-image-cloud-amd64", 900)
    say("after another kernel,", x.run("cat /var/run/reboot-required; dpkg -l unattended-upgrades needrestart 2>/dev/null | grep ^ii")[1].replace("\n", " | "))
    check(x.run("test -e /var/run/reboot-required")[0] == 0, "the system says that it wants to be restarted")
    x.restart()
    say("kernel:", before, "before,", x.sh("uname -r").strip(), "now")
    well(north, south, east)

    code, said = y.run("""echo 'deb http://deb.debian.org/debian trixie-backports main' >/etc/apt/sources.list.d/backports.list; apt-get update -q
        DEBIAN_FRONTEND=noninteractive apt-get install -y -t trixie-backports qemu-system-x86 qemu-utils""", 900)
    old, new = (o.sh("qemu-system-x86_64 --version | head -1").strip() for o in (x, y))
    if code or old == new:
        broke.append(f"there is no newer QEMU to try with: {said[-300:]}")
        return say("BROKE", broke[-1])
    x.must("POST", "/vms", {"id": 160, "settings": {"name": "free", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    x.must("POST", "/vms/160/power/start")
    to = y.must("GET", "/nodes")["fingerprint"]
    no = x.must("POST", "/vms/160/migrate/check", {"node": to})["reasons"]
    check("a running machine needs the same version" in " ".join(no), f"{old} and {new}:", no)
    x.must("POST", "/vms/160/power/stop")
    check(not x.must("POST", "/vms/160/migrate/check", {"node": to})["reasons"], "switched off it can move")
    x.must("DELETE", "/vms/160")


PARTS = [key, several, back, spoiled, stop, cut, linux]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--before", required=True)
    p.add_argument("--now", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    A.before, A.now = map(os.path.abspath, (A.before, A.now))
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    do("rm", "-rf", f"{A.work}-keys")
    os.makedirs(f"{A.work}-keys", mode=0o700)
    if subprocess.run(["dpkg", "--compare-versions", number(A.before), "lt", number(A.now)]).returncode:
        sys.exit(f"{number(A.before)} is not lower than {number(A.now)}")
    try:
        with Servers(["north", "south", "east", "nas"], image=A.image, memory={"nas": 1024, None: 3072}, cpus={"nas": 1, None: 2}, work=A.work, root_forgets=0.5) as S:
            those = north, south, east, nas = [S[n] for n in ("north", "south", "east", "nas")]
            S.install(A.before, on=those[:3])
            S.need("python3", "pgrep", "base64", "qemu-io", "runuser", on=those[:3])
            S.cluster(*those[:3])
            S.pair(*those[:3])
            drive(nas, those[:3])
            protected(south)
            well(*those[:3])
            say("three nodes with", number(A.before), "and web protected; the other package is", number(A.now))
            for part in PARTS:
                if part.__name__ not in only:
                    continue
                say(f"== {part.__name__}")
                try:
                    part(*those)
                except Exception:
                    broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                    say("BROKE", broke[-1])
                    for x in those[:3]:
                        if x.on:
                            say(x.name, json.dumps(x.api("GET", "/updates"))[:1500], json.dumps(x.api("GET", "/ha"))[:1000])
    except (Exception, SystemExit):
        broke.append(f"what the parts need was not ready, or the servers did not end: {traceback.format_exc()}")
        say("BROKE", broke[-1])
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
