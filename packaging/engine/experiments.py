#!/usr/bin/env python3
"""Runs the experiments of our pages (docs/engine-specs/experiments/*.json) with a program: the reference, to know what it answers, or ours, to compare.

    experiments.py PROGRAMS OUT PAGE.json...

PROGRAMS has qemu-system-ARCH, or qemu-system for all of them. OUT gets, for each step, what was answered and whether it is what the page expected. The experiments are ours: nothing of
the tests of QEMU is here. A case has name, arch, args (or args by name, for several programs), files, steps and limit; before (programs for
disks, run before it starts) and what a step may be are in the class Case."""
import collections, concurrent.futures, json, os, re, select, shutil, signal, socket, subprocess, sys, tempfile, threading, time

FREE = threading.Lock()
TAKEN = set()


def port():
    with FREE:
        while True:
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                n = s.getsockname()[1]
            # Room for those that count from 5700 or 5900, and never the same twice.
            if n not in TAKEN and n > 6000:
                TAKEN.add(n)
                return n


class Lines:
    """A conversation by lines, in a socket."""

    def __init__(self, path, end):
        self.s, self.kept = socket.socket(socket.AF_UNIX), b""
        while True:
            try:
                self.s.connect(path)
                break
            except OSError:
                if time.monotonic() > end:
                    raise TimeoutError("the program did not open its conversation")
                time.sleep(0.02)

    def line(self, end):
        while b"\n" not in self.kept:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.s], [], [], left)[0]:
                raise TimeoutError("no answer")
            got = self.s.recv(65536)
            if not got:
                raise EOFError("the program closed the conversation")
            self.kept += got
        one, self.kept = self.kept.split(b"\n", 1)
        return one.decode("utf8", "replace")


