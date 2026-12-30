#!/usr/bin/env python3
"""That a card has at most the connections that it may have, that the others notice nothing, and what counting them costs.

    sudo CI=true python3 crates/oxhive-net/tests/real/connections.py target/debug/oxhive-net

Three machines on a network of the node: `many` opens all that it can, `few` opens some, and `srv` answers.
Everything happens in namespaces of its own, but it needs root, and it refuses without CI=true.
"""
import http.client, json, os, resource, shutil, signal, socket, subprocess, sys, tempfile, time

SRV = "10.10.0.13"
if len(sys.argv) > 1 and sys.argv[1] in ("serve", "udp", "tcp", "pour"):
    import threading
    resource.setrlimit(resource.RLIMIT_NOFILE, (100000, 100000))
    what = sys.argv[1]
    if what == "serve":
        def echo():
            u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            u.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 24)
            u.bind((SRV, 9))
            while True:
                d, a = u.recvfrom(100)
                try:
                    u.sendto(d, a)
                except OSError:
                    pass

        def drain():
            t = socket.create_server((SRV, 81))
            while True:
                c, _ = t.accept()
                while c.recv(1 << 20):
                    pass
                c.close()
        for f in (echo, drain):
            threading.Thread(target=f, daemon=True).start()
        t = socket.create_server((SRV, 80), backlog=4096)
        while True:
            t.accept()[0].close()
    if what == "udp":
        # That many at once. Says how many were answered, and asks again all of them when it is told to.
        all = []
        for _ in range(int(sys.argv[2])):
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            s.setblocking(False)
            s.connect((SRV, 9))
            all.append(s)

        def ask():
            for i, s in enumerate(all):
                try:
                    s.send(b"x")
                except OSError:
                    pass
                if i % 50 == 0:
                    time.sleep(0.002)
            time.sleep(1)
            good = 0
            for s in all:
                try:
                    good += s.recv(10) == b"x"
                except OSError:
                    pass
            print(good, flush=True)
        ask()
        for _ in sys.stdin:
            ask()
    if what == "tcp":
        # One after another for that long. Says how many per second.
        end, n = time.monotonic() + float(sys.argv[2]), 0
        while time.monotonic() < end:
            s = socket.socket()
            s.settimeout(0.2)
            try:
                s.connect((SRV, 80))
                s.recv(1)
                n += 1
            except OSError:
                pass
            s.close()
        print(n / float(sys.argv[2]), flush=True)
    if what == "pour":
        s, b, n = socket.create_connection((SRV, 81), timeout=5), bytes(1 << 20), 0
        start = time.monotonic()
        while time.monotonic() - start < float(sys.argv[2]):
            s.sendall(b)
            n += len(b)
        print(n * 8 / 1e9 / (time.monotonic() - start), flush=True)
    sys.exit()

BIN, ME = os.path.abspath(sys.argv[1]), os.path.abspath(__file__)
if os.environ.get("CI") != "true" or os.geteuid() != 0:
    sys.exit("only as root, and only on a machine that is thrown away afterwards")
ID = f"oxhcount-{os.getpid()}"
DIR, BEGAN, failures, running = tempfile.mkdtemp(prefix="oxhive-count-"), time.time(), [], []
NODE, VMS = f"{ID}-node", {"many": 101, "few": 102, "srv": 103}
LOG, SOCKET = f"{DIR}/log", f"{DIR}/vm.sock"


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, detail)
    if not good:
        failures.append(what)


def sh(*a, ns=None, text=None, fine=False):
    r = subprocess.run((["ip", "netns", "exec", ns] if ns else []) + list(a), input=text, capture_output=True, text=True)
    if r.returncode and not fine:
        raise RuntimeError(f"{a}: {r.stdout}{r.stderr}")
    return r.stdout


def begin(ns, *a, out=subprocess.DEVNULL):
    p = subprocess.Popen(["ip", "netns", "exec", ns, *a], stdout=out, stderr=None if out == subprocess.PIPE else subprocess.STDOUT, stdin=subprocess.PIPE, text=True)
    running.append(p)
    return p


def machine(name, *a):
    return begin(f"{ID}-{name}", sys.executable, ME, *a, out=subprocess.PIPE)


def until(what, f, seconds=15):
    end = time.time() + seconds
    while time.time() < end:
        if f():
            return True
        time.sleep(0.05)
    check(what, False, f"not in {seconds} s: {open(LOG).read()[-1500:]}")
    return False


