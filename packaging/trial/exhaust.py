#!/usr/bin/env python3
"""Runs in the server of exhaust.sh, whose memory a machine uses up. What is said of it, and whether the rest goes on.

FAIL: Oxhive did not do what it should. BROKE: the trial could not look, as when the memory did not run out. It proves nothing."""
import http.client, json, os, re, socket, subprocess, sys, threading, time, traceback

from installed import Api, password, sh, wait

HERE, UNIT = "/mnt/trial", "oxhive.service"
failed, broke, api = [], [], Api()
PORTS = {100: 7100, 101: 7101}
# Not zeros: since 6.12, a kernel in need gives back the large pages that are full of them.
FILL = "mkdir -p /mnt/x; mount -t tmpfs -o size=2500m x /mnt/x; dd if=/dev/urandom of=/mnt/x/a bs=1M count=2350"


def say(*a):
    print(f"[{time.monotonic():7.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("ok  " if good else "FAIL", what, "" if good else detail)
    if not good:
        failed.append(f"{what}: {detail}"[:300] if detail != "" else what)
    return good


def provoked(what, good, detail=""):
    """Without this there is nothing to look at."""
    if not good:
        raise RuntimeError(f"it did not happen: {what}: {detail}")
    say("done", what)


def part(name, f, restarts=False):
    """One that breaks does not take the others with it. With `restarts` it ends something of Oxhive on purpose."""
    say("---", name)
    ours = modules()
    try:
        f()
    except Exception as e:
        broken(name, e)
        if not restarts:
            check(f"{name}: nothing of Oxhive was started again", modules() == ours, (ours, modules()))
        try:
            tidy()
        except Exception as e:
            say("and it could not be tidied:", repr(e)[:300])


def tidy():
    """As the next one has to find it: with the page, and without the machine that uses up the memory."""
    let_go()
    try:
        os.kill(json.load(open("/var/lib/oxhive/vms/100/runtime.json"))["pid"], 9)
    except (OSError, ValueError):
        pass
    if not check("the page is back for the next one", wait(answers, 180)):
        return
    wait(lambda: machine()["status"] == "stopped", 30)
    # It says why it ended, which must not be counted by the next one.
    time.sleep(10)
    for a in alerts() or []:
        do("POST", f"/alerts/{a['key']}/accept")


def broken(name, e):
    say("BROKE", name, repr(e)[:1000])
    traceback.print_exc()
    broke.append(f"{name}: {e!r}"[:300])


def again(ask):
    """Whoever was inside has to log in again if the page started again, which has its own check."""
    r = ask()
    if r[0] == 401 and log_in():
        say("logged in again")
        r = ask()
    return r


def do(method, path, body=None):
    status, v = again(lambda: api.task(method, path, body))
    if status != 202 or not v or v["state"] != "ok":
        raise RuntimeError(f"{method} {path}: {status} {v}")


def get(path):
    status, v = again(lambda: api.call("GET", path))
    if status != 200:
        raise RuntimeError(f"{path}: {status} {v}")
    return v


def machine(id=100):
    return get(f"/vms/{id}")


def shell(id, line, secs=20):
    """What the guest answers, or nothing."""
    try:
        with socket.create_connection(("127.0.0.1", PORTS[id]), timeout=secs) as s:
            s.sendall(f"{line}; echo done-$?-\n".encode())
            got = b""
            while b"done-" not in got or not re.search(rb"done-\d+-", got):
                if not (piece := s.recv(65536)):
                    return None
                got += piece
        return got.split(b"done-")[0].decode().strip()
    except OSError:
        return None


def service():
    return sh("systemctl", "show", UNIT, "-p", "MainPID,NRestarts,ActiveState")


def modules():
    """The processes of Oxhive itself, by name. The service is only the one that watches them."""
    found = {}
    for pid in sh("pgrep", "-u", "oxhive", "oxhive").split():
        try:
            words = open(f"/proc/{pid}/cmdline").read().split("\0")
        except OSError:
            continue
        if words[-2:-1] == ["--supervised"]:
            found[os.path.basename(words[0])] = int(pid)
    return found


def answers(path="/healthz"):
    c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=3)
    try:
        c.request("GET", path, headers={"x-oxhive": "1", "cookie": api.cookie or ""})
        r = c.getresponse()
        return bool(r.read()) and r.status == 200
    except (OSError, http.client.HTTPException):
        return False
    finally:
        c.close()


class Watch(threading.Thread):
    """How long the page goes without an answer, and what the kernel says of the memory meanwhile."""
    def __init__(self, path):
        super().__init__(daemon=True)
        self.path = path
        self.over, self.silence, self.full = threading.Event(), 0.0, 0.0

    def run(self):
        last = time.monotonic()
        while not self.over.wait(1):
            good, now = answers(self.path), time.monotonic()
            self.silence = max(self.silence, now - last)
            last = now if good else last
            self.full = max(self.full, float(re.search(r"^full avg10=(\S+)", open("/proc/pressure/memory").read(), re.M)[1]))


