#!/usr/bin/env python3
"""The balance and the rules between machines, in separate servers (servers.py) with the whole package.

    sudo packaging/trial/balance.py --throwaway --image debian-13-generic-amd64.qcow2 --deb oxhive.deb --part PART

guarded   the node that moves a protected machine loses its power halfway
loose     the same with one that is not protected
dies      a node dies, with rules that must be met and with preferences
rest      a machine that a person moved is left alone for a day
pause     and so is one whose last move stopped it for longer than what is allowed
halfway   no rules, and switched off halfway
holds     a slow drive, a person that moves something, and a maintenance
dead      the module killed in all the nodes for a quarter of an hour
kinds1    by itself: together, and never
kinds2    by itself: only, and apart
work      a node with too much work, from two machines that do nothing but work
page      the page pressed in a real browser: balance.mjs, which wants Node 22 and Chrome
capacity  the page of Capacity with its module, when that one sees nothing, hangs or is not there, and without one of the nodes: capacity.mjs
losing    a machine that somebody would lose: not by itself, and by a person in the page: losing.mjs, with the same as `page`

Three nodes and a server for the network drive, which never fails here. The data of the cluster is on their drives. A
machine is left alone for a day after it arrives: instead of waiting, the clocks of all are put a day ahead once the
machines are there. After that, the module wants 45 minutes of measures, and has to take them: in `guarded` it does so with
the clocks as they are, and in the others they go twice as fast until it has them, with everything working.

Which clock is which: the leases of high availability, of the cluster and of the guard of each machine count from when the
server booted (CLOCK_BOOTTIME), and so do the waits of the balance. They do not see any of this, and each step that
moves the clocks measures it. The day of rest, the hours and the measures go by the date, and they do.
"""
import argparse, base64, json, os, secrets, shutil, subprocess, sys, threading, time
from servers import Servers, Failed, check, failed, find, running, say, small_machine, until

LONG = 5400


def settles(what, good, limit=180):
    """Whether it is so in the end. Each node tells the others how it is now and then, so what is asked of one may be from before."""
    try:
        return bool(until(what, good, limit, 2))
    except Failed as e:
        say("  ", e)
        return False


def step(what):
    """With the memory of the computer: a lack of it must not look like something else."""
    free = {k: int(v.split()[0]) >> 10 for k, v in (x.split(":", 1) for x in open("/proc/meminfo")) if k in ("MemAvailable", "SwapFree")}
    say(f"== {what} | free in the computer: {free['MemAvailable']} MiB, and {free['SwapFree']} of swap")


