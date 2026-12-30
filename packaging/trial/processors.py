#!/usr/bin/env python3
"""What the processor of this computer lets each machine have, as QEMU says it: python3 processors.py offered"""

import base64
import json
import lzma
import subprocess
import sys


class Qemu:
    """One without a machine, only to be asked."""

    def __init__(self, *args):
        self.p = subprocess.Popen(["qemu-system-x86_64", "-S", "-display", "none", "-nodefaults", "-qmp", "stdio", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.p.stdout.readline()
        self.ask("qmp_capabilities")

    def ask(self, what, **args):
        self.p.stdin.write(json.dumps({"execute": what, "arguments": args}) + "\n")
        self.p.stdin.flush()
        while line := self.p.stdout.readline():
            r = json.loads(line)
            if "return" in r or "error" in r:
                return r.get("return", r)
        raise SystemExit("QEMU ended")


def offered():
    q = Qemu("-machine", "none", "-accel", "kvm")
    v = q.ask("query-version")["qemu"]
    all_of = lambda **m: q.ask("query-cpu-model-expansion", type="full", model=m).get("model", {}).get("props", {})
    most = all_of(name="max")
    on = sorted(k for k, x in most.items() if x is True)
    models = {}
    for d in q.ask("query-cpu-definitions"):
        if "alias-of" in d or d["name"] in ("max", "host", "base"):
            continue
        models[d["name"]] = d.get("unavailable-features", [])
    print("QEMU", v["major"], v["minor"], v["micro"])
    print("MAX", " ".join(on))
    print("OTHERS", json.dumps({k: x for k, x in most.items() if not isinstance(x, bool)}))
    for n, lacks in sorted(models.items()):
        print("MODEL", n, "|", " ".join(lacks))
    whole = {"max": most, "models": models, "expanded": {n: [k for k, x in all_of(name=n).items() if x is True] for n in models if n.endswith("-v1") or "-v" in n}}
    text = base64.b64encode(lzma.compress(json.dumps(whole).encode())).decode()
    for i in range(0, len(text), 4000):
        print("PIECE", text[i:i + 4000])


if __name__ == "__main__":
    {"offered": offered}[sys.argv[1]]()
