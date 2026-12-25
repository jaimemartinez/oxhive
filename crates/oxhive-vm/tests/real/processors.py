#!/usr/bin/env python3
"""A node that gets one more processor, and loses it, while Oxhive and a machine run.

processors.py OXHIVE_VM [--pretend]

It puts the last processor of this computer out and back, as root through sudo: only on a throwaway
computer. With --pretend nothing is touched: the program sees another /proc/stat, in a mount namespace.
"""
import http.client, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path

PROGRAM, PRETEND = os.path.abspath(sys.argv[1]), "--pretend" in sys.argv
LOOK = 60
work = Path(tempfile.mkdtemp(prefix="oxhive-processors-"))
fake = work / "stat"
hidden = threading.Event()
bad = 0


def say(ok, what, *more):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", what, *more, flush=True)


def real():
    lines = Path("/proc/stat").read_text().splitlines(True)
    return lines, [l for l in lines if re.match(r"cpu\d", l)]


def write_fake():
    lines, each = real()
    text = "".join(l for l in lines if not (hidden.is_set() and l == each[-1]))
    with open(fake, "r+" if fake.exists() else "w") as f:
        f.write(text)
        f.truncate()


def keep_fake():
    while True:
        write_fake()
        time.sleep(0.05)


def root(text, path):
    return subprocess.run(["sudo", "tee", str(path)], input=text, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE).stderr.strip()


LAST = Path(f"/sys/devices/system/cpu/cpu{os.cpu_count() - 1}/online")


def put(on):
    """The last processor in use, or out of it."""
    if PRETEND:
        hidden.clear() if on else hidden.set()
        write_fake()
        return
    if not on:
        # Under Hyper-V one that attends to a device cannot go.
        for c in Path("/sys/bus/vmbus/devices").glob("*/channels/*/cpu"):
            root("0", c)
    for _ in range(20):
        why = root("1" if on else "0", LAST)
        if LAST.read_text().strip() == ("1" if on else "0"):
            return
        time.sleep(1)
    sys.exit(f"The processor could not be {'brought back' if on else 'put out'}: {why}")


class Api:
    cookie = None

    def __init__(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            c.request(method, "/api" + path, body and json.dumps(body), {"x-oxhive": "1", "content-type": "application/json", **({"cookie": self.cookie} if self.cookie else {})})
            r = c.getresponse()
            text = r.read().decode()
        except (OSError, http.client.HTTPException) as e:
            return 0, f"no answer: {type(e).__name__}"
        self.cookie = (r.getheader("set-cookie") or self.cookie or "").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def task(self, method, path, body=None):
        status, v = self.call(method, path, body)
        assert status == 202, (path, status, v)
        while True:
            t = self.call("GET", f"/tasks/{v['task']}")[1]
            if t["state"] != "running":
                assert t["state"] == "ok", t
                return
            time.sleep(0.1)


def look(api, cores, title):
    """For a minute: the number of processors, the metrics, and that the use of the machine still moves."""
    print(f"== {title}", flush=True)
    end, nodes, metrics, used, wrong = time.time() + LOOK, [], [], set(), None
    while time.time() < end:
        time.sleep(3)
        s, n = api.call("GET", "/node")
        nodes.append(n["cores"] if s == 200 else f"{s} {n}")
        s, m = api.call("GET", "/metrics")
        found = s == 200 and re.search(r"^oxhive_node_cpu_cores\S* (\d+)", m, re.M)
        metrics.append(int(found[1]) if found else f"{s} {str(m)[:60]}")
        s, v = api.call("GET", "/vms/100")
        if s == 200:
            used.add(round(v["cpu_percent"], 2))
        else:
            wrong = f"{s} {v}"
    # The first look may be before the next reading.
    say(set(nodes[1:]) == {cores}, "the node has", cores, sorted(set(map(str, nodes))))
    say(set(metrics[1:]) == {cores}, "the metrics say", cores, sorted(set(map(str, metrics))))
    say(wrong is None and max(used) - min(used) > 30, "the use of the machine goes up and down", wrong or sorted(used))


print("cores", os.cpu_count(), "pretend" if PRETEND else "real", os.uname().release, flush=True)
count = os.cpu_count()
put(False)
api, log = Api(), open(work / "log", "w+")
command = [PROGRAM, "--data", str(work / "data"), "serve", "--listen", f"127.0.0.1:{api.port}"]
if PRETEND:
    threading.Thread(target=keep_fake, daemon=True).start()
    inside = 'mount --bind "$1" /proc/stat && exec setpriv --reuid "$2" --regid "$3" --init-groups env HOME="$4" "${@:5}"'
    command = ["sudo", "unshare", "-m", "bash", "-c", inside, "bash", str(fake), str(os.getuid()), str(os.getgid()), str(work), *command]
served = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
try:
    for _ in range(200):
        found = re.search(r"Password: (\S+)", (work / "log").read_text())
        if found and api.call("POST", "/login", {"user": "admin", "password": found[1]})[0] == 200:
            break
        time.sleep(0.3)
    else:
        sys.exit("It did not start:\n" + (work / "log").read_text())
    api.task("POST", "/vms", {"id": 100, "settings": {"name": "busy", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    # A system that works for 7 seconds and rests for another 7, by bit 7 of the ticks that its BIOS counts:
    # `sti; xor ax,ax; mov ds,ax; again: test byte [0x46c],0x80; jnz again; hlt; jmp again`.
    (work / "boot").write_bytes(bytes.fromhex("fb 31c0 8ed8 f6066c0480 75f9 f4 ebf6").ljust(510, b"\0") + b"\x55\xaa")
    disk = next((work / "data/vms/100").glob("disk*"))
    subprocess.run(["qemu-io", "-f", "qcow2", "-c", f"write -s {work / 'boot'} 0 512", str(disk)], check=True, stdout=subprocess.DEVNULL)
    api.task("POST", "/vms/100/power/start")
    time.sleep(5)
    look(api, count - 1, "with one out")
    put(True)
    look(api, count, "it comes back")
    put(False)
    look(api, count - 1, "it goes again")
    # Whoever follows the machines is alive: it sees one that ends.
    pid = json.loads((work / "data/vms/100/runtime.json").read_text())["pid"]
    os.kill(pid, signal.SIGKILL)
    time.sleep(6)
    s, v = api.call("GET", "/vms/100")
    say(s == 200 and v["status"] == "stopped", "it sees that the machine ended", s, v["status"] if s == 200 else v)
finally:
    put(True)
    try:
        pid = json.loads((work / "data/vms/100/runtime.json").read_text())["pid"]
        os.kill(pid, signal.SIGKILL)
    except (OSError, ValueError):
        pass
    subprocess.run(["sudo", "kill", "--", f"-{served.pid}"] if PRETEND else ["kill", "--", f"-{served.pid}"])
    served.wait(30)
text = re.sub(r"Password: \S+", "Password: (hidden)", (work / "log").read_text())
print("== what it wrote", *[l for l in text.splitlines() if l.strip()][-25:], sep="\n   ")
say("panicked" not in text, "nothing panicked")
shutil.rmtree(work, ignore_errors=True)
print(bad, "failed")
sys.exit(1 if bad else 0)