class Trial:
    def __init__(self, s):
        self.s, self.nodes, self.ids = s, [s["a"], s["b"], s["c"]], {}

    def any(self):
        return next(x for x in self.nodes if x.on)

    def look(self, at=None):
        """What the page of the balance shows, in one that is on."""
        s = at or self.any()
        status, v = s.api("GET", "/balance", limit=20)
        if status != 200 or v.get("state") != "ok" or not v["data"].get("ready"):
            raise Failed(f"{s.name}: the balance says {status} {str(v)[:300]}")
        return v["data"]

    def id(self, node):
        if node not in self.ids:
            self.ids.update({n["name"]: n["id"] for n in self.look()["nodes"]})
        return self.ids[node]

    def where(self, name, d=None):
        return next((m for m in (d or self.look())["machines"].values() if m["name"] == name), None)

    def rules(self, *these):
        """Those and no others: (kind, machines, nodes, must)."""
        def write():
            d = self.look()
            who = {m["name"]: i for i, m in d["machines"].items()}
            book = [{"id": f"r{i}", "name": f"{kind} {' '.join(names)}", "kind": kind, "must": must,
                     "machines": {who[n]: n for n in names}, "nodes": [self.id(n) for n in nodes]} for i, (kind, names, nodes, must) in enumerate(these)]
            s = self.any()
            said = s.must("POST", "/balance/rules/check", {"rules": book})
            status, v = s.api("PUT", "/balance/rules", {"rules": book, "version": d["version"]})
            if status != 204:
                raise Failed(f"the rules were refused: {status} {v}")
            return said
        said = until("the rules are written", write, 240, 3)
        say("rules:", these, "|", json.dumps(said, ensure_ascii=False))
        until("all have them", lambda: all(len(self.look(x)["rules"]) == len(these) for x in self.nodes if x.on), 60)
        return said

    def way(self, itself, pause=60000, protected=True):
        def write():
            status, v = self.any().api("PUT", "/balance/way", {"itself": itself, "protected": protected, "pause": pause})
            if status != 204:
                raise Failed(f"{status} {v}")
            return True
        until("the way is written", write, 120, 3)

    def log(self):
        return self.look()["auto"]["log"]

    def follow(self, what, good, limit, every=2):
        """Until `good` says so, telling each thing that changes. None if it does not happen."""
        end, was = time.time() + limit, {}
        while time.time() < end:
            try:
                d = self.look()
                x = d["auto"]
                now = {"waits": (x["waits"] or "").split(" It waits")[0], "order": x["order"] and (x["order"]["n"], x["order"]["proposal"]["title"], x["order"]["began"]),
                       "unmet": list(d["unmet"].values()), "hold": d["hold"], "stuck": sorted({w.split(": ")[-1] for s in d["stuck"] for w in s["why"]}), "log": len(x["log"])}
                for k, v in now.items():
                    if was.get(k) != v:
                        say("  ", k, json.dumps(v, ensure_ascii=False)[:600])
                was = now
                if r := good(d):
                    return r
            except (Failed, OSError, KeyError, TypeError) as e:
                if was.get("error") != str(e):
                    was["error"] = str(e)
                    say("   not told:", str(e)[:300])
            time.sleep(every)
        say("   not in", limit, "s:", what)

    def quiet(self, seconds, what):
        """Nothing begins in that time."""
        step(what)
        before = len(self.log())
        bad = self.follow(what, lambda d: d["auto"]["order"] or len(d["auto"]["log"]) > before, seconds)
        return check(not bad, f"no move in {seconds // 60} min: {what}")

    def moved(self, before, limit=LONG):
        """The move after the first `before` ones, once it has ended."""
        e = self.follow("a move ends", lambda d: len(d["auto"]["log"]) > before and d["auto"]["log"][before], limit)
        if e:
            say("   ended:", json.dumps(e, ensure_ascii=False))
        return e

    def begins(self, name, limit=LONG):
        """The order that moves that machine, when it has written that it begins."""
        def now(d):
            o = d["auto"]["order"]
            return o if o and o["began"] is not None and o["proposal"]["steps"][o["at"]]["name"] == name else None
        return self.follow(f"{name} begins to move", now, limit, 0.3)

    def many(self, id):
        return {x.name: running(x, id) for x in self.nodes if x.on}

    def protect(self, at, id):
        """It is asked of the node that has it."""
        until(f"{id} is protected", lambda: at.api("PUT", f"/ha/machines/{id}", {"order": 1})[0] == 204, 120, 2)

    def armed(self, *ids):
        until(f"{ids} have their protection", lambda: all(m["armed"] for m in self.guarded() if m["id"] in ids) and len([m for m in self.guarded() if m["id"] in ids]) == len(ids), 180, 2)

    def guarded(self):
        return find(self.any().must("GET", "/ha"), "machines")

    def guard(self, id):
        return next(m for m in self.guarded() if m["id"] == id)

    def clocks(self):
        """Of each node: the date, the time since it booted, and that of the computer."""
        out = {}
        for x in self.nodes:
            date, up = x.sh("date +%s.%N; cut -d' ' -f1 /proc/uptime").split()
            out[x.name] = float(date), float(up), time.time()
        return out

    def untouched(self, was, leases, what):
        """What the leases go by has gone as the computer, and they are the same ones."""
        now, bad = self.clocks(), []
        for n, (date, up, real) in now.items():
            gone = real - was[n][2]
            say(f"   {n}: {gone:.0f} s in the computer, {up - was[n][1]:.0f} s since it booted (leases), {date - was[n][0]:.0f} s by its date (rest and measures)")
            if abs(up - was[n][1] - gone) > 3:
                bad.append(n)
        after = self.leases()
        check(not bad and after == leases, f"{what}: the clock of the leases did not notice, and no protection was lost", bad, "" if after == leases else (leases, after))

    def leases(self):
        """Each protected machine: its node, which start it is in, and whether it has its protection."""
        return {m["id"]: (m["target"], m["running"], m["armed"]) for m in self.guarded()}

    def tomorrow(self):
        """The dates of all, a day ahead at once."""
        was, leases = self.clocks(), self.leases()
        for x in self.nodes:
            x.ahead += 86400
        threads = [threading.Thread(target=x.sh, args=("date -s '+1 day'",)) for x in self.nodes]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.s.wait_cluster(*self.nodes)
        step("the dates are a day ahead")
        time.sleep(20)
        self.untouched(was, leases, "a day ahead")
        # What a node told before counts until it tells again, some minutes later. Then it has nothing of the last hour.
        until("nobody counts what was measured yesterday", lambda: all(n["cpu"] is None for n in self.look()["nodes"]), 900, 5)

    def measured(self, fast=True):
        """Until every node has its measures of the last hour, which its machines have by then too."""
        began, enough = time.time(), threading.Event()
        was, leases = self.clocks(), self.leases()

        def hurry(x):
            while not enough.wait(5):
                if x.run("date -s '+5 seconds'", 20)[0] == 0:
                    x.ahead += 5
        threads = [threading.Thread(target=hurry, args=(x,)) for x in self.nodes if fast]
        for h in threads:
            h.start()
        try:
            until("all have measured", lambda: all(n["cpu"] is not None for n in self.look()["nodes"]) and not self.look()["hold"], 4800, 10)
        finally:
            enough.set()
            for h in threads:
                h.join()
        step(f"measured in {(time.time() - began) / 60:.0f} min, with the dates {'twice as fast' if fast else 'as they are'}")
        self.untouched(was, leases, "while it measured")

    def back(self, node):
        node.start()
        self.s.wait_cluster(*self.nodes)
        until(f"the balance of {node.name}", lambda: self.look(node), 180, 2)


