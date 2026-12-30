#!/usr/bin/env python3
"""A machine that never gets to the pause that was chosen for its move, and a person who accepts a longer one in the page.

    CI=true python3 packaging/trial/move-now.py target/debug/oxhive-vm [FOLDER FOR THE PICTURES]

Two nodes on this computer, and between them a machine that changes 48 MiB of its memory without rest, sent at 50 MiB each second: it would be
stopped for about a second, and 300 ms are allowed. The move is begun by the API, and the rest is read and pressed in Chrome. It needs KVM, Chrome
with chromedriver, and qemu-img.
"""
import json, os, sys, time, traceback
from browser import Browser
from failing import ROOT, check, end, failures, run, say
from restless import begin, memory, print_of, two_nodes

SHOTS = sys.argv[2] if len(sys.argv) > 2 else ROOT
PANEL = 'return [...document.querySelectorAll("section")].find((s) => s.querySelector("h2")?.innerText.trim() === "Migration")?.innerText ?? ""'
nodes = []
os.makedirs(SHOTS, exist_ok=True)


def shot(b, name):
    b.shot(f"{SHOTS}/{name}.png")


try:
    nodes = two_nodes(sys.argv[1])
    north, south = nodes
    # Most of the times it fits at once, all its memory with it: see whole-memory.py. Here one is needed that has to wait.
    for id in range(100, 112):
        begin(north, id, "web", SHOTS)
        status, said, _ = north.call("POST", f"/vms/{id}/migrate", {"node": print_of(south), "limit_mib": 50, "never_slow": True, "disks": "copy"})
        check("the move begins", status == 202, (status, said))
        task = lambda: north.do("GET", f"/tasks/{said['task']}")

        def waits():
            v = north.vm(id)
            return isinstance(v, dict) and (v.get("migration") or {}).get("would_ms")

        while task()["state"] == "running" and not waits():
            time.sleep(0.5)
        if task()["state"] == "running":
            break
        say(f"{id} did not have to wait: {task()['message']}")
        south.do("POST", f"/vms/{id}/power/stop")
        south.do("DELETE", f"/vms/{id}")
    else:
        raise SystemExit("none had to wait")
    with Browser(f"{ROOT}/chrome.log") as b:
        b.enter(f"http://127.0.0.1:{north.port}/", north.secret)
        b.go(f"http://127.0.0.1:{north.port}/#/vm/{id}")
        b.until("the page says for how long it would be stopped", lambda: "it would be stopped for about" in b.js(PANEL), 90)
        say("the page says:", " | ".join(b.js(PANEL).splitlines()))
        check("with what is allowed", "up to 300 ms are allowed" in b.js(PANEL), b.js(PANEL))
        # It goes on running, and the page goes on saying it.
        time.sleep(5)
        check("it waits, and it runs", task()["state"] == "running" and north.vm(id)["status"] == "running" and "Move now…" in b.js(PANEL), task())
        shot(b, "waits")
        b.press("Move now…", exact=True)
        b.reads("Move web now")
        # The page is drawn again each second behind it.
        time.sleep(3)
        proposed = int(b.js("return document.querySelector('dialog[open] [name=pause]').value"))
        say("the dialog says:", " | ".join(b.text().splitlines()), proposed)
        check("it proposes more than what is allowed, and what can be accepted", 300 < proposed <= 10000, proposed)
        shot(b, "accepts")
        began = time.time()
        b.press("Move now", exact=True)
        on = lambda: b.js("return document.activeElement?.innerText?.trim() ?? ''")
        b.until("the dialog is closed", lambda: not b.js("return Boolean(document.querySelector('dialog[open]'))"))
        check("the keyboard is not left on the button that cancels", on() != "Cancel", on())
        b.until("the move ends", lambda: task()["state"] != "running", 90)
        say(f"{time.time() - began:.1f} s after accepting it:", task()["message"])
        check("it moved", task()["state"] == "ok", task())
        check("it runs there, and only there", south.vm(id)["status"] == "running" and north.call("GET", f"/vms/{id}")[0] == 404, (south.vm(id), north.call("GET", f"/vms/{id}")[0]))
        arrived = memory(south, id)
        check("with all its memory", not arrived["wrong"], arrived)
        shot(b, "moved")
        record = json.dumps(north.do("GET", "/audit"))
        check("and it is written down who accepted it", "vm.migrate_pause" in record, record[:600])
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for o in nodes:
    for id in range(100, 112):
        o.call("POST", f"/vms/{id}/power/stop")
    o.stop()
if failures:
    print(f"==== oxhive.log\n{run('tail', '-n', '80', f'{ROOT}/oxhive.log')}")
end()
