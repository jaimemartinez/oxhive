"""The service of a node ends at once in each part of a move, on one side and on the other, and starts again: there has to be one machine, whole and running.

    ended.py BINARY [ROUNDS] [held]

As root it needs nothing, but `restless` looks at the memory with sudo. It ends with 0 if every case went well, and there was at least one of each part.
With `held` the move is stopped at each step of its end until the service is gone, one side, the other and both: chance rarely gives the moment
when the target already has the machine. Only a build for tests looks at that.
"""
import collections, os, signal, sys, time
from failing import ROOT
from restless import begin, memory, print_of, two_nodes

PARTS = ("preparing", "disks", "memory", "handing over")
STEPS = ("target arriving", "target noted", "source copying", "target armed", "source copied", "source ready", "source handed", "target complete", "target received", "target owned", "source told", "source moved",
         "source gone", "target started", "target resumed")
# Each of these has to have been seen, whoever ends.
NEEDED = ("source copying", "source handed", "target received", "target owned", "source gone")


def processes(o, id):
    found = []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            args = open(f"/proc/{p}/cmdline", "rb").read().split(b"\0")
            state = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[0]
        except OSError:
            continue
        if b"qemu-system" in args[0] and state != "Z" and any(o.data.encode() + b"/" in a and f"/{id}/".encode() in a for a in args):
            found.append(int(p))
    return found


def settled(nodes, id, limit=240):
    """The only node that has it, once nobody has anything left to do with it."""
    end, said = time.time() + limit, None
    while time.time() < end:
        seen = [o.call("GET", f"/vms/{id}") for o in nodes]
        has = [o for o, (s, v, _) in zip(nodes, seen) if s == 200]
        said = [(s, v if s != 200 else {k: v.get(k) for k in ("status", "migration")}) for s, v, _ in seen]
        if len(has) == 1:
            v = next(v for s, v, _ in seen if s == 200)
            if v["status"] == "running" and not v.get("migration") and [len(processes(o, id)) for o in nodes] == [int(o is has[0]) for o in nodes]:
                return has[0]
        time.sleep(0.5)
    raise SystemExit(f"it does not end: {said}, processes {[processes(o, id) for o in nodes]}")


def one(nodes, here, there, id, part, dies, later):
    """Ends the service of `dies` as soon as the move is in that part, or `later` in the last one, which is short. Whether that part was seen."""
    before = memory(here, id)
    s, said, _ = here.call("POST", f"/vms/{id}/migrate", {"node": print_of(there), "disks": "copy", "limit_mib": 50, "pause_ms": 10000})
    assert s == 202, (s, said)
    end, seen = time.time() + 170, None
    while time.time() < end:
        s, v, _ = here.call("GET", f"/vms/{id}")
        phase = ((v.get("migration") or {}) if s == 200 else {}).get("phase")
        if phase == part:
            seen = part
            break
        if s != 200 or here.call("GET", f"/tasks/{said['task']}")[1].get("state") != "running":
            break
        time.sleep(0.01)
    if seen:
        if part in ("disks", "memory"):
            time.sleep(1)
        else:
            time.sleep(later)
        dies.p.send_signal(signal.SIGABRT)
        dies.p.wait()
        time.sleep(2)
        dies.start()
    has = settled(nodes, id)
    after = memory(has, id)
    time.sleep(2)
    last = memory(has, id)
    if after["wrong"] or last["wrong"] or last["most"] <= after["most"] or after["most"] < before["most"]:
        raise SystemExit(f"it is not whole, or does not run: {before} {after} {last}")
    print(f"WHOLE {part}, ends the {'source' if dies is here else 'target'}: {f'seen, {later} s later' if seen else 'NOT SEEN, the move ended before'}; it {'moved' if has is there else 'stayed'}", flush=True)
    return seen is not None, has


def held(nodes, here, there, id, step, dies):
    """The same with the move stopped at that step. `dies` are those whose service ends."""
    before, holds = memory(here, id), here if step.startswith("source") else there
    stop, there_is = f"{holds.data}/stop-at", f"{holds.data}/stopped-at"
    if os.path.exists(there_is):
        os.remove(there_is)
    with open(stop + ".new", "w") as f:
        f.write(step)
    os.rename(stop + ".new", stop)
    s, said, _ = here.call("POST", f"/vms/{id}/migrate", {"node": print_of(there), "disks": "copy", "pause_ms": 10000})
    assert s == 202, (s, said)
    seen, state = False, "running"
    while not (seen := os.path.exists(there_is)) and state == "running":
        time.sleep(0.02)
        state = here.call("GET", f"/tasks/{said['task']}")[1].get("state")
    if seen:
        for o in dies:
            o.p.send_signal(signal.SIGABRT)
        for o in dies:
            o.p.wait()
    os.remove(stop)
    if seen:
        time.sleep(2)
        for o in dies:
            o.start()
    has = settled(nodes, id)
    after = memory(has, id)
    time.sleep(2)
    last = memory(has, id)
    if after["wrong"] or last["wrong"] or last["most"] <= after["most"] or after["most"] < before["most"]:
        raise SystemExit(f"it is not whole, or does not run: {before} {after} {last}")
    name = " and ".join("the source" if o is here else "the target" for o in dies)
    print(f"WHOLE at '{step}', ends {name}{'' if seen else ': NOT SEEN, nothing was ended'}: it {'moved' if has is there else 'stayed'}", flush=True)
    return seen, has


def stop_each(nodes, rounds):
    here, times = nodes[0], collections.Counter()
    for _ in range(rounds):
        for step in STEPS:
            for who in ("source", "target", "both"):
                there = next(o for o in nodes if o is not here)
                try:
                    seen, has = held(nodes, here, there, 100, step, {"source": [here], "target": [there], "both": [here, there]}[who])
                except SystemExit as e:
                    print(f"BAD at '{step}', ends {who}: {e}", flush=True)
                    print("\n".join(open(f"{ROOT}/oxhive.log", errors="replace").read().split("\n")[-60:]), flush=True)
                    return 1
                times[step, who, "NOT SEEN" if not seen else "moved" if has is there else "stayed"] += 1
                here = has
    for (step, who, how), n in sorted(times.items()):
        print(f"ENDED at '{step}', {who}: {n} {how}", flush=True)
    return int(any(times[step, who, "NOT SEEN"] for step in NEEDED for who in ("source", "target", "both")))


def main():
    nodes, rounds = two_nodes(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 1
    begin(nodes[0], 100, "web-100", ROOT)
    if "held" in sys.argv[3:]:
        return stop_each(nodes, rounds)
    here, times = nodes[0], collections.Counter()
    for n in range(rounds):
        # The last part has several steps, and who has the machine changes in the middle of it.
        later = (0, 0.02, 0.05, 0.1, 0.2, 0.4)[n % 6]
        for part in PARTS:
            for source in (True, False):
                there = next(o for o in nodes if o is not here)
                try:
                    seen, here = one(nodes, here, there, 100, part, here if source else there, later)
                    times[part, source] += seen
                except SystemExit as e:
                    print(f"BAD {part}, ends the {'source' if source else 'target'}: {e}", flush=True)
                    print("\n".join(open(f"{ROOT}/oxhive.log", errors="replace").read().split("\n")[-40:]), flush=True)
                    return 1
    print("ENDED at", {f"{p}, {'source' if s else 'target'}": times[p, s] for p in PARTS for s in (True, False)}, flush=True)
    return int(any(not times[p, s] for p in PARTS for s in (True, False)))


if __name__ == "__main__":
    sys.exit(main())