def begin(s, deb):
    a, b, c, nas = s
    step("four servers")
    s.install(deb, on=[a, b, c])
    s.cluster(a, b, c, modules=("cluster", "ha", "balance"))
    s.pair(a, b, c)
    s.nfs(nas, on=[a, b, c])
    t = Trial(s)
    until("the balance of all", lambda: all(t.look(x) for x in t.nodes), 180, 2)
    step("a cluster of three")
    return t


def prepare(t, on, guarded=(), fast=True):
    """Small machines that rested long ago and are measured: {node: {number: name}}."""
    for x, those in on.items():
        for id, name in those.items():
            small_machine(t.s[x], id, name)
    for x, those in on.items():
        for id in those:
            if id in guarded:
                t.protect(t.s[x], id)
    if guarded:
        t.armed(*guarded)
    until("the balance knows them, and which are protected", lambda: all((m := t.where(n)) and (id not in guarded or m["protected"]) for those in on.values() for id, n in those.items()), 900, 5)
    if fast is not None:
        t.tomorrow()
        t.measured(fast)


def cut_halfway(t, id):
    """Cuts the power of a when the machine begins to arrive at another node. What it returns waits for that, and gives that node, whether
    a still had the machine, and when it was. Each server looks by itself: the whole move takes some two seconds, and asking from here is too slow."""
    a, b, c = t.nodes
    there, left, seen = f"pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)' >/dev/null", threading.Event(), []

    def leaves():
        a.run(f"while {there}; do sleep 0.05; done", LONG)
        left.set()

    def comes(x):
        if x.run(f"until {there} || [ -e /run/enough ]; do sleep 0.05; done; {there}", LONG)[0] == 0 and not seen:
            had = not left.is_set()
            a.cut_power()
            seen.append((x, had, time.time()))
    for f, of in ((leaves, ()), (comes, (b,)), (comes, (c,))):
        threading.Thread(target=f, args=of, daemon=True).start()

    def wait():
        until("it arrives somewhere", lambda: seen, 120, 0.1)
        for x in (b, c):
            x.run("touch /run/enough")
        return seen[0]
    return wait


