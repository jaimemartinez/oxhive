#!/usr/bin/env python3
"""The examples of the chapter "How to design it" of the guide, made with a sixteenth of their memory: whether everything fits, as the chapter
says, whether Capacity and Availability answer the same, and what happens when a node dies.

    sudo packaging/trial/design.py --deb FILE --image DEBIAN [--only workshop,company,used]

Three separate servers of servers.py, and another one with their network drive. The machines have no system: what is counted is their memory.
It ends with 1 if something was not as the chapter says (FAIL), and with 2 if the trial itself broke and proves nothing (BROKE)."""
import argparse, json, os, re, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import Servers, check, failed, protect, running, say, small_machine, until

broke = []
MIB = 64  # of each GiB of the chapter
COMPANY = {"north": {"db": 24, "files": 16}, "south": {"erp": 24, "web-1": 8, "names": 8}, "east": {"mail": 16, "web-2": 8, "watch": 8}}
WORKSHOP = {"north": {"erp": 16, "n-1": 8, "n-2": 8, "n-3": 8}, "south": {"mail": 8, "s-1": 8, "s-2": 8, "s-3": 8, "s-4": 8}}


def ask(x, words, **question):
    """In the page, as a person."""
    r = subprocess.run(["node", f"{HERE}/design.mjs", json.dumps(question), words], env=os.environ | {"PAGE": x.page(), "PASSWORD": x.first_password()}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    check(r.returncode == 0, "Capacity in the page,", question, "->", words, "" if r.returncode == 0 else "\n" + r.stdout[-3000:])
    for g in re.findall(r"^READ (.*)$", r.stdout, re.M):
        say("    ", json.loads(g).replace("\n", " | ")[:1500])


def what_if(x, **question):
    s, v = x.api("POST", "/advice/what-if", question)
    v = v.get("data", v) if isinstance(v, dict) else v
    if s != 200 or "fits" not in v:
        raise RuntimeError(f"what if: {s} {v}")
    return v


def make(S, plan, first, location):
    id, ids = first, {}
    for node, machines in plan.items():
        for name, gib in machines.items():
            small_machine(S[node], id, name, location, gib * MIB)
            ids[name] = id
            id += 1
    return ids


def seen(S, x, *names):
    """That the page of `x` knows exactly these nodes, and the machines of each one."""
    last = None

    def all_there():
        nonlocal last
        x.api("POST", "/advice/refresh", {})
        last = x.api("POST", "/advice/what-if", {"what": "fail", "node": names[0]})
        v = what_if(x, what="fail", node=names[0])
        return {n["name"] for n in v["nodes"] if n["memory_before"] > 0} == {n["name"] for n in v["nodes"]} == set(names) and v
    try:
        return until("Capacity knows the nodes", all_there, 300, 5)
    except Exception:
        say(f"Capacity of {x.name} was asked for {names}, and its last answer was", *last)
        raise


def workshop(S, nas):
    """Two nodes that are not a cluster: each one has room for the important machine of the other."""
    north, south = S["north"], S["south"]
    if any(len(x.must("GET", "/nodes")["nodes"]) != 1 for x in (north, south)):
        raise RuntimeError("it is for two nodes, and there are more")
    ids = make(S, WORKSHOP, 200, "nas")
    say(json.dumps(seen(S, north, "north", "south"))[:1500])
    v = what_if(north, what="move", vm=ids["erp"], node="north", to="south")
    check(v["fits"], "if north dies, erp fits in south:", v["text"], v["nodes"])
    # Each one answers with what it has seen itself, and it looks every ten minutes.
    seen(S, south, "south", "north")
    v = what_if(south, what="move", vm=ids["mail"], node="south", to="north")
    check(v["fits"], "if south dies, mail fits in north:", v["text"], v["nodes"])
    v = what_if(north, what="fail", node="north")
    check(not v["fits"], "but not everything that north had:", v["text"], [x["name"] for x in v["left"]])


def clean(*those):
    """What the part before made, also if it did not get to its end."""
    for x in those:
        for m in x.must("GET", "/vms"):
            if m["status"] != "stopped":
                x.must("POST", f"/vms/{m['id']}/power/stop")
            x.must("DELETE", f"/vms/{m['id']}")


def company(S, nas):
    """Three nodes that stand the loss of one, and one machine more that breaks it."""
    north, south, east = those = (S["north"], S["south"], S["east"])
    # Only now: for the workshop there are two, and a third one with nothing on it would have room for all.
    S.pair(*those)
    S.cluster(*those, told=60 * MIB)
    ids = make(S, COMPANY, 100, "nas")
    for node, machines in COMPANY.items():
        for name in machines:
            protect(S[node], ids[name])

    def all_covered():
        m = {m["id"]: m for m in north.must("GET", "/ha")["ha"]["data"]["machines"]}
        return len(m) == 8 and all(x["could_start_on"] for x in m.values()) and m
    m = until("all could start elsewhere", all_covered, 400, 2)
    say({x["name"]: x["could_start_on"] for x in m.values()})
    seen(S, north, "north", "south", "east")
    for name in COMPANY:
        v = what_if(north, what="fail", node=name)
        most = max(n["memory_after"] for n in v["nodes"] if n["name"] != name)
        check(v["fits"] and most == 56 * MIB, f"if {name} dies, everything fits, and the fullest one has {most / MIB:.0f} of 60 GiB:", {p["name"]: p["node"] for p in v["placed"]})
    ask(north, "Yes", what="A node fails", node="north")
    ask(north, "No", what="I add machines", count=4, cores=1, memory=1, disk=1)

    # The machine of tests of the exercise. It is not protected.
    small_machine(east, 150, "tests", "nas", 8 * MIB)
    last = None

    def known():
        nonlocal last
        # The one that is asked is the one that has to look.
        north.api("POST", "/advice/refresh", {})
        last = what_if(north, what="fail", node="north")
        return last["fits"] is False
    try:
        until("Capacity of north knows the new machine of east, and db no longer fits", known, 300, 5)
    except Exception:
        say("the last answer of Capacity in north, when it had to say that db does not fit:", json.dumps(last))
        raise
    v = what_if(north, what="fail", node="north")
    check([x["name"] for x in v["left"]] == ["db"], "with 8 GiB more in east, db has no room if north dies:", v["text"], v["left"])
    ask(north, "Without room", what="A node fails", node="north")
    until("Availability says it too", lambda: not next(m for m in north.must("GET", "/ha")["ha"]["data"]["machines"] if m["id"] == ids["db"])["could_start_on"], 120, 2)
    check(True, "and Availability says it before anything fails:", json.dumps(next(m for m in north.must("GET", "/ha")["ha"]["data"]["machines"] if m["id"] == ids["db"]))[:700])
    east.must("POST", "/vms/150/power/stop")
    until("all could start elsewhere again", all_covered, 200, 2)
    time.sleep(60)

    north.cut_power()
    began = time.time()
    lost = [ids[n] for n in COMPANY["north"]]
    until("both run elsewhere", lambda: all(running(south, i) + running(east, i) == 1 for i in lost), 200, 0.5)
    say(f"both after {time.time() - began:.0f} s")
    where = {n: x.name for x in (south, east) for n, i in ids.items() if running(x, i)}
    check(len(where) == 8, "north dies, and the eight machines run in two nodes:", where)
    for x in (south, east):
        say(x.name, x.sh("free -m | sed -n 2p"))


def used(S, nas):
    """What a node uses for itself, to compare it with the part that the chapter leaves."""
    for x in (S["south"], S["east"]):
        rows = x.sh(r"""for p in $(ps -eo pid=); do n=$(ps -o comm= -p $p) || continue; k=$(awk '/^Pss:/ {print $2}' /proc/$p/smaps_rollup 2>/dev/null); test -n "$k" && echo "$n $k"; done""")
        total = {}
        for r in rows.splitlines():
            n, k = r.rsplit(None, 1)
            kind = "machines" if n.startswith("qemu") else "Oxhive" if n.startswith("oxhive") else "the system"
            total[kind] = total.get(kind, 0) + int(k)
        mib = {k: round(v / 1024) for k, v in total.items()}
        say(f"{x.name} uses, in MiB:", mib, "with", x.sh("pgrep -c qemu-system || true"), "machines without a system")
        check(mib.get("Oxhive", 0) + mib["the system"] < 4096, "it is less than the 4 GiB that the chapter leaves")


PARTS = [workshop, company, used]

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--deb", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in PARTS))
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    only = A.only.split(",") if A.only else [f.__name__ for f in PARTS]
    with Servers(["north", "south", "east", "nas"], image=A.image, memory={"nas": 1024, None: 4096}, cpus={"nas": 1, None: 3}, work=A.work) as S:
        north, south, east, nas = S
        nodes = [north, south, east]
        S.install(A.deb, on=nodes)
        S.need("pgrep", "free", "awk", "qemu-io", on=nodes)
        S.pair(north, south)
        S.nfs(nas, on=nodes)
        for part in PARTS:
            if part.__name__ not in only:
                continue
            say(f"== {part.__name__}")
            try:
                part(S, nas)
            except Exception:
                broke.append(f"{part.__name__} did not get to its end: {traceback.format_exc()}")
                say("BROKE", broke[-1])
            if part is workshop:
                try:
                    clean(north, south)
                except Exception as e:
                    broke.append(f"the machines of the workshop are still there, so the rest proves nothing: {e}")
                    say("BROKE", broke[-1])
                    break
    say(f"{len(failed)} failed, {len(broke)} broke")
    for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
        say(kind, what[:600])
    sys.exit(1 if failed else 2 if broke else 0)