class Local(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(30)
        self.sock.connect(SOCKET)


def cards(limits):
    """Asks for the cards as the server does, and returns what it says of each one."""
    all = [{"vm": i, "name": n, "network": "lan", "mac": f"52:54:00:00:00:{i - 90}", "ips": [f"10.10.0.{i - 90}"], "running": True, "cable": True, **({"connections": limits[n]} if n in limits else {})} for n, i in VMS.items()]
    c = Local("localhost")
    c.request("PUT", "/v1/vm/ports", json.dumps({"vms": list(VMS.values()), "cards": all}))
    r = c.getresponse()
    body = json.loads(r.read())
    if r.status != 200 or any(p.get("error") for p in body):
        raise RuntimeError(body)
    return {n: next(p for p in body if p["vm"] == i) for n, i in VMS.items()}


def table():
    return sh("nft", "list", "table", "bridge", "oxhive_count", ns=NODE, fine=True)


def inside(tap):
    """How many the kernel has in the set of that card."""
    name = next(l.split()[1] for l in table().splitlines() if l.startswith(f"\tset open_{tap}_"))
    return sh("nft", "-n", "list", "set", "bridge", "oxhive_count", name, ns=NODE).count(" ct count ")


def followed():
    return int(sh("cat", "/proc/sys/net/netfilter/nf_conntrack_count", ns=NODE))


def serve():
    p = begin(NODE, BIN, "--data", f"{DIR}/data", "serve", "--node", "node-a", "--restore", "--listen", "127.0.0.1:7999", "--vm-user", "root", "--vm-socket", SOCKET, out=open(LOG, "a"))
    until("the service answers", lambda: "oxhive-net at" in open(LOG).read() and os.path.exists(SOCKET))
    time.sleep(1)
    return p


DECLARED = {
    "nodes": [{"name": "node-a", "ip": "192.0.2.1"}],
    "networks": [{"name": "lan", "kind": {"local": {"node": "node-a"}}, "cidrs": ["10.10.0.0/24"]}],
    "groups": [{"name": "clients", "vms": ["vm-101", "vm-102"]}, {"name": "servers", "vms": ["vm-103"]}],
    "rules": [{"name": "all", "from": {"group": "clients"}, "to": "servers", "services": ["tcp/80", "tcp/81", "udp/9"]}],
}
try:
    say(os.uname().release, sh("nft", "--version").strip())
    for n in ("node", *VMS):
        sh("ip", "netns", "add", f"{ID}-{n}")
        sh("ip", "-n", f"{ID}-{n}", "link", "set", "lo", "up")
    open(f"{DIR}/net.json", "w").write(json.dumps(DECLARED))
    open(LOG, "w").close()
    sh(BIN, "--data", f"{DIR}/data", "apply", "--file", f"{DIR}/net.json", "--node", "node-a", ns=NODE)
    p = serve()
    had = cards({"many": 1000})
    say("what it says:", had)
    taps = {n: had[n]["tap"] for n in VMS}
    for n, i in VMS.items():
        far, ns = "oxq" + taps[n][3:], f"{ID}-{n}"
        sh("ip", "-n", NODE, "link", "set", far, "netns", ns)
        for l in (f"link set {far} name eth0", f"link set eth0 address 52:54:00:00:00:{i - 90}", f"addr add 10.10.0.{i - 90}/24 dev eth0", "link set eth0 up"):
            sh("ip", "-n", ns, *l.split())
        sh("ip", "-n", NODE, "link", "set", taps[n], "up")
    room = int(sh("cat", "/proc/sys/net/netfilter/nf_conntrack_max", ns=NODE))
    check("the one chosen, and for the others the eighth part of the node", had["many"]["connections"]["limit"] == 1000 and had["few"]["connections"]["limit"] == max(1024, min(room // 8, 262144)), f"{room} in the node")
    # What is left of one part would answer in the next one.
    for t in ("udp_timeout", "udp_timeout_stream"):
        sh("sysctl", "-qw", f"net.netfilter.nf_conntrack_{t}=8", ns=NODE)
    begin(f"{ID}-srv", sys.executable, ME, "serve")
    time.sleep(2)

    many = machine("many", "udp", "5000")
    good = int(many.stdout.readline())
    now = cards({"many": 1000})["many"]["connections"]
    check("it has as many as it may and no more", good == 1000 and inside(taps["many"]) == 1000, f"{good} answered, {inside(taps['many'])} in the kernel")
    check("those that did not begin are told", now["refused"] == 4000 and now["ago"] < 10, now)
    few = machine("few", "udp", "500")
    check("another one has all that it asks for", int(few.stdout.readline()) == 500 and cards({"many": 1000})["few"]["connections"]["refused"] == 0)
    many.stdin.write("again\n")
    many.stdin.flush()
    check("those that are open go on", int(many.stdout.readline()) == 1000)
    left = inside(taps["few"])
    cards({"many": 2000})
    check("another limit for one leaves the others as they are", inside(taps["few"]) == left == 500, left)
    many.kill()
    few.kill()
    for t in ("udp_timeout", "udp_timeout_stream"):
        sh("sysctl", "-qw", f"net.netfilter.nf_conntrack_{t}=2", ns=NODE)
    time.sleep(9)
    cards({"many": 1000})
    many = machine("many", "udp", "1500")
    many.stdout.readline()
    check("it is full again", inside(taps["many"]) == 1000, inside(taps["many"]))
    many.kill()
    start = time.time()
    until("they leave when their connection does", lambda: inside(taps["many"]) == 0, 90)
    say(f"       empty {time.time() - start:.0f} s later")
    again = machine("many", "udp", "900")
    check("and there is room for others", int(again.stdout.readline()) == 900)
    again.kill()

    # One after another, which are remembered for a while when they end.
    time.sleep(3)
    was, high, left = cards({"many": 1000})["many"]["connections"]["refused"], 0, followed()
    churn = machine("many", "tcp", "25")
    while churn.poll() is None:
        high = max(high, followed())
        time.sleep(0.2)
    each = float(churn.stdout.read())
    say(f"       {each:.0f} per second, {cards({'many': 1000})['many']['connections']['refused'] - was} refused")
    check("those that ended do not fill the node either", 1000 < each * 25 < 2000 and high - left < 2000, f"{each * 25:.0f} opened, at most {high} followed, {left} from before")

    sh("nft", "flush", "ruleset", ns=NODE)
    until("the limits are there again when another program deletes them", lambda: taps["many"] in table(), 5)
    p.send_signal(signal.SIGKILL)
    p.wait()
    many = machine("many", "udp", "1500")
    good = int(many.stdout.readline())
    check("they hold without the service", good == 1000, good)
    many.kill()
    p = serve()
    now = cards({"many": 1000})["many"]["connections"]
    check("and it finds them when it starts again", now["refused"] == 500, now)

    # What it costs, with the limit far away.
    high = {n: 1000000 for n in VMS}
    cards(high)
    p.send_signal(signal.SIGINT)
    p.wait()
    whole, speed = table(), {}
    sh("sysctl", "-qw", "net.netfilter.nf_conntrack_max=1000000", ns=None, fine=True)
    for turn in range(5):
        for how in ("counted", "not counted"):
            sh("nft", "destroy", "table", "bridge", "oxhive_count", ns=NODE, fine=True)
            sh("nft", "delete", "table", "bridge", "oxhive_count", ns=NODE, fine=True)
            if how == "counted":
                sh("nft", "-f", "-", ns=NODE, text=whole)
            for what, unit in (("tcp", "new per second"), ("pour", "Gbit per second")):
                r = machine("few", what, "3")
                speed.setdefault((what, how, unit), []).append(float(r.stdout.read()))
    for (what, how, unit), all in sorted(speed.items()):
        say(f"       {how:12} {sorted(all)[len(all) // 2]:9.1f} {unit}  of {[round(x, 1) for x in all]}")
    for what in ("tcp", "pour"):
        a, b = (sorted(v)[len(v) // 2] for k, v in sorted(speed.items()) if k[0] == what)
        check("it does not cost much", a > b * 0.8, f"{what}: {(a / b - 1) * 100:+.1f}%")
    p = serve()
    c = Local("localhost")
    c.request("PUT", "/v1/vm/ports", json.dumps({"vms": [], "cards": []}))
    c.getresponse().read()
    check("nothing is left when there are no cards", table() == "", table())
except Exception as e:
    import traceback
    traceback.print_exc()
    check("the test itself", False, repr(e))
finally:
    for p in running:
        p.kill()
        p.wait()
    print(open(LOG).read()[-3000:])
    for n in ("node", *VMS):
        sh("ip", "netns", "del", f"{ID}-{n}", fine=True)
    shutil.rmtree(DIR, ignore_errors=True)
sys.exit(f"{len(failures)} failed: {failures}" if failures else 0)