def alerts():
    v = get("/alerts")
    return [a for a in v["data"]["alerts"] if a["key"].startswith("vm_")] if v["state"] == "ok" else None


def on(id):
    if machine(id)["status"] != "running":
        do("POST", f"/vms/{id}/power/start")
    if not wait(lambda: shell(id, "echo hello") == "hello", 240):
        raise RuntimeError(f"the guest of {id} does not answer")
    # So that the memory of before is known.
    time.sleep(5)
    return json.load(open(f"/var/lib/oxhive/vms/{id}/runtime.json"))["pid"]


def runs(pid):
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] not in "ZX"
    except OSError:
        return False


def said():
    return [t["message"] for t in get("/tasks") if t["action"] == "stop by the system"]


def journal(since, *of):
    return sh("journalctl", "--no-pager", "-o", "cat", "--since", since, *of).splitlines()


def oomd(since):
    return [l for l in journal(since, "-u", "systemd-oomd") if l.startswith("Killed ")]


# Kept in memory, so that nobody can take it, in a slice that systemd-oomd does not watch: what is short is short for the machines.
HOLDS = "import ctypes, mmap, time; m = mmap.mmap(-1, 800 << 20); c = ctypes.CDLL(None, use_errno=True); a = ctypes.addressof(ctypes.c_char.from_buffer(m)); assert c.mlock(ctypes.c_void_p(a), ctypes.c_size_t(len(m))) == 0, ctypes.get_errno(); print('held', flush=True); time.sleep(1e6)"


def hold():
    """Less memory than the machine reads again and again. With only taking it, some of it goes to the swap once and nobody waits any more."""
    subprocess.run(["systemd-run", "-q", "--slice=oxtrial", "--unit=oxtrial-holds", "--collect", "-p", "LimitMEMLOCK=infinity", sys.executable, "-c", HOLDS], check=True)
    if not wait(lambda: "held" in sh("journalctl", "--no-pager", "-o", "cat", "-u", "oxtrial-holds", "--since", "-1min"), 60) or sh("systemctl", "is-active", "oxtrial-holds") != "active":
        raise RuntimeError("the memory could not be held: " + sh("systemctl", "status", "--no-pager", "oxtrial-holds"))


# When little is left, the programs of the server are read from the drive again and again, and what they get back is enough for the kernel to
# go on without ending anybody: from 4 s to more than 400, as fast as the drive is. This one is whole in memory and asks for more at once, as anybody else in a server could.
ASKS = """import ctypes, mmap, re, time
c = ctypes.CDLL(None, use_errno=True)
assert c.mlockall(3) == 0, ctypes.get_errno()
short = lambda: int(re.search(r"MemAvailable: +(\\d+)", open("/proc/meminfo").read())[1]) < 300 << 10
print("ready", flush=True)
while True:
    time.sleep(0.2)
    if short():
        # Oxhive writes down now and then how much there is, and a machine that has been ended already leaves enough.
        time.sleep(5)
        if short():
            break
there = "/sys/fs/cgroup/system.slice/oxhive.service/machine-100/cgroup.procs"
def runs():
    try:
        return bool(open(there).read())
    except OSError:
        return False
more = lambda mib: mmap.mmap(-1, mib << 20, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
had = [more(800)]
print("asked", flush=True)
# With some swap that may be just what fits, and then nobody has to be ended. Not for ever: with the machine off, or at rest and in the swap,
# there would be nobody left but the rest of the server.
while True:
    time.sleep(10)
    if len(had) < 9 and runs() and short():
        had.append(more(64))
        print("asked for 64 MiB more", flush=True)"""


def ask_for_more():
    """The kernel cannot end this one, so what it chooses is among the rest."""
    subprocess.run(["systemd-run", "-q", "--slice=oxtrial", "--unit=oxtrial-asks", "--collect", "-p", "LimitMEMLOCK=infinity", "-p", "OOMScoreAdjust=-1000", sys.executable, "-u", "-c", ASKS], check=True)
    if not wait(lambda: "ready" in sh("journalctl", "--no-pager", "-o", "cat", "-u", "oxtrial-asks", "--since", "-1min"), 60) or sh("systemctl", "is-active", "oxtrial-asks") != "active":
        raise RuntimeError("nobody can ask for more memory: " + sh("systemctl", "status", "--no-pager", "oxtrial-asks"))


# Four that read a file again and again. They let go of it once, or it would count for whoever wrote it.
# It writes the file itself: what is in memory of a file counts for the group of whoever brought it there, and not for whoever reads it later.
READS = """import os, sys
f = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT | os.O_TRUNC, 0o600)
for _ in range(150): os.write(f, bytes([1]) * (1 << 20))
os.fsync(f)
os.fork(), os.fork()
f, at = os.open(sys.argv[1], os.O_RDONLY), os.getpid() * 7919 * 65536 % (150 << 20)
while True:
    at = (at + len(os.pread(f, 65536, at))) % (150 << 20)"""


