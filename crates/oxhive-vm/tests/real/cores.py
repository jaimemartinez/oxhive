#!/usr/bin/env python3
"""That two machines never share a core when the node keeps them apart, and what it costs.

    sudo CI=true python3 crates/oxhive-vm/tests/real/cores.py target/debug/oxhive-vm

The marks of real QEMUs are read from the kernel. The cost is measured with programs that only calculate, in groups
as the processors of machines would be, each group with a mark of its own or without any. It fills the processor, and it refuses without CI=true.
"""
import ctypes, http.client, json, multiprocessing, os, secrets, shutil, socket, subprocess, sys, tempfile, time

if os.environ.get("CI") != "true" or os.geteuid() != 0:
    sys.exit("only as root, and only on a machine that is thrown away afterwards")
BIN, BEGAN, failures = os.path.abspath(sys.argv[1]), time.time(), []
C = ctypes.CDLL(None, use_errno=True)
CORE, GET, CREATE, GROUP = 62, 0, 1, 1


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, detail)
    if not good:
        failures.append(what)


def mark(tid):
    v = ctypes.c_ulonglong()
    r = C.prctl(CORE, GET, tid, 0, ctypes.byref(v))
    return v.value if r == 0 else os.strerror(ctypes.get_errno())


def work(cpus, marked, barrier, out, group):
    """A machine: as many threads that calculate as processors, here processes that inherit the mark."""
    if marked and C.prctl(CORE, CREATE, 0, GROUP, 0):
        out.put((group, None))
        return
    done = multiprocessing.Value("d", 0)

    def one():
        n, end = 0, time.monotonic() + 4
        while time.monotonic() < end:
            for _ in range(20000):
                n += 1
        with done.get_lock():
            done.value += n
    barrier.wait()
    all = [multiprocessing.Process(target=one) for _ in range(cpus)]
    [p.start() for p in all]
    [p.join() for p in all]
    out.put((group, done.value))


def measure(machines, cpus, marked):
    barrier, out = multiprocessing.Barrier(machines), multiprocessing.Queue()
    all = [multiprocessing.Process(target=work, args=(cpus, marked, barrier, out, i)) for i in range(machines)]
    [p.start() for p in all]
    got = [out.get(timeout=60)[1] for _ in all]
    [p.join() for p in all]
    return None if None in got else sum(got)


multiprocessing.set_start_method("fork")
siblings = open("/sys/devices/system/cpu/cpu0/topology/thread_siblings_list").read().strip()
smt = open("/sys/devices/system/cpu/smt/active").read().strip() == "1"
n = os.cpu_count()
# The kernel of Debian is built without it. Asked in another process, which keeps the mark.
can = os.waitstatus_to_exitcode(os.system(f"{sys.executable} -c 'import ctypes, sys; sys.exit(ctypes.CDLL(None).prctl({CORE}, {CREATE}, 0, {GROUP}, 0) != 0)'")) == 0
say(os.uname().release, f"{n} processors; beside the first: {siblings}; SMT {'on' if smt else 'off'}; the kernel {'can' if can else 'cannot'} keep two programs from sharing a core")
ROOT = tempfile.mkdtemp(prefix="oxhive-cores-")
with socket.socket() as s:
    s.bind(("127.0.0.1", 0))
    PORT = s.getsockname()[1]
SECRET, cookie, server = secrets.token_hex(12), "", None


def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=60)
    c.request(method, f"/api{path}", None if body is None else json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    return c.getresponse()


def call(method, path, body=None):
    r = ask(method, path, body)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise RuntimeError(f"{method} {path}: {r.status} {t}")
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
    raise RuntimeError(f"never: {what}")


def do(method, path, body=None):
    task = call(method, path, body)["task"]
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 120)
    if t["state"] != "ok":
        raise RuntimeError(f"{method} {path}: {t.get('message')}")


def serve(*more):
    global cookie, server
    log = open(f"{ROOT}/log", "a")
    server = subprocess.Popen([BIN, "--data", f"{ROOT}/data", "serve", "--listen", f"127.0.0.1:{PORT}", *more], stdout=log, stderr=log)
    until("it answers", lambda: ask("GET", "/login/directory").status == 200)
    cookie = ask("POST", "/login", {"user": "admin", "password": SECRET}).getheader("set-cookie").split(";")[0]


def marks(vm):
    pid = json.load(open(f"{ROOT}/data/vms/{vm}/runtime.json"))["pid"]
    return {mark(int(t)) for t in os.listdir(f"/proc/{pid}/task")}


def end():
    global server
    if server:
        server.terminate()
        server.wait()
        server = None


try:
    subprocess.run([BIN, "--data", f"{ROOT}/data", "passwd"], input=SECRET + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
    serve()
    for i in (100, 101):
        do("POST", "/vms", {"id": i, "settings": {"name": f"m{i}", "cores": 2, "memory_mib": 128, "networks": []}, "disks": []})
        do("POST", f"/vms/{i}/power/start")
    time.sleep(2)
    if smt and can:
        check("without choosing it no machine has a mark", marks(100) == marks(101) == {0}, f"{marks(100)} {marks(101)}")
    do("POST", "/vms/101/power/stop")
    end()
    serve("--cores-apart")
    check("one that already ran goes on as it was", not (smt and can) or marks(100) == {0})
    do("POST", "/vms/100/power/stop")
    for i in (100, 101):
        do("POST", f"/vms/{i}/power/start")
    time.sleep(2)
    a, b = marks(100), marks(101)
    if smt and can:
        check("each machine has one mark in all its threads, and another one", len(a) == len(b) == 1 and a != b and 0 not in a | b, f"{a} {b}")
    c = call("GET", "/vms/100")["confinement"]
    say("       confinement:", c)
    if smt and not can:
        # Nobody may believe that they are apart.
        check("its page says that they are not apart, and what does it", not c.get("cores_apart") and c["level"] == "partial" and any("CONFIG_SCHED_CORE" in m and "nosmt" in m for m in c["missing"]))
    else:
        check("its page says it", c.get("cores_apart") is True and not any("core" in m for m in c["missing"]))
    for i in (100, 101):
        do("POST", f"/vms/{i}/power/stop")
    end()
    if smt and can:
        for what, machines, cpus in ((f"{n} machines of 1 processor", n, 1), (f"{n // 2} machines of 2 processors", n // 2, 2), (f"{n * 2} machines of 1 processor", n * 2, 1), (f"{n} machines of 2 processors", n, 2), (f"{max(1, n // 2)} machines of 1 processor", max(1, n // 2), 1)):
            free, apart = [], []
            for _ in range(3):
                free.append(measure(machines, cpus, False))
                apart.append(measure(machines, cpus, True))
            f, m = sorted(free)[1], sorted(apart)[1]
            say(f"       {what}: {(m / f - 1) * 100:+.0f}% of work done; the three times it was {min(apart) / f:.2f} to {max(apart) / f:.2f} of the work without marks")
    else:
        say("       there are no halves of cores here, or this kernel does not keep them apart: nothing to measure")
except Exception as e:
    check("the test itself", False, repr(e))
    print(open(f"{ROOT}/log").read()[-2000:] if os.path.exists(f"{ROOT}/log") else "")
finally:
    if server:
        server.kill()
    subprocess.run(["pkill", "-f", f"{ROOT}/data/vms"], capture_output=True)
    shutil.rmtree(ROOT, ignore_errors=True)
sys.exit(f"{len(failures)} failed: {failures}" if failures else 0)