def cut(t, id, name, guarded):
    """The one that moves it is the one that has it, and it loses its power halfway."""
    a, b, c = t.nodes
    prepare(t, {"a": {id: name}}, [id] if guarded else [], fast=not guarded)
    before = len(t.log())
    t.rules(("never", [name], ["a"], False))
    arrives = cut_halfway(t, id)
    t.way(True)
    order = t.begins(name)
    if not check(order, f"the balance begins to move {name} by itself"):
        return
    there, halfway, at = arrives()
    step("a without power")
    check(halfway, f"while {name} was in a and arriving at {there.name}")
    if guarded:
        good = settles("it runs elsewhere", lambda: (m := t.guard(id))["armed"] and m["target"] != t.id("a") and sum(t.many(id).values()) == 1, 240)
        took = time.time() - at
        # What comes after is tried all the same, and above all that it never runs twice.
        check(good and took < 120, f"{name} is protected and runs once after {took:.0f} s: {t.many(id)}, {t.guard(id)['text']}")
    else:
        time.sleep(60)
        check(sum(t.many(id).values()) <= 1, f"{name} runs at most once: {t.many(id)}")
    # For longer than a node is waited for.
    seen, copies = {}, []

    def closed(d):
        copies.append(sum(t.many(id).values()))
        if o := d["auto"]["order"]:
            seen[o["n"]] = o["proposal"]["title"]
        return not d["auto"]["order"]
    check(t.follow("its order is closed", closed, 1200), f"another node closes the order of the one that is gone, {time.time() - at:.0f} s after the cut: {seen}")
    t.follow("anything else", lambda d: closed(d) and False, 300)
    check(set(seen) <= {order["n"]}, f"and nobody has ordered anything else meanwhile: {seen}")
    t.back(a)
    time.sleep(90)
    if guarded:
        settles("it runs again, protected", lambda: copies.append(sum(t.many(id).values())) or copies[-1] == 1 and t.guard(id)["armed"], 240)
    many = t.many(id)
    check(max([*copies, sum(many.values())]) <= 1, f"{name} never ran twice, looked at {len(copies)} times")
    check(sum(many.values()) == 1 if guarded else sum(many.values()) <= 1, f"a is back, and {name} runs {sum(many.values())} times: {many}")
    for e in t.log()[before:]:
        say("   log:", json.dumps(e, ensure_ascii=False))
    same = [json.dumps(t.look(x)["auto"]["log"], sort_keys=True) for x in t.nodes]
    check(len(set(same)) == 1, "the three nodes tell the same story")


def guarded(t):
    cut(t, 101, "guarded", True)


def loose(t):
    cut(t, 102, "loose", False)


def dies(t):
    a, b, c = t.nodes
    guard = range(111, 118)
    prepare(t, {"a": {111: "never-b", 112: "only-a", 113: "tied", 114: "apart-1", 116: "pair-1"}, "b": {115: "apart-2", 117: "pair-2"}}, guard, fast=None)
    # The others say no until they see what is kept beside its disks, and are asked again after half a minute. Until then it is not the rule that keeps one off.
    until("the other two could start each one", lambda: all(len(t.guard(i)["could_start_on"]) == 2 for i in guard), 300, 3)
    # The balance reads the cluster every ten seconds.
    time.sleep(15)
    said = t.rules(("never", ["never-b"], ["b"], True), ("only", ["only-a"], ["a"], False), ("only", ["tied"], ["a"], True), ("apart", ["apart-1", "apart-2"], [], True), ("together", ["pair-1", "pair-2"], [], True))
    check("tied" in json.dumps(said["warnings"]), "when they are written it says that `tied` would stay off without a:", said["warnings"])
    status, v = b.api("POST", "/balance/rules/check", {"rules": [{"id": "x", "name": "x", "kind": "apart", "must": True, "nodes": [], "machines": {i: m["name"] for i, m in list(t.look()["machines"].items())[:4]}}]})
    check(status == 400, "four apart with three nodes is refused when it is written:", v)
    time.sleep(30)
    a.cut_power()
    at = time.time()
    step("a without power")
    others = [111, 112, 114, 116]
    took = until("those of a run elsewhere", lambda: all(sum(t.many(i).values()) == 1 for i in others) and time.time() - at, 240, 1)
    say(f"   {took:.0f} s after the cut:", {i: t.many(i) for i in guard})
    check(running(c, 111) == 1, "the one that must not be on b is on c")
    check(sum(t.many(112).values()) == 1, "a preference keeps nothing off, and it says so:", t.guard(112)["note"] or t.guard(112)["text"])
    check("only only-a" in json.dumps(t.guard(112)), "with the name of the rule")
    check(running(c, 114) == 1 and running(b, 115) == 1, "those that must be apart are")
    check(sum(t.many(116).values()) == 1 and sum(t.many(117).values()) == 1, "together keeps nothing off:", t.many(116), t.many(117))
    time.sleep(60)
    check(sum(t.many(113).values()) == 0, "the one that must be on a waits for it:", t.guard(113)["text"], json.dumps(t.guard(113)["cannot"], ensure_ascii=False))
    t.back(a)
    check(until("the one that waited runs on a", lambda: running(a, 113) == 1, 240, 1), "a is back, and so is the one that waited")
    check(all(sum(t.many(i).values()) == 1 for i in guard), "each one runs once:", {i: t.many(i) for i in guard})


