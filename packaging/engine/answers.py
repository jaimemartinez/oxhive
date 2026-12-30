#!/usr/bin/env python3
"""What a QEMU that is built answers about itself, for those who write ours without reading its source: answers.py BUILD FOLDER

For each qemu-system, FOLDER/NAME.json.xz has:
    schema      the commands, events and types of QMP            options    the options of the command line that take several values
    machines    with the properties that each version changes     types      each type of object, what it is made from, and its properties
    processors  the models, and what each one expands to (`kvm` apart, where there is KVM)
    boards      each machine started and stopped: its tree of devices, of objects, of memory, its PCI, or why it did not start
Texts that explain (help and descriptions) are left out: they are words of its authors, and not behaviour."""
import concurrent.futures, glob, json, lzma, os, re, select, subprocess, sys, time

LIMIT = 60


class Wrong(Exception):
    pass


class Asked:
    """One QEMU, stopped before its first instruction, with QMP by its standard input and output."""

    def __init__(self, program, *args):
        self.p = subprocess.Popen([program, "-S", "-display", "none", "-nodefaults", "-qmp", "stdio", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.rest = b""
        try:
            self.greeting = self.line()
            self("qmp_capabilities")
        except Wrong:
            self.end()
            raise

    def line(self):
        end = time.monotonic() + LIMIT
        while b"\n" not in self.rest:
            if not select.select([self.p.stdout], [], [], max(end - time.monotonic(), 0))[0]:
                raise Wrong("it did not answer in time")
            new = os.read(self.p.stdout.fileno(), 1 << 20)
            if not new:
                raise Wrong(self.p.stderr.read().decode(errors="replace").strip()[-400:] or f"it ended with {self.p.wait()}")
            self.rest += new
        line, self.rest = self.rest.split(b"\n", 1)
        return json.loads(line)

    def __call__(self, command, **arguments):
        try:
            self.p.stdin.write(json.dumps({"execute": command, "arguments": arguments}).encode() + b"\n")
            self.p.stdin.flush()
        except OSError:
            pass
        while True:
            answer = self.line()
            if "error" in answer:
                raise Wrong(answer["error"]["desc"])
            if "return" in answer:
                return bare(answer["return"])

    def monitor(self, line):
        return self("human-monitor-command", **{"command-line": line}).replace("\r", "")

    def end(self):
        self.p.kill()
        self.p.communicate()


def bare(x):
    if isinstance(x, dict):
        return {k: bare(v) for k, v in x.items() if not (k in ("help", "description") and isinstance(v, str))}
    return [bare(v) for v in x] if isinstance(x, list) else x


def tried(what, *args, **more):
    try:
        return what(*args, **more)
    except Wrong as e:
        return {"wrong": str(e)}


def processors(program, *args):
    try:
        q = Asked(program, *args)
    except Wrong as e:
        return {"wrong": str(e)}
    out = {"models": tried(q, "query-cpu-definitions")}
    if isinstance(out["models"], list):
        for kind in ("static", "full"):
            out[kind] = {}
            for m in out["models"]:
                out[kind][m["name"]] = got = tried(q, "query-cpu-model-expansion", type=kind, model={"name": m["name"]})
                if q.p.poll() is not None:
                    q = Asked(program, *args)
                if "wrong" in got and "not been found" in got["wrong"]:
                    break
    q.end()
    return out


def whole(program):
    q = Asked(program, "-machine", "none")
    out = {"greeting": q.greeting, "schema": q("query-qmp-schema"), "options": q("query-command-line-options"), "machines": q("query-machines", **{"compat-props": True}), "types": {}}
    for t in q("qom-list-types", abstract=True):
        name = t["name"]
        out["types"][name] = t | {"properties": tried(q, "qom-list-properties", typename=name)}
        if q.p.poll() is not None:
            out["types"][name]["ended"], q = True, Asked(program, "-machine", "none")
    for t in q("qom-list-types", implements="device"):
        out["types"][t["name"]]["device"] = tried(q, "device-list-properties", typename=t["name"])
        if q.p.poll() is not None:
            q = Asked(program, "-machine", "none")
    q.end()
    out["processors"] = processors(program, "-machine", "none", "-accel", "tcg")
    if os.path.exists("/dev/kvm") and program.endswith(("x86_64", "i386")):
        out["processors_kvm"] = processors(program, "-machine", "none", "-accel", "kvm")
    return out


def board(program, name):
    q = None
    try:
        q = Asked(program, "-machine", name, "-accel", "tcg")
        out = {k: tried(q.monitor, line) for k, line in {"devices": "info qtree", "objects": "info qom-tree", "memory": "info mtree", "flat": "info mtree -f", "interrupts": "info pic"}.items()}
        return out | {"pci": tried(q, "query-pci"), "processors": tried(q, "query-hotpluggable-cpus")}
    except Wrong as e:
        return {"wrong": str(e)}
    finally:
        if q:
            q.end()


def main():
    build, folder = sys.argv[1:3]
    os.makedirs(folder, exist_ok=True)
    programs = [p for p in sorted(glob.glob(f"{build}/qemu-system-*")) if re.fullmatch(r"qemu-system-\w+", os.path.basename(p)) and os.path.isfile(p) and os.access(p, os.X_OK)]
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for program, out in zip(programs, pool.map(whole, programs)):
            names = [m["name"] for m in out["machines"] if m["name"] != "none"]
            out["boards"] = dict(zip(names, pool.map(lambda n: board(program, n), names)))
            name = os.path.basename(program)[len("qemu-system-"):]
            with lzma.open(f"{folder}/{name}.json.xz", "wt", encoding="utf-8") as f:
                json.dump(out, f, sort_keys=True)
            bad = {n: b["wrong"].splitlines()[-1][:120] for n, b in out["boards"].items() if "wrong" in b}
            models = out["processors"].get("models")
            print(f"{name}: {len(out['schema'])} types of QMP, {len(out['types'])} types of object, {len(names)} machines, {len(models) if isinstance(models, list) else 0} models of processor; did not start: {bad}", flush=True)


if __name__ == "__main__":
    main()