def seen(path):
    try:
        return open(path).read().strip()
    except OSError as e:
        return repr(e)


def how_it_is(group, readers, said):
    """All that explains why something did not happen in it, so that one time is enough to know."""
    say("the group:", group, *(("the readers:", readers.pid, "ended with", readers.poll(), "and said:", seen(said) or "nothing") if readers else ()))
    for name in ("cgroup.procs", "cgroup.type", "memory.current", "memory.high", "memory.max", "memory.swap.current", "memory.swap.max", "memory.events", "memory.pressure", "io.stat", "memory.stat"):
        say(f"  {name}:", " | ".join(seen(f"{group}/{name}").splitlines()))
    for pid in seen(f"{group}/cgroup.procs").split():
        say(f"  {pid}:", seen(f"/proc/{pid}/cmdline").replace("\0", " ")[:80], "|", " ".join(seen(f"/proc/{pid}/io").split()), "|", *re.findall(r"^(?:State|VmRSS|VmSwap):.*", seen(f"/proc/{pid}/status"), re.M), "| waits in", seen(f"/proc/{pid}/wchan"))
        # Whether the processors of its guest do anything: the time that each thread has worked, twice.
        say(f"  {pid}:", *(seen(f"/proc/{pid}/task/{t}/comm") + " " + "+".join(seen(f"/proc/{pid}/task/{t}/stat").rsplit(")", 1)[-1].split()[11:13]) + " " + seen(f"/proc/{pid}/task/{t}/wchan") + ";"
                             for pause in (0, 2) for _ in (time.sleep(pause),) for t in (os.listdir(f"/proc/{pid}/task") if os.path.isdir(f"/proc/{pid}/task") else ())))
    say(sh("sh", "-c", "free -m; df -h /var/tmp; cat /proc/pressure/memory"))
    # Twice, to see what still moves: whether it looks for memory, reads its programs again or uses the swap.
    say(sh("sh", "-c", "for i in 1 2; do grep -E '^(pgscan_direct|pgsteal_direct|pgscan_kswapd|pgsteal_kswapd|pswpin|pswpout|workingset_refault_file|workingset_refault_anon|oom_kill) ' /proc/vmstat | tr '\\n' ' '; echo; sleep 5; done; grep -E '^(MemFree|MemAvailable|Mlocked|Active|Inactive|Cached)' /proc/meminfo"))
    say("the guest has written:", shell(100, "ls -l /mnt/x/a", 10))


