#!/usr/bin/env python3
"""Real QEMUs that the kernel kills for lack of memory, inside small control groups, and what is said of each.

    sudo CI=true python3 crates/oxhive-vm/tests/real/no_memory.py target/debug/oxhive-vm target/debug/oxhive-node

Only for a machine that is thrown away afterwards: it needs root, and it refuses without CI=true. The memory of
the node never runs out, because the kernel would choose whom to end: that line of it is only read in the tests
of oxhive-node.
"""
import http.client, json, os, re, secrets, shutil, signal, socket, subprocess, sys, tempfile, time

BIN, NODE = map(os.path.abspath, sys.argv[1:3])
if os.environ.get("CI") != "true" or os.geteuid() != 0:
    sys.exit("this makes the kernel kill programs: only as root, and only for a machine that is thrown away afterwards")
ROOT, MIB, BEGAN = tempfile.mkdtemp(prefix="oxhive-oom-"), 1 << 20, time.time()
GROUP, PLAIN = f"/sys/fs/cgroup/oxhive-trial-{os.getpid()}", f"/sys/fs/cgroup/oxhive-trial-{os.getpid()}-plain"
failures, cookie, running = [], "", []
SECRET = secrets.token_hex(12)
with socket.socket() as s:
    s.bind(("127.0.0.1", 0))
    PORT = s.getsockname()[1]


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(what)


def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
    c.request(method, f"/api{path}", None if body is None else json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    return c.getresponse()


def call(method, path, body=None):
    r = ask(method, path, body)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise SystemExit(f"{method} {path}: {r.status} {t}")
    return json.loads(t) if t else None


def until(what, f, secs=60):
    end = time.time() + secs
    while time.time() < end:
        try:
            if r := f():
                return r
        except OSError:
            pass
        time.sleep(0.2)
    raise SystemExit(f"never: {what}")


def do(method, path, body=None):
    task = call(method, path, body)["task"]
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 120)
    if t["state"] != "ok":
        raise SystemExit(f"{method} {path}: {t.get('message')}")


def read(path):
    with open(path) as f:
        return f.read().strip()


def write(path, value):
    with open(path, "w") as f:
        f.write(str(value))


def stat(group, key):
    return int(re.search(rf"^{key} (\d+)$", read(f"{group}/memory.stat"), re.M)[1])


def serve(group):
    global cookie
    log = open(f"{ROOT}/log", "a")
    p = subprocess.Popen([BIN, "--data", f"{ROOT}/data", "serve", "--listen", f"127.0.0.1:{PORT}", "--confinement", "off", "--node-service", f"{ROOT}/node/vm.sock"],
                         stdout=log, stderr=log, preexec_fn=lambda: write(f"{group}/cgroup.procs", os.getpid()))
    running.append(p)
    until("it answers", lambda: ask("GET", "/login/directory").status == 200)
    cookie = ask("POST", "/login", {"user": "admin", "password": SECRET}).getheader("set-cookie").split(";")[0]
    return p


def machine():
    return next(v for v in call("GET", "/vms") if v["id"] == 100)


def qemu():
    return json.load(open(f"{ROOT}/data/vms/100/runtime.json"))["pid"]


def said():
    return [t["message"] for t in call("GET", "/tasks") if t["action"] == "stop by the system"]


def on():
    do("POST", "/vms/100/power/start")
    # Some looks at the memory while it runs.
    time.sleep(4)
    return qemu()


def dies(what, by, words):
    """It is off, and the page and the activity say why."""
    before = len(told)
    until(f"{what}: it is off", lambda: machine()["status"] == "stopped")
    try:
        until("something is said", lambda: machine().get("ended_by") and len(said()) > before, 20)
    except SystemExit:
        pass
    v = machine()
    told[:] = said()
    say(f"{what}:", v.get("ended"), json.dumps(v.get("ended_by")))
    check(f"{what}: the reason", (v.get("ended_by") or {}).get("by") == by, v.get("ended_by"))
    check(f"{what}: the activity says it once", len(told) == before + 1 and words in told[0], told)
    return v