def by_hand(t, delay=0):
    """A move by a person, from a to b."""
    a, b, c = t.nodes
    prepare(t, {"a": {201: "carried"}}, [201], fast=None)
    if delay:
        b.slow_wire(delay_ms=delay)
    a.must("POST", "/ha/machines/201/move", {"to": t.id("b")})
    until("it is on b", lambda: (m := t.guard(201))["target"] == t.id("b") and m["armed"], 240, 1)
    b.slow_wire()


def says(words):
    return lambda d: words in (why := json.dumps([d["stuck"], d["auto"]["waits"]], ensure_ascii=False)) and why


def goes(t):
    e = t.moved(0, 1800)
    check(e and not e["failed"] and running(t.s["b"], 201) == 0 and sum(t.many(201).values()) == 1, "then it moves, once")


def rest(t):
    by_hand(t)
    t.way(True)
    t.rules(("never", ["carried"], ["b"], False))
    # Measured before the clocks are changed, or that would be the reason.
    t.measured()
    rests = t.follow("it rests", says("moved less than a day ago"), 900)
    check(rests and not t.log(), "it was moved today, so it is left alone, although a rule is not met:", rests)
    t.tomorrow()
    t.measured()
    goes(t)


def pause(t):
    # It stops for more than 0.1 s, the least that can be chosen: the network answers late.
    by_hand(t, 60)
    t.tomorrow()
    t.way(True, pause=100)
    t.rules(("never", ["carried"], ["b"], False))
    t.measured()
    spared = t.follow("it is spared", says("its last move stopped it for"), 900)
    check(spared, "a protected machine whose last move stopped it for longer than what is allowed is left alone:", spared)
    t.quiet(780, "the longest pause is shorter than that of its last move")
    t.way(True)
    goes(t)


def halfway(t):
    a, b, c = t.nodes
    prepare(t, {"a": {202: "two-1", 203: "two-2"}})
    t.way(True)
    t.quiet(900, "there are no rules")
    t.rules(("never", ["two-1", "two-2"], ["a"], False))
    first = t.follow("one begins", lambda d: (o := d["auto"]["order"]) and o["began"] is not None and o, 1800, 0.3)
    t.way(False)
    e = first and t.moved(0, 300)
    check(e and len(e["made"]) == 1, "switched off halfway, the step that had begun ends")
    t.quiet(900, "it was switched off, although a rule is not met")
    check(len([n for n in (202, 203) if running(a, n)]) == 1, "one moved and the other stayed")
    n = len(t.log())
    t.way(True)
    t.moved(n, 1500)
    check(not running(a, 202) and not running(a, 203), "on again, it goes on with the other one")


