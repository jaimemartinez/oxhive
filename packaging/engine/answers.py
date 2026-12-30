#!/usr/bin/env python3
"""What a QEMU that is built answers about itself, for those who write ours without reading its source: answers.py BUILD FOLDER

For each qemu-system, FOLDER/NAME.json.xz has:
    schema      the commands, events and types of QMP            options    the options of the command line that take several values
    machines    with the properties that each version changes     types      each type of object, what it is made from, and its properties
    processors  the models, and what each one expands to (`kvm` apart, where there is KVM)
    talk        what comes out of the channel of QMP for what goes in, good and bad (only x86_64)
    cpuid       what a guest sees of each model of processor, and of some of them with other numbers of cores (only x86_64, translated and with KVM)
    boards      each machine started and stopped: its tree of devices, of objects, of memory, its PCI, or why it did not start
Texts that explain (help and descriptions) are left out: they are words of its authors, and not behaviour."""
import concurrent.futures, glob, json, lzma, os, re, select, struct, subprocess, sys, tempfile, time

LIMIT = 60
# Each one goes to a new channel, before and after agreeing the capabilities, and `query-name` with an id after it.
TALK = [
    b"{]\n", b"{\xff", b"{\x01", b"{'bad \xff", b"{'execute': 'x', 'id':'\n", b"%%p", b"\xff\xff\n", b"null\n", b"{}", b"[]", b"5\n", b'"x"', b"{ 'execute': true }", b"{ 'execute': 'no-such' }",
    b"{ 'execute': 'no-such', 'id': [1, {'a': null}] }", b"{ 'execute': 'no-such', 'arguments': [] }", b"{ 'execute': 'no-such', 'extra': true }", b"{ 'execute': 'stop', 'exec-oob': 'stop' }", b"{ 'exec-oob': 'stop', 'execute': 'stop' }",
    b"{ 'exec-oob': 'stop' }", b"{ 'exec-oob': 'migrate-pause' }", b"{'a' 1}", b"{'a': 1 'b': 2}", b"[1 2]", b"{1: 2}", b"{'a': }", b"{'a': 1, 'a': 2}", b"[tru]", b"['\\q']", b"['\\ud800']", b"['\\ufdd0']", b"['\xc3(']", b"[01]", b"[1.]", b"[-]",
    b"[" * 1024 + b"]" * 1024, b"[" * 1025, b"{ 'execute': 'query-name', 'id': '\\u0000\\u00e9\\ud83d\\ude00\\'\x7f/' }",
    b"{ 'execute': 'query-name', 'id': [9223372036854775807, 18446744073709551615, 18446744073709551616, -9223372036854775808, -9223372036854775809, -0, 1.5, 1e3, 0.1, 1E400] }",
    *(b"{ 'execute': '%s', 'arguments': %s }" % (c, a) for c, a in (
        (b"query-name", b"{ 'x': 1 }"), (b"cont", b"{ 'x': 1 }"), (b"human-monitor-command", b"{}"), (b"human-monitor-command", b"{ 'command-line': 5 }"), (b"human-monitor-command", b"{ 'command-line': 'x', 'cpu-index': 1.5 }"),
        (b"human-monitor-command", b"{ 'command-line': 'x', 'cpu-index': '1' }"), (b"human-monitor-command", b"{ 'command-line': 'x', 'cpu-index': 99999999999999999999 }"), (b"set-action", b"{ 'reboot': 'x' }"), (b"set-action", b"{ 'reboot': 1 }"),
        (b"query-cpu-model-expansion", b"{ 'type': 'full', 'model': 1 }"), (b"query-cpu-model-expansion", b"{ 'type': 'full', 'model': {} }"), (b"query-cpu-model-expansion", b"{ 'type': 'full', 'model': { 'name': 'x', 'y': 1 } }"),
        (b"send-key", b"{ 'keys': 1 }"), (b"send-key", b"{ 'keys': [ 1 ] }"), (b"send-key", b"{ 'keys': [ { 'type': 'number', 'data': 'x' } ] }"), (b"send-key", b"{ 'keys': [ { 'data': 1 } ] }"), (b"stop", b"{ 'a': { 'b': 1 } }"),
        (b"object-add", b"{}"), (b"object-add", b"{ 'qom-type': 'x', 'id': 'a' }"), (b"object-add", b"{ 'qom-type': 'memory-backend-ram', 'id': 'a' }"), (b"object-add", b"{ 'qom-type': 'memory-backend-ram', 'id': '1', 'size': 1048576 }"),
        (b"object-add", b"{ 'qom-type': 'memory-backend-ram', 'id': 'a', 'size': '1M' }"), (b"object-add", b"{ 'qom-type': 'memory-backend-ram', 'id': 'a', 'size': -1 }"), (b"object-add", b"{ 'qom-type': 'memory-backend-ram', 'id': 'a', 'size': 1048576, 'sized': 1 }"),
        (b"object-del", b"{ 'id': 'a' }"), (b"qom-get", b"{ 'path': '/machine', 'property': 'x' }"), (b"qom-get", b"{ 'path': '/no', 'property': 'x' }"), (b"qom-set", b"{ 'path': '/machine', 'property': 'rtc-time' }"),
        (b"qom-set", b"{ 'path': '/machine', 'property': 'type', 'value': 'x' }"), (b"qom-list-properties", b"{ 'typename': 'x' }"), (b"device-list-properties", b"{ 'typename': 'device' }"), (b"device-list-properties", b"{ 'typename': 'x' }"),
        (b"device_add", b"{}"), (b"device_add", b"{ 'driver': 'x' }"), (b"device_add", b"{ 'driver': 'device' }"), (b"device_add", b"{ 'driver': 'virtio-blk-pci' }"), (b"device_del", b"{ 'id': 'x' }"))),
]


