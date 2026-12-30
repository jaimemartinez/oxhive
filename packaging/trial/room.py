#!/usr/bin/env python3
"""How much of the stack of its threads each service of Oxhive uses at most, in the largest works that there are, and what a node takes at rest.

    sudo packaging/trial/room.py PACKAGE.deb IMAGE [KIND]

Three servers with a cluster, paired, with a replicated location. A machine there and another one with three disks of its node, that are copied, with
Secure Boot, a TPM and three network cards, move because a person asks. One without a TPM, which high availability would not move, moves because it is
asked to it, and because it empties a node for its maintenance. (Those with encrypted disks do not move to another node yet.) With FIRMWARE=bios
or uefi in the environment that one has it, without Secure Boot. What a thread once touched of its stack stays in its memory, so nothing is lost between two looks. What a move cannot do is told and
counts as a failure. It ends with 0 if each kind of move was seen to end well and no service ended by itself. KIND is only a name.
"""
import json, os, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, HERE + "/../../crates/oxhive-store/tests/real"]
import three_servers as three
from servers import running
from three_servers import ask, check, must, say, task, until

# In the server. A stack is a private piece with one that nobody can touch before it. What starts at a whole 64 MiB is memory of the allocator.
LOOK = r'''
import json, os, re
out = {}
for p in filter(str.isdigit, os.listdir("/proc")):
    try:
        exe = os.readlink(f"/proc/{p}/exe")
        if not exe.startswith("/usr/lib/oxhive/oxhive") and not exe.startswith("/usr/bin/oxhive"):
            continue
        status = dict(l.split(":", 1) for l in open(f"/proc/{p}/status"))
        guard, size, stack, most, huge = None, 0, False, (0, 0), 0
        for l in open(f"/proc/{p}/smaps"):
            m = re.match(r"([0-9a-f]+)-([0-9a-f]+) (\S+) \S+ \S+ (\d+)\s*(\S*)", l)
            if m:
                a, b = int(m[1], 16), int(m[2], 16)
                stack = guard == a and m[3] == "rw-p" and m[4] == "0" and b - a >= 1 << 20 and a % (64 << 20)
                guard, size = (b if m[3] == "---p" else None), (b - a) >> 10
            elif stack and l.startswith("Rss:"):
                most = max(most, (int(l.split()[1]), size))
            elif stack and l.startswith("AnonHugePages:"):
                huge += int(l.split()[1])
    except OSError:
        continue
    out[p] = [os.path.basename(exe), *most, int(status["VmRSS"].split()[0]), int(status["Threads"]), huge]
print(json.dumps(out))
'''
# Why a machine is not protected, when it is the store that does not answer.
STORE = r"""
systemctl show oxhive-store -p NRestarts,ExecMainStartTimestamp,Result
journalctl -b -u oxhive-store --no-pager | tail -60
p=$(pidof oxhive-store | cut -d' ' -f1); echo "threads: $(ls /proc/$p/task | wc -l), sockets: $(ss -xp | grep -c oxhive-store)"
for t in /proc/$p/task/*/wchan; do cat $t; echo; done | sort | uniq -c
find /var/lib/oxhive -path '*notes*' -name '*.json' -printf '%s %TT %f\n'
"""
# What the services and that machine wrote, when something went wrong.
LOGS = """journalctl --no-pager -b -n 80 -u oxhive -u oxhive-machines -u oxhive-node
for f in /var/lib/oxhive/logs/*.log /var/lib/oxhive/vms/103/*.log; do echo "---- $f"; tail -n 150 $f | grep -v Password: | cut -c1-600; done
dmesg | tail -n 30"""
LIMITS = ("for u in $(systemctl list-units --all --plain --no-legend 'oxhive*.service' | cut -d' ' -f1); do "
          "echo $u $(systemctl show $u -p ActiveState,Result,NRestarts,LimitSTACK,MemoryMax,MemoryCurrent --value | tr '\\n' ' '); done")


def look(s):
    return json.loads(s.sh("python3 -", input=LOOK))