def holds(t):
    a, b, c = t.nodes
    prepare(t, {"a": {204: "slow", 205: "busy", 209: "person"}})
    t.way(True)
    for x in t.nodes:
        x.slow_disk(writes=8)
    t.rules(("never", ["slow"], ["a"], False))
    said = t.follow("it says that a drive is slow", lambda d: "drive that is slow" in (d["auto"]["waits"] or "") and d["auto"]["waits"], 900)
    check(said, "it waits for a slow drive:", said)
    t.quiet(780, "the drives are slow")
    prints = {n["name"]: n["fingerprint"] for n in a.must("GET", "/nodes")["nodes"]}
    for x in t.nodes:
        x.slow_disk()
    a.must("POST", "/vms/209/migrate", {"node": prints["c"]})
    at = time.time()
    begun = t.begins("slow", 1800)
    check(begun and time.time() - at > 590, f"after a person moves something it waits: {time.time() - at:.0f} s until it begins")
    e = t.moved(0, 300)
    check(e and not e["failed"], "and then it moves")
    plan = c.must("POST", "/ha/plan")
    c.must("POST", "/ha/maintenance", {"plan": plan["id"], "accept_risk": True})
    t.rules(("never", ["busy"], ["a"], False))
    t.quiet(900, "a node is in maintenance")
    check(t.look()["hold"], "and it says why:", t.look()["hold"])


def dead(t):
    a, b, c = t.nodes
    prepare(t, {"a": {210: "guard"}, "b": {211: "loose"}}, [210])
    alive = lambda: [x.sh("pgrep -f '^[^ ]*qemu-system' | sort; pgrep -x oxhive-ha; pgrep -x oxhive-cluster; pgrep -x oxhive-vm") for x in t.nodes]
    was, end, bad, killed = alive(), time.time() + 900, [], 0
    step("the module killed, again and again")
    while time.time() < end:
        for x in t.nodes:
            killed += x.run("pkill -9 -x oxhive-balance")[0] == 0
            status, v = x.api("GET", "/ha")
            if status != 200 or v["ha"]["state"] != "ok":
                bad.append((x.name, status, str(v)[:200]))
        time.sleep(2)
    now = alive()
    check(killed > 3 and now == was and not bad, f"killed {killed} times in 15 min: every machine and every other program is the same one, and high availability answered always", bad[:3], "" if now == was else (was, now))
    until("it is back in all", lambda: all(t.look(x) for x in t.nodes), 300, 3)
    t.way(True)
    t.rules(("never", ["guard", "loose"], ["a"], False))
    e = t.moved(0, 2400)
    check(e and not e["failed"] and sum(t.many(210).values()) == 1, "back again, it does its work")


def kinds(t, on, *rules):
    prepare(t, on)
    t.way(True)
    for rule, right in rules:
        n = len(t.log())
        t.rules(rule)
        e = t.moved(n, 1500)
        check(e and not e["failed"] and settles("the rule is met", lambda: right(lambda name: t.where(name)["node"])), "met by itself:", rule[0], "|", e and [(m["name"], m["promised"], m["took"], m["stopped"]) for m in e["made"]])
        t.quiet(780, "the rule is met")
    ids = [i for those in on.values() for i in those]
    check(all(sum(t.many(i).values()) == 1 for i in ids), "each machine runs once:", {i: t.many(i) for i in ids})


def kinds1(t):
    kinds(t, {"a": {221: "one", 223: "alone"}, "b": {222: "two"}},
          (("together", ["one", "two"], [], False), lambda at: at("one") == at("two")),
          (("never", ["alone"], ["a"], False), lambda at: at("alone") != t.id("a")))


def kinds2(t):
    kinds(t, {"a": {224: "one", 225: "two", 226: "alone"}},
          (("only", ["alone"], ["c"], False), lambda at: at("alone") == t.id("c")),
          (("apart", ["one", "two"], [], False), lambda at: at("one") != at("two")))


def work(t):
    a, b, c = t.nodes
    ids = {231: "busy-1", 232: "busy-2"}
    # Not one instruction but this one, again and again.
    turns = b"\xfa\xeb\xfe".ljust(510, b"\0") + b"\x55\xaa"
    for id, name in ids.items():
        small_machine(a, id, name, boots=turns)
    small_machine(b, 233, "idle")
    until("the balance knows them", lambda: all(t.where(n) for n in (*ids.values(), "idle")), 900, 5)
    t.way(True)
    t.tomorrow()
    t.measured()
    say("   nodes:", json.dumps(t.look()["nodes"]))
    said = t.follow("it is advised", lambda d: d["proposals"] and d["proposals"][0], 900)
    check(said and "processor" in said["wrong"] and "n a" not in said["title"], "it says that a has too much work:", said and [said[k] for k in ("title", "wrong", "gains", "costs")])
    e = t.moved(0, 4500)
    check(e and not e["failed"] and len(e["made"]) == 1, "it moves one of them by itself:", e and (e["title"], e["made"]))
    check(sorted(sum(t.many(i).values()) for i in ids) == [1, 1] and sum(running(a, i) for i in ids) == 1, "one busy machine on each of two nodes:", {i: t.many(i) for i in ids})
    t.quiet(600, "the work is shared out")