class Wrong(Exception):
    pass


class Asked:
    """One QEMU, stopped before its first instruction, with QMP by its standard input and output."""

    def __init__(self, program, *args, agree=True):
        # What it says of errors goes to a file: in a pipe that nobody reads, it stops when 64 KiB are in it, and says no more.
        self.errors = tempfile.TemporaryFile()
        self.p = subprocess.Popen([program, "-S", "-display", "none", "-nodefaults", "-qmp", "stdio", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.errors)
        self.rest, self.heard = b"", []
        try:
            self.greeting = self.line()
            if agree:
                self("qmp_capabilities")
        except Wrong:
            self.end()
            raise

    def line(self, limit=LIMIT):
        end = time.monotonic() + limit
        while b"\n" not in self.rest:
            if not select.select([self.p.stdout], [], [], max(end - time.monotonic(), 0))[0]:
                self.p.kill()
                self.p.wait()
                raise Wrong("it did not answer in time")
            new = os.read(self.p.stdout.fileno(), 1 << 20)
            if not new:
                code = self.p.wait()
                self.errors.seek(0)
                said = self.errors.read().decode(errors="replace").strip()
                # A check of its own that fails says where in its source it is: that is not for who writes ours.
                raise Wrong("it ended by a check of its own" if re.search(r"\.[ch](\.inc)?:\d+", said) else said[-400:] or f"it ended with {code}")
            self.rest += new
        line, self.rest = self.rest.split(b"\n", 1)
        self.heard.append(line.decode("latin-1"))
        try:
            return json.loads(line)
        except ValueError:
            # Some types write for people in the same channel when they are made. It is kept in what was heard, and passed over.
            return {}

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
        try:
            self.p.communicate()
        except OSError:
            pass  # It had ended with something still to read.
        self.errors.close()


def bare(x):
    if isinstance(x, dict):
        return {k: bare(v) for k, v in x.items() if not (k in ("help", "description") and isinstance(v, str))}
    return [bare(v) for v in x] if isinstance(x, list) else x


def tried(what, *args, **more):
    try:
        return what(*args, **more)
    except Wrong as e:
        return {"wrong": str(e)}


def talk(program):
    """What comes out, byte by byte, until the answer to the good order that follows each bad one."""
    out = []
    for agreed in (False, True):
        for say in TALK:
            q = Asked(program, "-machine", "none", agree=agreed)
            first = len(q.heard)
            try:
                q.p.stdin.write(say + b"\n" + b'{"execute": "query-name", "id": "after"}\n')
                q.p.stdin.flush()
                # What was left open swallows the good order, and then nothing comes.
                while q.line(5).get("id") != "after":
                    pass
            except (Wrong, OSError) as e:
                out.append({"agreed": agreed, "in": say.decode("latin-1"), "out": q.heard[first:], "ended": str(e)})
            else:
                out.append({"agreed": agreed, "in": say.decode("latin-1"), "out": q.heard[first:]})
            q.end()
    return out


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


# With one core each model; with these, only some.
PLACES = ["8,sockets=2,cores=2,threads=2", "12,sockets=1,cores=6,threads=2", "16,sockets=1,dies=2,cores=4,threads=2", "8,sockets=1,modules=2,cores=2,threads=2", "255", "3,sockets=1,cores=3,maxcpus=3"]
SOME = ["qemu64", "max", "Skylake-Server", "SapphireRapids", "SierraForest", "EPYC", "EPYC-Genoa", "Opteron_G5", "Penryn"]

# What Windows gets from Oxhive (WINDOWS_HELPS, crates/oxhive-vm/src/qemu.rs), and each help of Hyper-V by itself with those that it leans on.
WINDOWS = "hv-relaxed,hv-vapic,hv-spinlocks=8191,hv-time,hv-vpindex,hv-runtime,hv-synic,hv-stimer,hv-frequencies,hv-reset,hv-tlbflush,hv-ipi"
HELPS = ["hv-relaxed", "hv-vapic", "hv-spinlocks=8191", "hv-time", "hv-crash", "hv-reset", "hv-vpindex", "hv-runtime", "hv-vpindex,hv-synic", "hv-vpindex,hv-synic,hv-time,hv-stimer", "hv-frequencies", "hv-reenlightenment",
         "hv-vpindex,hv-tlbflush", "hv-vapic,hv-evmcs", "hv-vpindex,hv-ipi", "hv-vpindex,hv-synic,hv-time,hv-stimer,hv-stimer-direct", "hv-avic", "hv-emsr-bitmap", "hv-xmm-input", "hv-vpindex,hv-tlbflush,hv-tlbflush-ext",
         "hv-vapic,hv-tlbflush-direct", "hv-passthrough", "hv-stimer", "hv-synic", "hv-relaxed,hv-vendor-id=Oxhive"]


def cpuid(at, program, how, model, places="1", machine="pc-i440fx-10.0"):
    """The leaves that are not all zeros, and which features of the model could not be given on this computer."""
    # In q35 that sector of the disk does not get to its end; why was not looked for.
    out, args = {}, ["-machine", machine, "-accel", how, "-cpu", model, "-smp", places, "-m", "64"]
    with tempfile.NamedTemporaryFile(dir=at) as f:
        try:
            r = subprocess.run([program, *args, "-display", "none", "-nodefaults", "-debugcon", f"file:{f.name}", "-global", "isa-debugcon.iobase=0xe9", "-device", "isa-debug-exit,iobase=0xf4", "-drive", f"format=raw,snapshot=on,if=none,id=d,file={at}/cpuid.bin", "-device", "ide-hd,drive=d,bus=ide.0"],
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=15)
        except subprocess.TimeoutExpired:
            return {"wrong": "it did not end"}
        data = f.read()
    if len(data) % 24 or not data:
        return {"wrong": r.stderr.decode(errors="replace").strip()[-400:] or f"{len(data)} bytes"}
    out["leaves"] = [f"{l:08x}.{s:x} {a:08x} {b:08x} {c:08x} {d:08x}" for l, s, a, b, c, d in struct.iter_unpack("<6I", data) if a or b or c or d]
    if places == "1":
        try:
            q = Asked(program, *args)
            path = q("query-cpus-fast")[0]["qom-path"]
            out |= {k: tried(q, "qom-get", path=path, property=k) for k in ("feature-words", "filtered-features")}
            q.end()
        except Wrong as e:
            out["wrong"] = str(e)
    return out


def every_cpuid(program, names, pool):
    out = {}
    with tempfile.TemporaryDirectory() as at:
        subprocess.run(["gcc", "-m32", "-nostdlib", "-static", "-Wl,-Ttext=0x7c00,--oformat=binary,--build-id=none", "-o", f"{at}/cpuid.bin", os.path.join(os.path.dirname(os.path.abspath(__file__)), "cpuid.S")], check=True)
        assert os.path.getsize(f"{at}/cpuid.bin") == 512
        for how in ["tcg"] + ["kvm"] * os.path.exists("/dev/kvm"):
            jobs = [(how, n) for n in names] + [(how, n, p) for n in SOME for p in PLACES] + [(how, n, "1", "pc-i440fx-2.12") for n in SOME]
            if how == "kvm":
                jobs += [(how, f"{n},{WINDOWS}") for n in ("qemu64", "Skylake-Server", "EPYC")] + [(how, f"max,{h}") for h in HELPS]
            out[how] = {}
            for n, (j, got) in enumerate(zip(jobs, pool.map(lambda j: cpuid(at, program, *j), jobs)), 1):
                out[how][" ".join(j[1:])] = got
                if n % 20 == 0:
                    print(f"CPUID with {how}: {n} of {len(jobs)}", flush=True)
    return out


def whole(program):
    print(f"{program}: begins", flush=True)
    q = Asked(program, "-machine", "none")
    out = {"greeting": q.greeting, "schema": q("query-qmp-schema"), "options": q("query-command-line-options"), "machines": q("query-machines", **{"compat-props": True}), "types": {}}
    began = time.monotonic()
    for n, t in enumerate(q("qom-list-types", abstract=True), 1):
        if n % 200 == 0:
            print(f"{program}: {n} types in {time.monotonic() - began:.0f} s", flush=True)
        name = t["name"]
        out["types"][name] = t | {"properties": tried(q, "qom-list-properties", typename=name)}
        if q.p.poll() is not None:
            print(f"{program}: it ended with {name}", flush=True)
            q.end()
            out["types"][name]["ended"], q = True, Asked(program, "-machine", "none")
    for t in q("qom-list-types", implements="device"):
        out["types"][t["name"]]["device"] = tried(q, "device-list-properties", typename=t["name"])
        if q.p.poll() is not None:
            q = Asked(program, "-machine", "none")
    q.end()
    print(f"{program}: types and machines", flush=True)
    out["processors"] = processors(program, "-machine", "none", "-accel", "tcg")
    if program.endswith("x86_64"):
        print(f"{program}: processors", flush=True)
        out["talk"] = talk(program)
        print(f"{program}: how it talks", flush=True)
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
            if name == "x86_64" and not os.environ.get("NO_CPUID"):
                # In a file of its own, for it takes much longer: what is above is already kept.
                found = every_cpuid(program, [m["name"] for m in out["processors"]["models"] if m["name"] != "host"], pool)
                print("CPUID:", {how: (len(v), "without an answer:", {k: g["wrong"][-90:] for k, g in v.items() if "leaves" not in g}) for how, v in found.items()}, flush=True)
                with lzma.open(f"{folder}/{name}-cpuid.json.xz", "wt", encoding="utf-8") as f:
                    json.dump(found, f, sort_keys=True)
                empty = [how for how, v in found.items() if v and not any("leaves" in g for g in v.values())]
                if empty:
                    sys.exit(f"no processor gave its leaves with {', '.join(empty)}: the question is wrong, or the program is")


if __name__ == "__main__":
    main()