def stacks(T, after):
    """The most of each program in the three servers."""
    most = {}
    for s in T.all:
        for name, used, size, *_ in look(s).values():
            most[name] = max(most.get(name, (0, 0)), (used, size))
    say(f"STACKS after {after}: " + ", ".join(f"{n} {u} of {z}" for n, (u, z) in sorted(most.items(), key=lambda x: -x[1][0])))


def rest(T):
    time.sleep(90)
    for s in T.all[:1]:
        found = look(s)
        for name, used, size, rss, threads, huge in sorted(found.values()):
            say(f"REST {name}: {rss} KiB in memory, {threads} threads, the deepest {used} of {size} KiB, {huge} KiB of stacks in huge pages")
        say(f"REST all: {sum(v[3] for v in found.values())} KiB in {len(found)} processes")
    for s in T.all:
        for l in s.sh(LIMITS).splitlines():
            say(f"UNIT {s.name} {l}")
        check(not s.sh("systemctl list-units --all --state=failed --plain --no-legend 'oxhive*'").strip(), f"no unit of {s.name} has failed")


def home(T, id):
    got = [s for s in T.all if s.api("GET", f"/vms/{id}")[0] == 200]
    return got[0] if len(got) == 1 else None


def alive(T, id):
    h = until(f"one server has {id}", lambda: home(T, id), 120)
    return h, h.api("GET", f"/vms/{id}")[1].get("status") == "running" and [running(s, id) for s in T.all] == [int(s is h) for s in T.all]


