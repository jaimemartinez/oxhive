#!/usr/bin/env python3
"""Whether all the memory of a machine that never rests arrives, each time that it is moved.

    CI=true python3 packaging/trial/whole-memory.py target/debug/oxhive-vm [TIMES]

It adds one to each page after another, so a page that arrived as it was before would stay behind the rest. Some moves fit in the pause that is
allowed at first, and in the others a longer one is accepted. It needs KVM and sudo.
"""
import sys, time, traceback
from failing import ROOT, check, end, failures, run, say
from restless import begin, memory, print_of, two_nodes

nodes = []
try:
    nodes = two_nodes(sys.argv[1])
    north, south = nodes
    for turn in range(int(sys.argv[2]) if len(sys.argv) > 2 else 8):
        id = 100 + turn
        begin(north, id, f"web-{id}", ROOT)
        before = memory(north, id)
        check(f"{id}: it works, and its memory is whole before", before["most"] > 100 and not before["wrong"], before)
        _, said, _ = north.call("POST", f"/vms/{id}/migrate", {"node": print_of(south), "limit_mib": 50, "never_slow": True, "disks": "copy"})
        task, accepted, until, shown = {"state": "running"}, None, time.time() + 150, None
        while task["state"] == "running" and time.time() < until:
            time.sleep(0.2)
            task = north.do("GET", f"/tasks/{said['task']}")
            status, v, _ = north.call("GET", f"/vms/{id}")
            now = (v.get("migration") or {}) if status == 200 else {}
            if time.time() > until - 60 and now != shown:
                # It takes too long: what it is doing, to know why.
                shown = now
                say(f"{id}:", now)
            would = now.get("would_ms")
            # As the page says it: whoever accepted one is asked again if it takes longer now.
            if would and would > (accepted or 0):
                accepted = min(10000, int(would * 1.3) + 100)
                north.call("POST", f"/vms/{id}/migrate/pause", {"pause_ms": accepted})
        say(f"{id}: {'accepted ' + str(accepted) + ' ms' if accepted else 'it fitted at once'}: {task.get('message')}")
        check(f"{id}: it moved", task["state"] == "ok", task)
        if task["state"] != "ok":
            break
        after = memory(south, id)
        check(f"{id}: its memory is whole after", not after["wrong"], after)
        time.sleep(1)
        later = memory(south, id)
        check(f"{id}: it goes on", later["most"] > after["most"] and later["wrong"] == after["wrong"], (after, later))
        if not turn:
            spoiled = memory(south, id, 5000)
            check("a page that is behind is seen", spoiled["wrong"] == 1 and spoiled["some"][0][0] == 5000, spoiled)
        south.do("POST", f"/vms/{id}/power/stop")
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for o in nodes:
    o.stop()
print("==== what the nodes said of each move\n" + run("grep", "-E", "^Machine 1", f"{ROOT}/oxhive.log"))
end()
