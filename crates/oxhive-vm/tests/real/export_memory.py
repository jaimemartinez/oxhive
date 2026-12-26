#!/usr/bin/env python3
"""How much memory exporting takes: it must not grow with the disk, with its data nor with its holes.

    python3 crates/oxhive-vm/tests/real/export_memory.py target/debug/oxhive-vm [SMALL_MIB BIG_MIB HOLED_GIB]

By default 1024, 8192 and 16. It takes that room in the temporary folder, with data that does not
compress, and nothing of it goes through memory. At the end, what the server took has to have come back too. It neither starts machines nor needs KVM. If the server
ever takes more than CEILING, it is stopped: whoever runs this may have machines beside it.
"""
import http.client, json, os, re, secrets, shutil, signal, socket, subprocess, sys, tempfile, threading, time

BIN = os.path.abspath(sys.argv[1])
SMALL, BIG, HOLED = map(int, sys.argv[2:5] or [1024, 8192, 16])
ROOT, MIB = tempfile.mkdtemp(prefix="oxhive-exportmem-"), 1 << 20
CEILING, MOST, MORE, EACH, LEFT = 800 * MIB, 64 * MIB, 24 * MIB, 48 * MIB, 16 * MIB
DATA, BEGAN, failures, cookie = f"{ROOT}/data", time.time(), [], ""


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=600)
    c.request(method, f"/api{path}", None if body is None else json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    return c.getresponse()


def call(method, path, body=None):
    r = ask(method, path, body)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise SystemExit(f"{method} {path}: {r.status} {t}")
    return json.loads(t) if t else None


def until(what, f, secs=120):
    end = time.time() + secs
    while time.time() < end:
        try:
            if r := f():
                return r
        except OSError:
            pass
        time.sleep(0.2)
    raise SystemExit(f"never: {what}")


def end_of(task):
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 600)
    if t["state"] != "ok":
        raise SystemExit(f"task {task}: {t.get('message')}")
    return t.get("message") or ""


def machine(id):
    return next(v for v in call("GET", "/vms") if v["id"] == id)


def own(pid):
    """What only that process has: its program and libraries are shared, and can be thrown away."""
    try:
        return int(re.search(r"RssAnon:\s+(\d+) kB", open(f"/proc/{pid}/status").read())[1]) << 10
    except (OSError, TypeError):
        return 0


def below(pid):
    try:
        now = [int(p) for t in os.listdir(f"/proc/{pid}/task") for p in open(f"/proc/{pid}/task/{t}/children").read().split()]
    except OSError:
        return []
    return now + [x for p in now for x in below(p)]


class Watch(threading.Thread):
    def __init__(self, server):
        super().__init__(daemon=True)
        self.server, self.on, self.peak, self.tools, self.over = server, True, 0, 0, False
        self.start()

    def run(self):
        while self.on:
            self.peak = max(self.peak, own(self.server.pid))
            self.tools = max(self.tools, sum(map(own, below(self.server.pid))))
            if self.peak > CEILING:
                self.over = True
                self.server.kill()
                return
            time.sleep(0.01)


def export(id, slow=False, **what):
    """All of it, and none of it is kept."""
    task = call("POST", f"/vms/{id}/export", what)["task"]
    until("the export is ready", lambda: (machine(id)["export"] or {}).get("stage") == "ready" or call("GET", f"/tasks/{task}")["state"] != "running", 3000)
    r, got = ask("GET", f"/vms/{id}/export/file"), 0
    if r.status != 200:
        raise SystemExit(f"{r.status} {r.read()}")
    while piece := r.read(MIB):
        got += len(piece)
        if slow and got < 32 * MIB:
            time.sleep(0.2)
    assert got == int(r.getheader("content-length")), got
    end_of(task)
    return got