def main():
    from servers import Servers
    package, image, kind = sys.argv[1], sys.argv[2], (sys.argv[3:] or [""])[0]
    say("this computer:", next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), "| the programs:", kind)
    with Servers(["a", "b", "c"], image=image, memory=3584, cpus=2) as s:
        T = three.Trial(s, image)
        T.nested = True
        try:
            for x in T.all:
                # What is measured has to fit, also where a service does not say itself how much its threads have.
                x.sh("mkdir -p /etc/systemd/system/service.d && printf '[Service]\\nEnvironment=RUST_MIN_STACK=16777216\\n' > /etc/systemd/system/service.d/room.conf && ip link add br0 type bridge && ip link set br0 up")
            s.install(package)
            rest(T)
            for x in T.all:
                x.sh("systemctl enable --now oxhive-net", 120)
            s.pair(*T.all)
            T.who = {x.name: ask(x, "GET", "/nodes")["fingerprint"] for x in T.all}
            T.pool = T.found("safe")
            for x in T.all:
                must(x, "POST", "/storage/replicated", T.pool | {"capacity_mib": 6 * 1024})
            s.cluster(*T.all)
            stacks(T, "the start")
            safe, own = {"size_gib": 1, "location": "safe"}, {"size_gib": 1}
            a, good = T.all[0], {}
            for id, name, disks in ((101, "replicated", [safe, safe]), (102, "copied", [own, own, own]), (103, "protected", [safe, safe])):
                settings = {"name": name, "cores": 1, "memory_mib": 256, "firmware": "uefi", "secure_boot": True, "tpm": id != 103} | ({"firmware": os.environ["FIRMWARE"], "secure_boot": False} if id == 103 and os.environ.get("FIRMWARE") else {}) | {"networks": [{"mode": "bridge", "bridge": "br0"}] * 3}
                why = task(a, "POST", "/vms", {"id": id, "settings": settings, "disks": disks}) or task(a, "POST", f"/vms/{id}/power/start")
                if check(not why, f"{name}: it is made and runs", why or ""):
                    good[id] = name
            stacks(T, "making them")
            for id, name in good.items():
                for turn in range(3):
                    h = home(T, id)
                    to = next(x for x in T.all if x is not h)
                    trip = {"node": T.who[to.name], "pause_ms": 10000} | ({"disks": "copy"} if id == 102 else {})
                    why = task(h, "POST", f"/vms/{id}/migrate", trip)
                    now, runs = alive(T, id)
                    check(not why and now is to and runs, f"{name}: a person moves it, {turn}", why or "")
                stacks(T, f"moving the one that is {name}")
            h = home(T, 103)
            until("it is protected", lambda: h.api("PUT", "/ha/machines/103", {"order": 1})[0] == 204, 300)
            state = lambda: h.api("GET", "/ha")[1]["ha"]["data"]
            words = [None]

            def armed():
                m = next((m for m in state()["machines"] if m["id"] == 103), None)
                if m and m.get("text") != words[0]:
                    words[0] = m.get("text")
                    say("     high availability says of it:", words[0])
                return m and m["armed"] and m["running"]
            try:
                until("it is armed", armed, 300)
            except TimeoutError as e:
                for x in T.all:
                    say(f"the store of {x.name}:\n{x.run(STORE, 60)[1]}")
                raise TimeoutError(f"{e}: {json.dumps([m for m in state()['machines'] if m['id'] == 103])} {json.dumps(ask(h, 'GET', '/vms/103').get('ha'))}") from None
            # At first it says that no other node could: they look at it after it is protected.
            record = lambda: next((m for m in state()["machines"] if m["id"] == 103), {})
            try:
                until("another node could start it", lambda: record().get("could_start_on"), 180)
            except TimeoutError:
                pass
            m = record()
            check(m.get("could_start_on"), "another node could start it", f"{m.get('text')} {m.get('cannot')}")
            ids = {n["name"]: n["id"] for n in ask(h, "GET", "/cluster").get("data", {}).get("nodes", [])}
            to = next(x for x in T.all if x is not h)
            said = [None]

            def asked():
                said[0] = h.api("POST", "/ha/machines/103/move", {"to": ids[to.name]})
                return said[0][0] in (200, 204)
            try:
                # One that has just arrived is given a while first.
                until("high availability accepts to move it", asked, 180)
                until("it is there", lambda: home(T, 103) is to, 400)
            except TimeoutError as e:
                raise TimeoutError(f"{e}: {said[0]}, {next(m for m in state()['machines'] if m['id'] == 103)}") from None
            check(alive(T, 103)[1], "high availability moves it because it is asked")
            for s in T.all:
                say(f"{s.name} keeps in notes:", " ".join(s.sh("find /var/lib/oxhive -path '*notes*' -name '*.json' -printf '%f %s; '").split()))
            stacks(T, "the move by high availability")
            for id in good:
                if id != 103:
                    x = home(T, id)
                    must(x, "POST", f"/vms/{id}/power/stop")
                    must(x, "DELETE", f"/vms/{id}")
            h = home(T, 103)

            def empty():
                code, p = h.api("POST", "/ha/plan")
                if code != 200 or p["blockers"] or p["undecided"]:
                    raise OSError(str(p)[:500])
                say("     its plan:", [x["text"] for x in p["steps"]])
                return h.api("POST", "/ha/maintenance", {"plan": p["id"], "accept_risk": True, "accept_stops": bool(p["stops"]), "accept_power_cut": [m["id"] for m in p["stops"]]})[0] == 204
            for n in range(20):
                try:
                    if empty():
                        break
                except OSError as e:
                    why = e
                time.sleep(5)
            else:
                raise OSError(f"the maintenance does not begin: {why}")
            until("the node is empty", lambda: home(T, 103) not in (None, h), 600)
            check(alive(T, 103)[1], "high availability moves it by itself, for the maintenance of its node")
            stacks(T, "the maintenance")
            for x in T.all:
                got = x.sh("journalctl --no-pager -b -u 'oxhive*' | grep -cE 'overflowed|dumped core|status=6/ABRT|panicked' || true").strip()
                check(got == "0", f"no service of {x.name} ended by itself", got)
        except (Exception, SystemExit) as e:
            check(False, f"{type(e).__name__}: {e}")
        if three.failed:
            for x in s:
                print(f"######## {x.name}\n{x.run(LOGS, 60)[1]}", flush=True)
    say(f"{len(three.failed)} failed")
    for f in three.failed:
        print("  ", f)
    return bool(three.failed)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(main())
