#!/usr/bin/env python3
"""Talks with a machine by its QMP, in the computer where it is: for nodes.py.

    ask.py SOCKET '[["query-status", {}], ...]'     what it answers to each one
    ask.py SOCKET go URI                            has it move there, stops before it is let go of and says so, and goes on with the next line that is said to it"""
import json, socket, sys, time

s = socket.socket(socket.AF_UNIX)
s.settimeout(20)
s.connect(sys.argv[1])
f = s.makefile("rw")
f.readline()


def ask(order, with_={}):
    f.write(json.dumps({"execute": order, "arguments": with_}) + "\n")
    f.flush()
    while l := f.readline():
        l = json.loads(l)
        if "error" in l:
            return {"error": l["error"]["desc"]}
        if "return" in l:
            return l["return"]
    return {"error": "it closed"}


ask("qmp_capabilities")
if sys.argv[2] != "go":
    print(json.dumps([ask(*one) for one in json.loads(sys.argv[2])]))
    sys.exit()
on = lambda c, state=True: {"capability": c, "state": state}
for order, with_ in (("migrate-set-capabilities", {"capabilities": [on("pause-before-switchover")]}), ("migrate-set-parameters", {"max-bandwidth": 1 << 30, "downtime-limit": 300}), ("migrate", {"uri": sys.argv[3]})):
    if "error" in (got := ask(order, with_)):
        sys.exit(f"{order}: {got}")
while (m := ask("query-migrate")).get("status") != "pre-switchover":
    if m.get("status") in ("failed", "cancelled", "completed") or "error" in m:
        sys.exit(f"the move: {m}")
    time.sleep(0.01)
print("ready", flush=True)
sys.stdin.readline()
print("went", json.dumps(ask("migrate-continue", {"state": "pre-switchover"})), flush=True)
