"""How long a cluster is without a leader while its computer has too much work, without and with
the priority of `oxhive.service`.

    python3 share.py FOLDER_OF_BINARIES [SECONDS] [GUESTS_PER_PROCESSOR]

Three nodes, each with the real supervisor and the real consensus, all in one unit of systemd made for
this, next to processes that only use processor, which the supervisor starts like any other module. The
two ways take turns, twice each. Who asks is outside the unit, so its share is the same in both.
It needs `oxhive` and `oxhive-cluster`, systemd, and sudo without a password.
"""
import http.client, json, os, shutil, socket, subprocess, sys, tempfile, threading, time

BIN = os.path.abspath(sys.argv[1])
SECONDS = int(sys.argv[2]) if len(sys.argv) > 2 else 120
EACH = int(sys.argv[3]) if len(sys.argv) > 3 else 6
ROOT = tempfile.mkdtemp(prefix="oxhive-share-")
UNIT = f"oxhive-share-{os.getpid()}"


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Node:
    def __init__(self, n):
        self.name, self.data = f"n{n}", f"{ROOT}/n{n}/cluster"
        self.api, self.peers, self.status = port(), port(), port()
        os.makedirs(os.path.dirname(self.data))
        self.base = [f"{BIN}/oxhive-cluster", "--data", self.data]
        self.new = ["--name", self.name, "--address", f"127.0.0.1:{self.peers}", "--cpus", "4", "--memory-mib", "2048"]

    def ask(self):
        with open(f"{self.data}/api.token") as f:
            token = f.read().strip()
        c = http.client.HTTPConnection("127.0.0.1", self.api, timeout=1)
        try:
            c.request("GET", "/v1/cluster", headers={"authorization": f"Bearer {token}"})
            r = c.getresponse()
            v = json.loads(r.read())
            assert r.status == 200, v
            return v
        finally:
            c.close()

    def config(self, guests):
        file = f"{ROOT}/{self.name}/oxhive.toml"
        text = f"listen = '127.0.0.1:{self.status}'\n[[modules]]\nname = 'cluster'\ncommand = '{BIN}/oxhive-cluster'\n"
        text += f"args = ['--data', '{self.data}', 'serve', '--api', '127.0.0.1:{self.api}']\n"
        if guests:
            text += f"[[modules]]\nname = 'guests'\ncommand = '{guests}'\n"
        with open(file, "w") as f:
            f.write(text)
        return f"{BIN}/oxhive run --data {ROOT}/{self.name} --config {file}"


def until(what, f, limit=60):
    end = time.time() + limit
    while time.time() < end:
        try:
            if v := f():
                return v
        except (OSError, http.client.HTTPException, ValueError, AssertionError):
            pass
        time.sleep(0.2)
    raise SystemExit(f"it did not happen: {what}")


def well():
    return all(v["quorum"] and v["leader"] and v["voters"] == 3 for v in [n.ask() for n in nodes])


def found():
    """The cluster, without load."""
    running = []
    for n in nodes:
        if n is nodes[0]:
            subprocess.run([*n.base, "init", *n.new], check=True, stdout=subprocess.DEVNULL)
        else:
            def invite():
                r = subprocess.run([*nodes[0].base, "invite"], capture_output=True, text=True)
                return r.returncode == 0 and max(r.stdout.split(), key=len)
            subprocess.run([*n.base, "join", "-", *n.new], input=until("an invite", invite) + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
        running.append(subprocess.Popen([*n.base, "serve", "--api", f"127.0.0.1:{n.api}"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        until(f"{n.name} answers", n.ask)
    until("three nodes vote", well)
    for p in running:
        p.terminate()
        p.wait()


def nices():
    group = subprocess.run(["systemctl", "show", "-P", "ControlGroup", UNIT], capture_output=True, text=True, check=True).stdout.strip()
    seen = {}
    with open(f"/sys/fs/cgroup{group}/cgroup.procs") as f:
        for p in f.read().split():
            try:
                with open(f"/proc/{p}/stat") as s:
                    name, rest = s.read().split("(", 1)[1].rsplit(") ", 1)
                seen.setdefault(name, set()).add(int(rest.split()[16]))
            except OSError:
                pass
    return seen


def measure(nice):
    """For each node, the times that it was without a leader, and how often it did not answer."""
    go = f"{ROOT}/go"
    if os.path.exists(go):
        os.remove(go)
    guests = f"{ROOT}/guests"
    with open(guests, "w") as f:
        f.write(f"#!/bin/sh\nwhile [ ! -e {go} ]; do sleep 0.1; done\nfor i in $(seq {EACH * os.cpu_count()}); do (while :; do :; done) & done\nwait\n")
    os.chmod(guests, 0o755)
    line = " & ".join(n.config(guests if n is nodes[0] else None) for n in nodes)
    unit = ["-p", f"User={os.getuid()}", "-p", "CPUWeight=200", "-p", f"Nice={nice}", "-p", "TimeoutStopSec=5"]
    subprocess.run(["sudo", "-n", "systemd-run", "--quiet", "--collect", "--unit", UNIT, *unit, "/bin/sh", "-c", f"{line} & wait"], check=True)
    try:
        until("the cluster is well before the load", well)
        end, out = [0.0], {}

        def look(n):
            lost, gaps, silent, asked = None, [], 0, 0
            why, terms = {}, []
            while time.time() < end[0]:
                t = time.time()
                asked += 1
                try:
                    v = n.ask()
                    ok = v["quorum"] and v["leader"] is not None
                    c = v["consensus"]
                    terms.append(c["term"])
                    if not ok:
                        k = "nobody is elected" if c["leader"] is None else "it leads without a majority in time" if c["state"] == "leader" else "its leader does not confirm in time"
                        why[k] = why.get(k, 0) + 1
                except (OSError, http.client.HTTPException, ValueError, AssertionError):
                    ok, silent = False, silent + 1
                if not ok and lost is None:
                    lost = t
                elif ok and lost is not None:
                    gaps.append(t - lost)
                    lost = None
                time.sleep(max(0, t + 0.1 - time.time()))
            if lost is not None:
                gaps.append(time.time() - lost)
            out[n.name] = (gaps, silent, asked, why, terms and terms[-1] - terms[0])

        end[0] = time.time() + SECONDS
        open(go, "w").close()
        looks = [threading.Thread(target=look, args=(n,)) for n in nodes]
        for t in looks:
            t.start()
        time.sleep(min(5, SECONDS / 2))
        seen = nices()
        for t in looks:
            t.join()
        # Otherwise it would be measuring something else.
        assert seen["oxhive-cluster"] == {nice} and seen["guests"] == {0}, seen
        return out
    finally:
        subprocess.run(["sudo", "-n", "systemctl", "stop", UNIT], stderr=subprocess.DEVNULL)


try:
    nodes = [Node(n) for n in (1, 2, 3)]
    found()
    print(f"{os.cpu_count()} processors, {EACH} guests for each, {SECONDS} s each time", flush=True)
    for nice in (0, -10, 0, -10):
        for name, (gaps, silent, asked, why, terms) in sorted(measure(nice).items()):
            print(f"nice {nice:>3}  {name}: without a leader {len(gaps)} times, {sum(gaps):.1f} s in all, {max(gaps, default=0):.1f} s the longest; no answer {silent} of {asked}; {terms} new terms; times seen: {why}", flush=True)
finally:
    shutil.rmtree(ROOT, ignore_errors=True)