def browser(t, file, orders=None, **more):
    """Runs one of the files that press the page of `a`: whether all went well, and what it left written. `orders` is what it can
    ask for meanwhile, by name: it writes it in a file, which goes once it is done."""
    out, here = f"{t.s.work}/{file}.json", os.path.dirname(os.path.abspath(__file__))
    if os.path.exists(out):
        os.remove(out)
    step("the browser")
    # In the environment: anybody could read it in the order.
    env = os.environ | {"URL_": t.s["a"].page(), "PASSWORD": t.s["a"].password, "OUT": out, "SHOTS": f"{t.s.work}/pictures", "ORDER": f"{out}.order"} | more
    over, bad = threading.Event(), []

    def serve():
        while not over.wait(0.1):
            try:
                what = open(env["ORDER"]).read()
            except FileNotFoundError:
                continue
            if not what:
                continue
            step(what)
            try:
                orders[what]()
            except Exception as e:
                bad.append((what, repr(e)))
            os.remove(env["ORDER"])
    helper = threading.Thread(target=serve)
    helper.start()
    try:
        r = subprocess.run([shutil.which("node") or "node", f"{here}/{file}"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=2400)
    finally:
        over.set()
        helper.join()
    print(r.stdout, flush=True)
    if bad:
        say("   what it asked for failed:", bad)
    return r.returncode == 0 and not bad, json.load(open(out)) if os.path.exists(out) else {}


def blind(s):
    """The module of advice does not reach `oxhive-vm` any more. Everybody else does, and it goes on answering."""
    if s.run("command -v nft")[0] != 0:
        s.packages("nftables")
    s.sh("""set -e
        pid=$(pgrep -x oxhive-advice); mkdir -p /sys/fs/cgroup/blind; cat /proc/$pid/cgroup | cut -d: -f3 >/run/blind-was; echo $pid >/sys/fs/cgroup/blind/cgroup.procs
        nft 'add table inet blind; add chain inet blind out { type filter hook output priority 0; }; add rule inet blind out socket cgroupv2 level 1 "blind" tcp dport 8080 counter drop'
        # What it had open was from before that.
        for port in $(ss -Htnp state established dst 127.0.0.1:8080 | grep oxhive-advice | awk '{print $3}' | sed 's/.*://'); do ss -K sport = :$port >/dev/null; done""")


def sees(s):
    say("   what it tried:", s.sh("nft list chain inet blind out | grep counter").strip())
    s.sh("nft delete table inet blind; pgrep -x oxhive-advice >/sys/fs/cgroup$(cat /run/blind-was)/cgroup.procs; rmdir /sys/fs/cgroup/blind")


def hangs(s):
    s.sh("pgrep -x oxhive-advice >/run/hung && pkill -STOP -x oxhive-advice")


def alone(s):
    """Nobody touches it: the one that starts it has to notice, and put another one."""
    began = time.time()
    until("another module of advice", lambda: s.run("p=$(pgrep -x oxhive-advice) && [ \"$p\" != \"$(cat /run/hung)\" ] && python3 -c 'import urllib.request as u; u.urlopen(\"http://127.0.0.1:8097/healthz\", timeout=5)'")[0] == 0, 120)
    say(f"   replaced by itself, {time.time() - began:.0f} s after the page said that there was no news")


def without(s):
    """The one that starts it finds nothing to start."""
    s.sh("mv /usr/lib/oxhive/oxhive-advice /usr/lib/oxhive/advice.off && pkill -x oxhive-advice")


def restored(s):
    s.sh("mv /usr/lib/oxhive/advice.off /usr/lib/oxhive/oxhive-advice && systemctl restart oxhive")
    until("the module of advice", lambda: s.run("python3 -c 'import urllib.request as u; u.urlopen(\"http://127.0.0.1:8097/healthz\", timeout=5)'")[0] == 0 and s.api("GET", "/modules")[0] == 200, 120)


def capacity(t):
    a, b, c = t.nodes
    small_machine(a, 251, "small")
    # It is started while the page is open.
    small_machine(a, 252, "large", memory=1024, start=False)
    orders = {"cut": lambda: blind(a), "back": lambda: sees(a), "hang": lambda: hangs(a), "alone": lambda: alone(a), "stop": lambda: without(a), "start": lambda: restored(a)}
    good, did = browser(t, "capacity.mjs", orders, START="252")
    check(good and {"first", "then", "old", "again", "phone"} <= set(did), "all that was pressed went well")
    if not good:
        return
    say("   room for", did["first"]["room"], "and then", did["then"]["room"], json.dumps(did["then"]["rows"], ensure_ascii=False))
    # The same that the node says of itself.
    node = a.must("GET", "/node")
    mine = next(r for r in did["then"]["rows"] if r[0] == "a")
    check(node["memory_could"] >> 20 >= 64 + 1024 + 2 * 128, "the node counts both machines with what their QEMU take:", node["memory_could"] >> 20, "MiB, and the page:", mine)
    check(running(a, 251) == 1 and running(a, 252) == 1, "nothing of that touched the machines")
    c.cut_power()
    step("c without power")
    until("a knows that c is not there", lambda: "c" in json.dumps(a.must("POST", "/advice/what-if", {"what": "add", "count": 1, "cores": 1, "memory_mib": 64, "disk_gib": 0})["but"][-3:]), 180, 5)
    good, gone = browser(t, "capacity.mjs", GONE="c")
    check(good and gone["first"]["room"] < did["then"]["room"], "without c there is room for fewer:", gone.get("first", {}).get("room"))


def page(t):
    a, b, c = t.nodes
    prepare(t, {"a": {241: "one", 242: "two", 243: "three", 244: "four"}})
    good, did = browser(t, "balance.mjs")
    check(good and did == {"moved": "one", "deleted": True, "phone": True}, "all that was pressed went well:", did)
    check(running(a, 241) == 0 and sum(t.many(241).values()) == 1, "the machine that the page moved runs once, and not on a:", t.many(241))
    settles("b has the rule of the phone", lambda: [r["name"] for r in t.look(b)["rules"]] == ["From the phone"], 60)
    book = t.look(b)["rules"]
    check([r["name"] for r in book] == ["From the phone"] and book[0]["kind"] == "apart", "and the other nodes have the rule of the phone:", book)
    check(all(running(a, i) for i in (242, 243, 244)), "writing rules moved nothing")


def losing(t):
    a, b, c = t.nodes
    prepare(t, {"a": {261: "held", 262: "free"}})
    a.must("POST", "/users", {"name": "eva", "password": secrets.token_urlsafe(18), "access": {"role": "operator", "vms": [261]}})
    t.way(True)
    t.rules(("never", ["held", "free"], ["a"], False))
    e = t.moved(0, 1800)
    check(e and not e["failed"] and [m["name"] for m in e["made"]] == ["free"], "the one that nobody loses moves by itself:", e and e["title"])
    t.quiet(900, "somebody would lose the other one")
    check(running(a, 261) == 1, "and it is where it was")
    good, did = browser(t, "losing.mjs", MACHINE="held", WHO="eva")
    check(good and did == {"phone": True, "asked": True, "moved": "held"}, "all that was pressed went well:", did)
    check(running(a, 261) == 0 and sum(t.many(261).values()) == 1, "with a person's word it moved, and it runs once:", t.many(261))


PARTS = {f.__name__: f for f in (guarded, loose, dies, rest, pause, halfway, holds, dead, kinds1, kinds2, work, page, capacity, losing)}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--part", choices=PARTS, required=True)
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    o = p.parse_args()
    with Servers(["a", "b", "c", "nas"], image=o.image, memory={"nas": 1024, None: 3072}, work=o.work) as s:
        try:
            t = begin(s, o.deb)
            PARTS[o.part](t)
        except Exception as e:
            step("it failed")
            check(False, "it ended before its time:", repr(e))
            raise
    say(f"{len(failed)} failed")
    sys.exit(bool(failed))