def measured(server, name, *works):
    before, w, errors = own(server.pid), Watch(server), []

    def work(f):
        try:
            sent.append(f())
        except BaseException as e:
            errors.append(repr(e))
    sent, began = [], time.time()
    all = [threading.Thread(target=work, args=(f,)) for f in works]
    [t.start() for t in all]
    [t.join() for t in all]
    w.on = False
    w.join()
    if w.over:
        raise SystemExit(f"{name}: the server took more than {CEILING // MIB} MiB and was stopped")
    if errors:
        raise SystemExit(f"{name}: {errors}")
    say(f"{name:34} sent {sum(sent) / MIB:8.0f} MiB in {time.time() - began:6.1f} s; server {before / MIB:5.1f} -> {w.peak / MIB:6.1f} MiB, its tools {w.tools / MIB:6.1f} MiB")
    return w.peak


def check(what, good):
    say("good  " if good else "FAILED", what)
    if not good:
        failures.append(what)


def write(id, orders):
    image = f"{DATA}/vms/{id}/disk-0.qcow2"
    r = subprocess.run(["qemu-io", "-f", "qcow2", "-t", "unsafe", image], input="\n".join(orders) + "\n", stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode or "rror" in r.stdout or "failed" in r.stdout:
        raise SystemExit(f"qemu-io: {r.stdout[-600:]}")


def trial():
    global cookie, PORT
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        PORT = s.getsockname()[1]
    secret = secrets.token_hex(12)
    subprocess.run([BIN, "--data", DATA, "passwd"], input=secret + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
    log = open(f"{ROOT}/log", "w")
    server = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}"], stdout=log, stderr=log)
    try:
        until("it answers", lambda: ask("GET", "/login/directory").status == 200)
        cookie = ask("POST", "/login", {"user": "admin", "password": secret}).getheader("set-cookie").split(";")[0]
        piece = f"{ROOT}/piece"
        with open(piece, "wb") as f:
            for _ in range(64):
                f.write(os.urandom(MIB))
        for id, mib in [(100, SMALL), (101, BIG), (102, SMALL), (103, HOLED << 10)]:
            end_of(call("POST", "/vms", {"id": id, "settings": {"name": f"m{id}", "cores": 1, "memory_mib": 64}, "disks": [{"size_gib": -(-mib // 1024)}]})["task"])
            # Every other cluster of the last one is empty.
            write(id, [f"write -s {piece} {at}M 64M" for at in range(0, mib, 64)] if id != 103 else [f"write -P 1 {at}k 64k" for at in range(0, mib << 10, 128)])
        say(f"disks: {SMALL} MiB, {BIG} MiB, and {HOLED} GiB of which every other 64 KiB are empty")
        before = own(server.pid)
        for how in [{"format": "raw"}, {"format": "qcow2"}, {"format": "ova", "uncompressed": True}, {"format": "ova"}]:
            name = how["format"] + (" uncompressed" if "uncompressed" in how else "")
            small, big = (measured(server, f"{name}, {n} MiB", lambda: export(id, **how)) for id, n in [(100, SMALL), (101, BIG)])
            check(f"{name}: at most {MOST // MIB} MiB, and with {BIG // SMALL} times the data at most {MORE // MIB} more", big <= MOST and big <= small + MORE)
            three = measured(server, f"{name}, three at once, one slow", lambda: export(100, True, **how), lambda: export(101, **how), lambda: export(102, **how))
            check(f"{name}: three at once, at most {EACH // MIB} MiB each", three <= 3 * EACH)
        holed = measured(server, f"qcow2, {HOLED} GiB full of holes", lambda: export(103, format="qcow2"))
        check(f"full of holes: at most {MOST // MIB} MiB", holed <= MOST)
        # Nothing is being exported any more: what is left can only be what is held, or what was freed and never given back.
        time.sleep(3)
        after = own(server.pid)
        check(f"when all have ended: {before / MIB:.1f} MiB before the first and {after / MIB:.1f} after the last, at most {LEFT // MIB} more", after <= before + LEFT)
    finally:
        server.terminate()
        server.wait(60)
        if failures:
            say(open(f"{ROOT}/log").read()[-2000:])


# Whoever cuts it finds nothing left behind.
signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
try:
    trial()
finally:
    shutil.rmtree(ROOT, ignore_errors=True)
say(f"{len(failures)} failures", failures)
sys.exit(bool(failures))