class Program:
    def __init__(self, case, name, args):
        self.end, self.name, self.events = case.end, name, collections.deque()
        self.monitor, self.test = f"{case.own}/{name}.qmp", f"{case.own}/{name}.qtest"
        own = [] if case.told.get("plain") else ["-nodefaults", "-display", "none", "-accel", "qtest"]
        own += ["-chardev", f"socket,id=own-qmp,path={self.monitor},server=on,wait=off", "-mon", "chardev=own-qmp,mode=control"]
        own += ["-qtest", f"unix:{self.test},server=on,wait=off", "-qtest-log", "none"]
        self.errors = open(f"{case.own}/{name}.err", "w+b")
        self.p = subprocess.Popen([case.program, *own, *args], cwd=case.folder, stdin=subprocess.DEVNULL, stdout=self.errors, stderr=self.errors, start_new_session=True)
        self.qmp = self.qtest = None
        self.waits = any(isinstance(s.get("wait"), dict) for s in case.told["steps"])

    def said(self):
        self.errors.seek(0)
        return self.errors.read().decode("utf8", "replace")[-4000:]

    def open(self, path):
        # One that has ended will not open anything.
        while not os.path.exists(path) and self.p.poll() is None and time.monotonic() < self.end:
            time.sleep(0.02)
        if self.p.poll() is not None:
            raise EOFError("the program has ended")
        return Lines(path, self.end)

    def order(self, order):
        if not self.qmp:
            self.qmp = self.open(self.monitor)
            self.qmp.line(self.end)
            self.order({"execute": "qmp_capabilities"})
        self.qmp.s.sendall(json.dumps(order).encode() + b"\r\n")
        while True:
            answer = json.loads(self.qmp.line(self.end))
            if "event" not in answer:
                return answer
            self.events.append(answer)

    def event(self, name):
        self.order({"execute": "query-name"})
        while True:
            for e in self.events:
                if e["event"] == name:
                    self.events.remove(e)
                    return e
            self.events.append(json.loads(self.qmp.line(self.end)))

    def ask(self, line):
        # An event is told only to who is already listening: if the case waits for one, the conversation begins before what causes it.
        if self.waits and not self.qmp:
            self.order({"execute": "query-name"})
        self.qtest = self.qtest or self.open(self.test)
        self.qtest.s.sendall(line.encode() + b"\n")
        while True:
            answer = self.qtest.line(self.end)
            if not answer.startswith("IRQ "):
                return answer

    def close(self):
        if self.p.poll() is None:
            try:
                os.killpg(self.p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.p.wait()
        self.errors.close()


class Case:
    def __init__(self, programs, told):
        self.told, self.ports, self.links, self.running = told, {}, {}, {}
        self.programs, self.stay = os.path.abspath(programs), []
        self.program = next((f"{programs}/{n}" for n in (f"qemu-system-{told['arch']}", "qemu-system") if os.path.exists(f"{programs}/{n}")), None)

    def door(self, m):
        if m[1] not in self.ports:
            self.ports[m[1]] = port()
        return str(self.ports[m[1]])

    def put(self, v):
        """The same with a free port where it says {port:a}, and the folder of the case where it says {folder}."""
        if isinstance(v, str):
            return re.sub(r"\{port:(\w+)\}", self.door, v).replace("{folder}", self.folder)
        if isinstance(v, list):
            return [self.put(x) for x in v]
        return {k: self.put(x) for k, x in v.items()} if isinstance(v, dict) else v

    def step(self, s):
        at = self.running.get(s.get("at")) or next(iter(self.running.values()), None)
        if "start" in s:
            return self.start(s["start"])
        if "qmp" in s:
            return at.order(s["qmp"])
        if "hmp" in s:
            a = at.order({"execute": "human-monitor-command", "arguments": {"command-line": s["hmp"]}})
            return a.get("return", a)
        if "qtest" in s:
            got = at.ask(s["qtest"])
            if "save" in s:
                with open(self.inside(s["save"]), "ab" if s.get("more") else "wb") as f:
                    f.write(bytes.fromhex(got.split("0x", 1)[1]))
            return got
        if "run" in s:
            return self.tool(s["run"])
        if "wait" in s:
            return at.event(s["wait"]["event"]) if isinstance(s["wait"], dict) else time.sleep(min(float(s["wait"]), 10))
        if "tcp" in s:
            return self.tcp(s["tcp"])
        if "close" in s:
            return self.links.pop(s["close"]).close()
        if "file" in s:
            path = self.inside(s["file"]["path"])
            with open(path, "rb") as f:
                return {"size": os.path.getsize(path), "read": f.read(int(s["file"].get("read", 0))).hex()}
        if "ends" in s:
            try:
                code = at.p.wait(max(0.1, self.end - time.monotonic()))
            except subprocess.TimeoutExpired:
                raise TimeoutError("it did not end") from None
            return {"code": code, "said": at.said()}
        raise ValueError("a step that is not known")

    def tool(self, t):
        """One of the programs for disks, or that which reads tables of ACPI, in the folder of the case. With "stay" it goes on until the case ends."""
        if t["program"] not in ("qemu-img", "qemu-io", "qemu-nbd", "iasl"):
            raise ValueError("a program that is not one of those")
        ours = f"{self.programs}/{t['program']}"
        command = [ours if t["program"] != "iasl" else "iasl", *map(str, t.get("args", []))]
        if t.get("stay"):
            self.stay.append(subprocess.Popen(command, cwd=self.folder, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True))
            return {"code": None, "said": ""}
        r = subprocess.run(command, cwd=self.folder, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=max(0.1, self.end - time.monotonic()))
        return {"code": r.returncode, "said": r.stdout.decode("utf8", "replace")[-20000:]}

    def inside(self, path):
        whole = os.path.realpath(f"{self.folder}/{path}")
        if not whole.startswith(self.folder + "/"):
            raise ValueError("a path out of the folder")
        return whole

    def tcp(self, t):
        name = t.get("name", "")
        while name not in self.links:
            s = socket.socket(socket.AF_UNIX if "path" in t else socket.AF_INET)
            try:
                s.connect(self.inside(t["path"]) if "path" in t else (t.get("host", "127.0.0.1"), int(t["port"])))
                self.links[name] = s
            except (ConnectionRefusedError, FileNotFoundError):
                s.close()
                if time.monotonic() > self.end - 10 or all(p.p.poll() is not None for p in self.running.values()):
                    raise TimeoutError("nobody listens there") from None
                time.sleep(0.05)
        s = self.links[name]
        try:
            if t.get("send_hex"):
                s.sendall(bytes.fromhex(t["send_hex"]))
            got, want = b"", int(t.get("read", 0))
            end = min(self.end, time.monotonic() + (10 if want else 2))
            while (not want or len(got) < want) and select.select([s], [], [], max(0, end - time.monotonic()))[0]:
                more = s.recv(want - len(got) if want else 65536)
                if not more:
                    break
                got += more
        except ConnectionError as e:
            return type(e).__name__
        if not name:
            self.links.pop(name).close()
        return got.hex()

    def start(self, name):
        args = self.told["args"]
        self.running[name] = Program(self, name, self.put(args[name] if isinstance(args, dict) else args))

    def run(self):
        out = {"name": self.told["name"], "steps": []}
        if not self.program:
            return {**out, "not run": "there is no program for that architecture"}
        self.own = tempfile.mkdtemp(prefix="x")
        self.folder = os.path.realpath(f"{self.own}/f")
        os.mkdir(self.folder)
        self.end = time.monotonic() + float(self.told.get("limit", 20))
        try:
            for name, f in self.told.get("files", {}).items():
                with open(self.inside(name), "wb") as h:
                    h.write(bytes.fromhex(f["hex"]) if "hex" in f else f.get("text", "").encode())
                    if "size" in f:
                        h.truncate(int(f["size"]))
            args = self.told["args"]
            # What has to be there before the program starts, such as an image.
            for s in self.put(self.told.get("before", [])):
                got = self.tool(s)
                if got["code"]:
                    raise ValueError(f"{s['program']} ended with {got['code']}: {got['said']}")
            self.start(next(iter(args)) if isinstance(args, dict) and args else "one")
            for s in self.put(self.told["steps"]):
                try:
                    got = self.step(s)
                    out["steps"].append({"got": got, "as": expected(s, got)})
                except Exception as e:
                    running = self.running.values()
                    out["steps"].append({"stopped": f"{type(e).__name__}: {e}", "said": [p.said() for p in running], "ended": [p.p.poll() for p in running], "as": False})
                    break
        except Exception as e:
            out["steps"].append({"stopped": f"{type(e).__name__}: {e}", "as": False})
        finally:
            for p in self.running.values():
                p.close()
            for p in self.stay:
                if p.poll() is None:
                    os.killpg(p.pid, signal.SIGKILL)
                p.wait()
            for l in self.links.values():
                l.close()
            shutil.rmtree(self.own, ignore_errors=True)
        out["as"] = len(out["steps"]) == len(self.told["steps"]) and all(s["as"] is not False for s in out["steps"])
        return out


def has(got, part):
    if isinstance(part, dict):
        return isinstance(got, dict) and all(k in got and has(got[k], v) for k, v in part.items())
    if isinstance(part, list):
        return isinstance(got, list) and all(any(has(g, p) for g in got) for p in part)
    return got == part


def expected(step, got):
    """Whether it is what the page says. None: it only wanted to know."""
    e = step.get("expect", "record")
    if e == "record":
        return None
    text = got if isinstance(got, str) else json.dumps(got)
    if "tcp" in step and re.fullmatch("([0-9a-f]{2})*", text):
        text = bytes.fromhex(text).decode("latin-1")
    if "ends" in step or "run" in step:
        text = got["said"]
    inner = got.get("return") if isinstance(got, dict) else None
    if "is" in e and got != e["is"] and (inner is None or inner != e["is"]):
        return False
    if "has" in e and not has(got, e["has"]) and not has(inner, e["has"]):
        return False
    return "like" not in e or bool(re.search(e["like"], text))


def main():
    programs, out, pages = sys.argv[1], sys.argv[2], sys.argv[3:]
    whole = {}
    for page in pages:
        with open(page, encoding="utf8") as f:
            told = json.load(f)
        cases = [Case(programs, c) for c in told["cases"]]
        # Those that take a door with a fixed number go by themselves.
        alone = [c for c in cases if re.search(r":0\b|5700|5900", json.dumps([c.told["args"], c.told["steps"]]))]
        rest = [c for c in cases if c not in alone]
        with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
            done = dict(zip((c.told["name"] for c in rest), pool.map(Case.run, rest)))
        done.update((c.told["name"], c.run()) for c in alone)
        whole[told["page"]] = [done[c.told["name"]] for c in cases]
        print(f"experiments of {told['page']}: {sum(r.get('as', False) for r in whole[told['page']])} of {len(cases)} as the page says")
    with open(out, "w", encoding="utf8") as f:
        json.dump(whole, f, indent=1, sort_keys=True)


if __name__ == "__main__":
    main()