def squeeze(group):
    """What the guest waits for when its memory comes back from the swap does not count as pressure of its group: KVM leaves it to the kernel. So it
    depended on luck. Here some programs in the same group read a file, with less memory for the group than what cannot be taken from it, and they
    wait nearly all the time. systemd-oomd only sees a group that makes the kernel look for memory without finding it."""
    path, said = "/var/tmp/read-again", "/var/tmp/read-again.log"
    with open(said, "wb") as log:
        readers = subprocess.Popen(["sh", "-c", 'echo $$ >"$1/cgroup.procs" && exec "$2" -c "$3" "$4"', "sh", group, sys.executable, READS, path], start_new_session=True, stdout=log, stderr=log)

    def reading():
        """Each of the four has read more than what a program reads to begin, and they are in the group."""
        n = 0
        for pid in open(f"{group}/cgroup.procs").read().split():
            try:
                if os.getsid(int(pid)) == readers.pid and int(re.search(r"^rchar: (\d+)", open(f"/proc/{pid}/io").read(), re.M)[1]) > 50 << 20:
                    n += 1
            except OSError:
                pass
        return n == 4 or readers.poll() is not None

    def given_up(why):
        how_it_is(group, readers, said)
        with open(f"{os.path.dirname(group)}/memory.swap.max", "w") as f:
            f.write("max")
        try:
            os.killpg(readers.pid, 9)
        except ProcessLookupError:
            pass
        readers.wait()
        raise RuntimeError(f"{why} in {group}")

    # They read already when it begins, or they would wait before reading anything and nothing would be looked for.
    if not wait(reading, 120) or readers.poll() is not None:
        given_up("nobody reads")
    now = stat(group)
    # What cannot be taken from it once there is no swap for it. What it has of files does not count: that is what they will be short of.
    fixed = now["anon"] + now["shmem"]
    # The one of swap goes in the group above: Oxhive writes its own in the one of the machine every 5 s. With swap again, what was too much
    # went there and nobody waited any more: 2 s of pressure in 400.
    for path, value in ((f"{os.path.dirname(group)}/memory.swap.max", 0), (f"{group}/memory.high", fixed * 88 // 100)):
        with open(path, "w") as f:
            f.write(str(value))
    say("the group has", fixed >> 20, "MiB that cannot be taken from it, and", now["file"] >> 20, "of files, and may have", int(open(f"{group}/memory.high").read()) >> 20)

    def looked_for():
        """Or it has been ended already."""
        try:
            return stat(group)["pgscan"] > now["pgscan"] + 1000
        except OSError:
            return True

    if not wait(looked_for, 30):
        given_up("the kernel looks for no memory")
    return readers


def let_go():
    subprocess.run(["systemctl", "stop", "oxtrial-holds", "oxtrial-asks"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def exhaust(what, by="node", more=True):
    """`by`: who has to end it. With `any` it is the kernel or systemd-oomd, whoever comes first, and the page has to say which."""
    pid, before, words, since = on(100), (service(), modules()), len(said()), f"@{int(time.time())}"
    # That it is there, and what a person has in front.
    watches, began = [Watch("/healthz"), Watch("/api/vms")], time.monotonic()
    for w in watches:
        w.start()
    if by == "early":
        hold()
    elif more:
        ask_for_more()
    say(sh("free", "-m"))
    readers, worst, group = None, {}, f"{os.path.dirname(MANAGER)}/machine-100"
    # The one that systemd-oomd ends stays quiet: a machine that works says that not everybody waits.
    # Whoever takes its time needs a guest that lives until then: with 50 MiB left its own system runs out, starts again and gives everything back.
    fill = FILL.replace("count=2350", "count=1000" if by == "early" else "count=2100" if by == "any" else "count=2350")
    line = fill if by == "early" else f"{fill}; while :; do cat /mnt/x/a >/dev/null; done"
    try:
        s = socket.create_connection(("127.0.0.1", PORTS[100]), timeout=10)
        s.sendall(f"{line}\n".encode())
    except OSError as e:
        raise RuntimeError(f"cannot ask the guest to use its memory: {e}")

    def filled():
        now = int(open(f"{group}/memory.current").read())
        time.sleep(3)
        return now > 1000 << 20 and int(open(f"{group}/memory.current").read()) - now < 4 << 20

    seconds = [0]

    def sample():
        """What the machine does meanwhile, and what its guest says of itself."""
        if by != "any" or time.monotonic() - began < seconds[0]:
            return
        seconds[0] = time.monotonic() - began + 20
        has, work = seen(f"/proc/{pid}/status"), seen(f"/proc/{pid}/stat").rsplit(")", 1)[-1].split()[11:13]
        s.settimeout(0.2)
        try:
            told = s.recv(65536).decode(errors="replace").strip()
        except OSError as e:
            told = repr(e)
        say("meanwhile:", *re.findall(r"^(?:VmRSS|VmSwap):.*", has, re.M), "| worked", "+".join(work), "|", " ".join(re.findall(r"^(?:MemAvailable|SwapFree):.*", seen("/proc/meminfo"), re.M)),
            "| the guest:", told[-300:], "|", shell(100, "free -m; ls -l /mnt/x; dmesg | tail -n 4", 5))

    def ended():
        sample()
        for g in (os.path.dirname(group), group) if readers else ():
            try:
                p = float(re.search(r"^full avg10=(\S+)", open(f"{g}/memory.pressure").read(), re.M)[1])
            except (OSError, TypeError):
                continue
            worst[os.path.basename(g)] = max(worst.get(os.path.basename(g), 0), p)
        return not runs(pid)

    try:
        if by == "early":
            provoked(f"{what}: the machine has its memory", wait(filled, 120) and str(pid) in open(f"{group}/cgroup.procs").read().split())
            readers = squeeze(group)
        # Not asked to the page, which may take as long as the rest of the server to answer.
        off = wait(ended, 120 if readers else 400)
        if not off:
            # Before anything is let go of: what is free after that is what the trial had.
            how_it_is(group, readers, "/var/tmp/read-again.log")
    finally:
        if readers:
            try:
                os.killpg(readers.pid, 9)
            except ProcessLookupError:
                pass
            readers.wait()
            with open(f"{os.path.dirname(group)}/memory.swap.max", "w") as f:
                f.write("max")
            say(f"MEASURE {what}: the worst 10 s, in % of the time:", worst)
    if by != "node":
        say(sh("oomctl", "dump"))
    if by != "early" and more:
        say("the one that asks for more:", *journal(since, "-u", "oxtrial-asks"))
    let_go()
    say(f"MEASURE {what}: {time.monotonic() - began:.0f} s until {'it is ended' if off else 'the trial gave up: nobody ended it'}")
    s.close()
    back = wait(answers, 60)
    for w in watches:
        w.over.set()
        w.join()
        say(f"MEASURE {what}: {w.path} did not answer for up to {w.silence:.0f} s; at the worst nothing could go on for {w.full:.0f} % of 10 s")
    if off:
        check(f"{what}: the page answers within a minute", back)
        check(f"{what}: the page knows that it is off", wait(lambda: machine()["status"] == "stopped", 30), machine()["status"])
    everybody = [l for l in journal(since, "-k") if "Killed process " in l]
    kernel = [l for l in everybody if f"Killed process {pid} " in l]
    say("the kernel:", *everybody)
    check(f"{what}: the kernel ended nothing else", len(everybody) == len(kernel), everybody)
    if by == "any":
        early = oomd(since)
        say("systemd-oomd:", *early)
        provoked(f"{what}: the system ends the machine because the server has no memory left", off and (kernel or early), (off, everybody, early, sh("free", "-m")))
        check(f"{what}: systemd-oomd chose nothing else", all("/machine-100 " in l for l in early), early)
        by = "node" if kernel else "early"
        say(f"MEASURE {what}: ended by", "the kernel" if kernel else "systemd-oomd")
    elif by == "node":
        provoked(f"{what}: the kernel ends the machine because the server has no memory left", off and any(l.startswith("Out of memory") for l in kernel), (off, everybody, sh("free", "-m")))
    else:
        early = oomd(since)
        say("systemd-oomd:", *early)
        check(f"{what}: systemd-oomd chose nothing else", all("/machine-100 " in l for l in early), early)
        provoked(f"{what}: systemd-oomd ends the machine, and not the kernel", off and early and not kernel, (off, early, everybody, sh("free", "-m")))
    v = wait(lambda: (lambda v: v if v.get("ended_by") else None)(machine()), 25) or machine()
    end = v.get("ended_by") or {}
    say("the page:", v["ended"], json.dumps(end))
    check(f"{what}: the page says why", end.get("by") == by, end)
    m = end.get("memory") or {}
    check(f"{what}: with the memory of the moment before", m and m["used"] > m["total"] * 0.7 and m["machines"][0]["id"] == 100 and {x["id"] for x in m["machines"]} == {100, 101}, m)
    # It is written just after the page knows it, and with the server so short that is not at once.
    wait(lambda: len(said()) > words, 20)
    time.sleep(2)
    now = said()
    check(f"{what}: the activity says it once", len(now) == words + 1 and ("ran" if by == "node" else "running") + " out of memory" in now[0], now)
    check(f"{what}: Oxhive goes on, and it is the same process", (service(), modules()) == before, (before, service(), modules()))
    check(f"{what}: the other machine goes on", machine(101)["status"] == "running" and shell(101, "echo still") == "still", machine(101)["status"])
    return [round(w.silence) for w in watches]


def alerted(what, words):
    a = wait(lambda: (lambda a: a if a and any(words in x["detail"] for x in a) else None)(alerts()), 45) or alerts()
    say("alerts:", json.dumps(a))
    check(f"{what}: one alert, of its memory", a is not None and [x["key"] for x in a] == ["vm_memory:100"] and a[0]["critical"] and words in a[0]["detail"], a)


MANAGER = f"/sys/fs/cgroup/system.slice/{UNIT}/manager"
# It writes on all its memory again and again, as something of Oxhive that went wrong would.
GREEDY = "m = bytearray(2600 << 20)\nwhile True:\n    for i in range(0, len(m), 4096): m[i] = (m[i] + 1) % 256"


def stat(group):
    return {k: int(v) for k, v in (l.split() for l in open(f"{group}/memory.stat"))}


def log_in():
    first = password()
    return wait(lambda: api.call("POST", "/login", {"user": "admin", "password": first})[0] == 200, 180)


def healthy():
    status, v = api.call("GET", "/modules")
    if status != 200 or v.get("state") != "ok":
        return False
    v = v["data"]["modules"]
    return len(v) > 1 and all(m["state"] == "running" and m["healthy"] is not False for m in v)


def ours_is_chosen():
    """The group of Oxhive itself is the worst one: what is seen, how long it takes to be back, and what the machines notice."""
    on(100), on(101)
    # Lower than anybody would put it: this is of what is ended and what is said, not of when.
    watched("4%", "2s")
    life = lambda id: (json.load(open(f"/var/lib/oxhive/vms/{id}/runtime.json"))["pid"], float((shell(id, "cat /proc/uptime") or "0").split()[0]))
    before, words, main = {id: life(id) for id in (100, 101)}, len(said()), service()
    since = f"@{int(time.time())}"
    greedy = subprocess.Popen([sys.executable, "-c", GREEDY])
    with open(f"{MANAGER}/cgroup.procs", "w") as f:
        f.write(str(greedy.pid))
    try:
        greedy.wait(300)
    except subprocess.TimeoutExpired:
        greedy.kill()
    began = time.monotonic()
    chosen = oomd(since)
    say("systemd-oomd:", *chosen, "the greedy one ended with", greedy.returncode)
    provoked("ours: systemd-oomd chooses the group of Oxhive and only that", len(chosen) == 1 and "/manager " in chosen[0], chosen)
    back = wait(lambda: api.call("GET", "/login/directory")[0] == 200, 180)
    say(f"the page is back {time.monotonic() - began:.1f} s after")
    check("ours: the page is back", back and log_in())
    good = wait(healthy, 180)
    say(f"every module is back {time.monotonic() - began:.1f} s after")
    check("ours: every module is back", good, api.call("GET", "/modules"))
    # Long enough for whoever would end or start something by mistake.
    time.sleep(60)
    after = {id: life(id) for id in (100, 101)}
    check("ours: no machine was ended nor started again", all(after[i][0] == before[i][0] and after[i][1] > before[i][1] for i in before), (before, after))
    each = {id: sh("pgrep", "-fc", f"^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)") for id in before}
    check("ours: one process for each machine", all(n == "1" for n in each.values()), each)
    check("ours: Oxhive knows that they run", all(machine(i)["status"] == "running" for i in before))
    check("ours: nothing is said of them", len(said()) == words, said())
    say("the service:", main, "->", service())
    say("the modules:", modules())
    say("what a person sees:", json.dumps([a["title"] for a in get("/alerts")["data"]["alerts"]]))


def kept():
    """What the module that answers keeps in memory whatever happens, in KiB."""
    text = open(f"/proc/{modules()['oxhive-vm']}/status").read()
    return {k: int(re.search(rf"{k}:\s+(\d+)", text)[1]) for k in ("VmLck", "RssFile", "RssAnon")}


def compare():
    """How long the page goes without answering, with its program kept in memory and without that."""
    found = []
    for turn in range(1, 4):
        for with_it in (True, False):
            path = f"/etc/systemd/system/{UNIT}.d/kept.conf"
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write("" if with_it else "[Service]\nLimitMEMLOCK=8M\n")
            subprocess.run(f"systemctl daemon-reload && systemctl restart {UNIT}", shell=True, check=True)
            if not log_in():
                raise RuntimeError("nobody can log in after the restart")
            what, has = f"{'kept' if with_it else 'not kept'} {turn}", kept()
            say(what, has)
            check(f"{what}: the program is kept, or not, as it was asked", (has["VmLck"] > 0) == with_it, has)
            log = [l for l in open("/var/lib/oxhive/logs/vm.log") if "in memory" in l]
            check(f"{what}: its log says so", log and ("The program stays in memory" if with_it else "cannot be kept in memory") in log[-1], log[-2:])
            part(what, lambda: found.append((what, exhaust(what, more=False), has, kept())))
    for what, silence, before, after in found:
        say(f"MEASURE {what}: without an answer, /healthz {silence[0]} s and /api/vms {silence[1]} s;", "KiB before", before, "after", after)


def measure():
    """What Oxhive itself takes, with the page open, as the machines grow in number."""
    there = 0
    for count in (0, 2, 20, 100):
        for id in range(200 + there, 200 + count):
            do("POST", "/vms", {"id": id, "settings": {"name": f"m{id}", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
            do("POST", f"/vms/{id}/power/start")
        there = count
        seen, end = [], time.monotonic() + 90
        while time.monotonic() < end:
            for path in ("/vms", "/node", "/tasks", "/alerts"):
                get(path)
            seen.append(stat(MANAGER) | {"current": int(open(f"{MANAGER}/memory.current").read())})
            time.sleep(2)
        on_now = sum(v["status"] == "running" for v in get("/vms"))
        check(f"{count} machines run", on_now == count, on_now)
        most = {k: max(s[k] for s in seen) >> 10 for k in ("anon", "file", "kernel", "current")}
        # What it cannot do without: its own memory and the program itself, which is read again from the drive if it is taken.
        say(f"MEASURE {count} machines, most in KiB:", json.dumps(most))
        for pid in open(f"{MANAGER}/cgroup.procs").read().split():
            try:
                text = open(f"/proc/{pid}/status").read()
            except OSError:
                continue
            say("   ", *re.findall(r"(?:Name|VmHWM|RssAnon|RssFile):\s+(.+)", text))


def main():
    say(sh("sh", "-c", ". /etc/os-release; echo $PRETTY_NAME; uname -r; systemctl --version | head -1; nproc; ls -l /dev/kvm; cat /proc/swaps"))
    install("swapoff -a; apt-get update -q && apt-get install -qy --no-install-recommends /mnt/trial/oxhive.deb")
    say("installed")
    if not wait(password, 120):
        raise RuntimeError("the first password is not in the log of Oxhive")
    if not log_in():
        raise RuntimeError("nobody can log in")
    if sys.argv[1] == "--measure":
        return measure()
    with open(f"{HERE}/guest.iso", "rb") as f:
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=120)
        c.request("PUT", "/api/isos/guest.iso", f.read(), {"x-oxhive": "1", "cookie": api.cookie, "content-type": "application/octet-stream"})
        if (r := c.getresponse()).status >= 300:
            raise RuntimeError(f"the disc: {r.status} {r.read()}")
    for id, name, mib in ((100, "hungry", 2560), (101, "quiet", 256)):
        do("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": mib, "iso": "guest.iso", "boot": "cdrom", "networks": [{"mode": "user", "forwards": [{"host": PORTS[id], "guest": 7000}]}]}, "disks": [{"size_gib": 1}]})
    on(101)
    group = f"/sys/fs/cgroup/system.slice/{UNIT}/machine-101"
    check("each machine has a group of its own", os.path.isdir(group), sh("systemd-cgls", "--no-pager", "-u", UNIT))

    if sys.argv[1] == "--compare":
        return compare()
    if sys.argv[1] == "--usual":
        return part("as installed", as_installed)
    if sys.argv[1] == "--oomd":
        part("systemd-oomd is there", with_oomd)
        return part("systemd-oomd", by_oomd)
    if sys.argv[1] == "--short":
        part("before it runs out", warned)
        part("systemd-oomd is there", with_oomd)
        part("systemd-oomd", lambda: by_oomd(1))
        part("the group of Oxhive", ours_is_chosen, True)
        return part("without groups", lambda: without_groups(group), True)
    part("before it runs out", warned)
    part("the kernel", by_the_kernel)
    part("as installed", as_installed)
    part("systemd-oomd is there", with_oomd)
    part("systemd-oomd", by_oomd)
    # On its own: it also counts if the one before did not get to its end.
    part("the group of Oxhive", ours_is_chosen, True)
    part("without groups", lambda: without_groups(group), True)


def warned():
    """The alert comes while there is still some left, and it says who took it. Little by little, or there is nothing to warn of."""
    low = lambda: next((a for a in get("/alerts")["data"]["alerts"] if a["key"] == "node_memory:memory"), None)
    left = lambda: int(re.search(r"^MemAvailable: +(\d+)", open("/proc/meminfo").read(), re.M)[1]) >> 10
    pid = on(100)
    # What it takes at rest is known by then, and there is no alert yet.
    time.sleep(90)
    check("before: with memory left there is no alert", low() is None, (left(), low()))
    shell(100, "mkdir -p /mnt/y && mount -t tmpfs -o size=2400m y /mnt/y")
    for n in range(60):
        if (there := left()) < 170:
            break
        shell(100, f"dd if=/dev/urandom of=/mnt/y/{n} bs=1M count={min(200, max(5, (there - 150) // 2))} 2>/dev/null", 120)
        time.sleep(3)
    provoked("before: there is almost no memory left, and the machine runs", left() < 190 and runs(pid), (left(), sh("free", "-m")))
    a = wait(low, 120)
    say("the alert:", json.dumps(a), "with", left(), "MiB left")
    check("before: the alert comes while the machine still runs", a and runs(pid) and a["critical"], (a, runs(pid)))
    check("before: it says which machine grew", a and "Machine hungry grew the most" in a["detail"], a)
    could = get("/node")
    check("before: and the node says what they could take together", could["memory_could"] > (2560 + 256) << 20 and could["memory_could"] > could["memory_room"], could)
    do("POST", "/vms/100/power/stop")
    check("before: with memory again it ends", wait(lambda: low() is None, 420), low())


def by_the_kernel():
    exhaust("first")
    alerted("first", "had it")
    # As the high availability would do, before anybody has looked.
    on(100)
    alerted("back in seconds", "running again")
    exhaust("second")
    alerted("second", "2 times")
    on(100)
    time.sleep(40)
    alerted("40 s after it is back", "2 times")
    do("POST", "/alerts/vm_memory:100/accept")
    time.sleep(35)
    check("somebody has seen it, and it ends", alerts() == [], alerts())
    do("POST", "/vms/100/power/stop")
    check("one that a person stops says nothing", not wait(lambda: machine().get("ended_by") or alerts(), 35), (machine().get("ended_by"), alerts()))


def install(line):
    """What it says is only of interest if it goes wrong."""
    r = subprocess.run(line, shell=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=os.environ | {"DEBIAN_FRONTEND": "noninteractive"})
    if r.returncode:
        print(r.stdout[-6000:], flush=True)
        raise RuntimeError(f"{line}: it ended with {r.returncode}")


def with_oomd():
    """With swap, as it is meant to be used."""
    install("apt-get install -qy systemd-oomd && fallocate -l 2G /swap && chmod 600 /swap && mkswap -q /swap && swapon /swap")
    watched("30%", "5s")


def watched(limit, lasting):
    """It watches the slice where the machines are, and ends something once it has been over the limit for so long."""
    for path, text in (("/etc/systemd/oomd.conf.d/trial.conf", f"[OOM]\nDefaultMemoryPressureDurationSec={lasting}\n"),
                       ("/etc/systemd/system/system.slice.d/trial.conf", f"[Slice]\nManagedOOMMemoryPressure=kill\nManagedOOMMemoryPressureLimit={limit}\n")):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)
    subprocess.run("systemctl daemon-reload && systemctl restart systemd-oomd && sleep 3 && oomctl dump", shell=True, check=True)
    if sh("systemctl", "is-active", "systemd-oomd") != "active":
        raise RuntimeError("systemd-oomd does not run")


def by_oomd(turns=3):
    """The true systemd-oomd: it sees the pressure, chooses, ends the machine and writes it down. The pressure and the limit are ours: 20 % for 2 s,
    lower than anybody would put it, because this is of what it chooses and of what Oxhive says then, and not of when.

    Nor lower than that. Fifteen seconds after ending something it looks again, and the average that it reads has fallen to less than a quarter by
    then: with less it could still be over the limit, and systemd-oomd would end something else that has nothing to do with it."""
    watched("20%", "2s")
    for turn in range(1, turns + 1):
        what, since = f"systemd-oomd {turn}", f"@{int(time.time())}"
        exhaust(what, "early")
        alerted(what, f"{turn} times" if turn > 1 else "had it")
        # When it would have looked again.
        time.sleep(40)
        chosen = oomd(since)
        check(f"{what}: 40 s later it has ended nothing else", len(chosen) == 1 and "/machine-100 " in chosen[0], chosen)
        check(f"{what}: Oxhive and the other machine go on 40 s later", healthy() and shell(101, "echo still") == "still", (modules(), machine(101)["status"]))


def as_installed():
    """systemd-oomd as the package of the system leaves it, with little swap, and a server that runs out. Nobody chose here who ends the machine: it is
    whoever comes first, and what is asked is that it is the machine, that nothing else is touched and that the page says who it was."""
    say("before installing it:", sh("sh", "-c", "dpkg-query -W -f '${Status}\\n' systemd-oomd 2>&1; systemctl is-enabled systemd-oomd 2>&1"))
    install("swapoff -a; apt-get install -qy systemd-oomd && fallocate -l 512M /swap-small && chmod 600 /swap-small && mkswap -q /swap-small && swapon /swap-small")
    say(sh("sh", "-c", "systemctl is-enabled systemd-oomd; systemctl is-active systemd-oomd; grep -rv '^#' /etc/systemd/oomd.conf /usr/lib/systemd/oomd.conf.d /usr/lib/systemd/system/*.d/*oomd*; "
           "for s in -.slice system.slice oxhive.service; do systemctl show -p Id -p ManagedOOMSwap -p ManagedOOMMemoryPressure -p ManagedOOMMemoryPressureLimit -- $s; done; oomctl dump"))
    exhaust("as installed", "any")
    alerted("as installed", "had it")
    do("POST", "/alerts/vm_memory:100/accept")
    check("as installed: somebody has seen it, and it ends", wait(lambda: alerts() == [], 60), alerts())
    subprocess.run("swapoff -a; systemctl stop systemd-oomd.socket systemd-oomd.service", shell=True)


def without_groups(group):
    if machine()["status"] != "stopped":
        do("POST", "/vms/100/power/stop")
    subprocess.run("rm -f /etc/systemd/system/system.slice.d/trial.conf; systemctl daemon-reload; systemctl disable --now systemd-oomd.socket systemd-oomd.service; swapoff -a", shell=True)
    provoked("there is no swap", len(open("/proc/swaps").readlines()) == 1, sh("cat", "/proc/swaps"))
    for a in alerts() or []:
        do("POST", f"/alerts/{a['key']}/accept")

    # As with an older systemd: only the kernel knows, and `oxhive-node` reads it from inside its confinement.
    do("POST", "/vms/101/power/stop")
    os.makedirs(f"/etc/systemd/system/{UNIT}.d", exist_ok=True)
    with open(f"/etc/systemd/system/{UNIT}.d/trial.conf", "w") as f:
        f.write("[Service]\nDelegate=no\nDelegateSubgroup=\n")
    subprocess.run(["systemctl", "daemon-reload"], check=True)
    subprocess.run(["systemctl", "restart", UNIT], check=True)
    if not log_in():
        raise RuntimeError("nobody can log in after the restart")
    on(101)
    check("now they have no groups", not os.path.isdir(group))
    exhaust("without groups")
    alerted("without groups", "had it")


print("=== exhaust", flush=True)
if sys.argv[1:] not in (["--throwaway"], ["--measure"], ["--compare"], ["--short"], ["--oomd"], ["--usual"]) or os.geteuid() != 0:
    sys.exit(__doc__)
try:
    main()
except BaseException as e:
    broken("getting ready", e)
if failed or broke:
    print(sh("journalctl", "--no-pager", "-n", "80", "-u", UNIT, "-u", "oxhive-node.service"))
    print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60; journalctl -k --no-pager | grep -iE 'out of memory|oom' | tail -20"))
for kind, all_of_it in (("FAIL", failed), ("BROKE", broke)):
    for x in all_of_it:
        print(kind, " ".join(x.split()))
print(f"exhausted: {len(failed)} FAIL, {len(broke)} BROKE", flush=True)