def squeeze(group, victim):
    """The limit of `group` goes down until what is in it does not fit, with nothing of ours to be chosen but `victim`."""
    anon = int(re.search(r"RssAnon:\s+(\d+)", read(f"/proc/{victim}/status"))[1]) << 10
    write(f"{group}/memory.swap.max", 0)
    write(f"{group}/memory.max", stat(group, "anon") - anon // 2)


def alerted():
    """What the service of the alerts reads about the machine."""
    os.makedirs(f"{ROOT}/data/watch", exist_ok=True)
    write(f"{ROOT}/data/watch/api.token", SECRET)
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
    c.request("GET", "/watch/state", headers={"authorization": f"Bearer {SECRET}"})
    r = c.getresponse()
    body = r.read().decode(errors="replace")
    if r.status != 200:
        raise SystemExit(f"/watch/state: {r.status} {body}")
    return next((d for d in json.loads(body)["memory_ends"] if d["id"] == 100), None)


told = []


def trial():
    # As the system does for the unit of the package, which asks for them. One where no unit does has them for nobody.
    write("/sys/fs/cgroup/cgroup.subtree_control", "+cpu +memory")
    for g in (GROUP, f"{GROUP}/manager", PLAIN):
        os.mkdir(g)
    subprocess.run([BIN, "--data", f"{ROOT}/data", "passwd"], input=SECRET + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
    running.append(subprocess.Popen([NODE, "serve", "--user", "root", "--run-dir", f"{ROOT}/node"], stdout=subprocess.DEVNULL))
    server = serve(f"{GROUP}/manager")
    do("POST", "/vms", {"id": 100, "settings": {"name": "hungry", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
    mine = f"{GROUP}/machine-100"

    pid = on()
    check("it is in a group of its own", str(pid) in read(f"{mine}/cgroup.procs").split())
    squeeze(mine, pid)
    v = dies("past its own ceiling", "ceiling", "much more memory")
    m = v["ended_by"]["memory"] or {}
    check("with the memory of before", m.get("total", 0) > m.get("used", 0) > 0 and [x["id"] for x in m["machines"]] == [100], m)

    pid = on()
    check("on again, nothing is said of the last time", machine().get("ended_by") is None and machine()["ended"] is None)
    first = alerted()
    check("but the alerts are still told of it", first and first["own"], first)
    os.kill(pid, signal.SIGKILL)
    dies("signal 9 and nothing else", "outside", "Something outside")
    check("which is not told as memory", alerted() == first, alerted())

    pid = on()
    write(f"/proc/{server.pid}/oom_score_adj", -1000)
    squeeze(GROUP, pid)
    dies("a limit above, which only the kernel tells", "limit", "a limit of memory")
    write(f"{GROUP}/memory.max", "max")
    check("and the alerts are told that there was no memory", alerted() and not alerted()["own"], alerted())

    pid = on()
    do("POST", "/vms/100/power/stop")
    time.sleep(6)
    check("stopped by a person, nothing is said", machine().get("ended_by") is None and len(said()) == len(told), said())

    pid = on()
    server.terminate()
    server.wait(60)
    check("it goes on without the service", os.path.exists(f"/proc/{pid}"))
    server = serve(f"{GROUP}/manager")
    time.sleep(7)
    squeeze(mine, pid)
    dies("started by an earlier service", "ceiling", "much more memory")

    server.terminate()
    server.wait(60)
    server = serve(PLAIN)
    pid = on()
    write(f"/proc/{server.pid}/oom_score_adj", -1000)
    squeeze(PLAIN, pid)
    dies("without a group of its own", "limit", "a limit of memory")
    write(f"{PLAIN}/memory.max", "max")


try:
    trial()
finally:
    for p in reversed(running):
        p.terminate()
        p.wait(60)
    try:
        os.kill(qemu(), signal.SIGKILL)
        time.sleep(1)
    except (OSError, ValueError, KeyError):
        pass
    if failures:
        say(read(f"{ROOT}/log")[-3000:])
        say(subprocess.run("journalctl -k --no-pager | grep -i 'out of memory' | tail", shell=True, stdout=subprocess.PIPE, text=True).stdout)
    for g in (f"{GROUP}/machine-100", f"{GROUP}/manager", GROUP, PLAIN):
        try:
            os.rmdir(g)
        except OSError:
            pass
    shutil.rmtree(ROOT, ignore_errors=True)
say(f"{len(failures)} failures", failures)
sys.exit(bool(failures))
