#!/usr/bin/env python3
"""That the filter of the networks stays, whatever another program does with the firewall of the node.

    sudo CI=true python3 crates/oxhive-net/tests/real/guard.py target/debug/oxhive-net [kept|told]

One machine sends all the time to a port of another one that no rule opens, and has a connection to a port that
one does. Meanwhile the firewall is emptied, and the service is restarted, killed and ended. What gets through is counted.
`kept`: this kernel and this nftables have to be able to keep a table. `told`: they have to be unable.

Everything happens in namespaces of its own, but it needs root, and it refuses without CI=true.
"""
import json, os, re, shutil, signal, subprocess, sys, tempfile, time

if len(sys.argv) > 1 and sys.argv[1] in ("send", "take", "echo", "talk"):
    import select, socket
    what, address = sys.argv[1], sys.argv[2]
    if what == "send":
        s, n = socket.socket(socket.AF_INET, socket.SOCK_DGRAM), 0
        while True:
            # Each one is a connection of its own: none is let through because of the one before.
            if n % 50 == 0:
                s.close()
                s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            n += 1
            s.sendto(str(time.monotonic_ns()).encode(), (address, 7000))
            time.sleep(0.0002)
    if what == "take":
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.bind((address, 7000))
        while True:
            print(s.recv(100).decode(), flush=True)
    if what == "echo":
        s = socket.create_server((address, 5432))
        c, _ = s.accept()
        while True:
            c.sendall(c.recv(100))
    c = socket.create_connection((address, 5432), timeout=5)
    worst = 0
    while True:
        start = time.monotonic()
        c.sendall(b"x")
        c.recv(1)
        worst = max(worst, time.monotonic() - start)
        print(f"{worst:.3f}", flush=True)
        time.sleep(0.02)

BIN = os.path.abspath(sys.argv[1])
WANT = sys.argv[2] if len(sys.argv) > 2 else None
if os.environ.get("CI") != "true" or os.geteuid() != 0:
    sys.exit("only as root, and only on a machine that is thrown away afterwards")
ID = f"oxhguard-{os.getpid()}"
DIR, BEGAN, failures, running = tempfile.mkdtemp(prefix="oxhive-guard-"), time.time(), [], []
NODE, WEB, DB = (f"{ID}-{n}" for n in ("node", "web", "db"))


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(what)


def sh(*a, ns=None, text=None, fine=False):
    r = subprocess.run((["ip", "netns", "exec", ns] if ns else []) + list(a), input=text, capture_output=True, text=True)
    if r.returncode and not fine:
        raise RuntimeError(f"{a}: {r.stdout}{r.stderr}")
    return r.stdout


def begin(ns, *a, out=None):
    p = subprocess.Popen(["ip", "netns", "exec", ns, *a], stdout=out or subprocess.DEVNULL, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    running.append(p)
    return p


def until(what, f, seconds=15):
    end = time.time() + seconds
    while time.time() < end:
        if f():
            return True
        time.sleep(0.02)
    check(what, False, f"not in {seconds} s: {table()} {open(LOG).read()[-1500:]}")
    return False


def table():
    return sh("nft", "list", "table", "bridge", "oxhive_net", ns=NODE, fine=True)


def owned():
    head = table().splitlines()[:2]
    return len(head) > 1 and "owner" in head[1]


def serve():
    return begin(NODE, BIN, "--data", f"{DIR}/data", "serve", "--node", "node-a", "--restore", "--listen", "127.0.0.1:7999", out=open(LOG, "a"))


def arrived():
    return [int(l) for l in open(TOOK).read().split()]


def spell(what, f, rest=1.0):
    """What got through while that was done."""
    before = len(arrived())
    f()
    time.sleep(rest)
    new = arrived()[before:]
    ms = (new[-1] - new[0]) / 1e6 if new else 0
    say(f"       {what}: {len(new)} packets got through, in {ms:.1f} ms")
    return len(new), ms


LOG, TOOK, SPOKE = (f"{DIR}/{n}" for n in ("log", "took", "spoke"))
DECLARED = {
    "nodes": [{"name": "node-a", "ip": "192.0.2.1"}],
    "networks": [{"name": "internal", "kind": {"local": {"node": "node-a"}}, "cidrs": ["10.10.0.0/24"]}],
    "ports": [{"vm": n, "network": "internal", "mac": f"52:54:00:00:00:0{i}", "ips": [f"10.10.0.1{i}"]} for i, n in ((1, "web"), (2, "db"))],
    "groups": [{"name": n, "vms": [n]} for n in ("web", "db")],
    "rules": [{"name": "web-to-db", "from": {"group": "web"}, "to": "db", "services": ["tcp/5432"]}],
}
try:
    say(os.uname().release, sh("nft", "--version").strip())
    for n in (NODE, WEB, DB):
        sh("ip", "netns", "add", n)
        sh("ip", "-n", n, "link", "set", "lo", "up")
    open(f"{DIR}/net.json", "w").write(json.dumps(DECLARED))
    open(LOG, "w").close()
    apply = lambda: sh(BIN, "--data", f"{DIR}/data", "apply", "--file", f"{DIR}/net.json", "--node", "node-a", ns=NODE)
    apply()
    for i, (ns, vm) in enumerate(((WEB, "web"), (DB, "db")), 1):
        said = sh(BIN, "simulate", "--file", f"{DIR}/net.json", "--node", "node-a").splitlines()
        w = next(l for l in said if l.startswith(f"# {vm} in")).split()
        tap, bridge = w[w.index("tap") + 1], w[-1]
        sh("ip", "link", "add", tap, "netns", NODE, "type", "veth", "peer", "name", "eth0", "netns", ns)
        for l in (f"link set eth0 address 52:54:00:00:00:0{i}", f"addr add 10.10.0.1{i}/24 dev eth0", "link set eth0 up"):
            sh("ip", "-n", ns, *l.split())
        sh("ip", "-n", NODE, "link", "set", tap, "master", bridge)
        sh("ip", "-n", NODE, "link", "set", tap, "up")
    me = os.path.abspath(__file__)
    begin(DB, sys.executable, me, "take", "10.10.0.12", out=open(TOOK, "w"))
    begin(DB, sys.executable, me, "echo", "10.10.0.12")
    time.sleep(1)
    begin(WEB, sys.executable, me, "talk", "10.10.0.12", out=open(SPOKE, "w"))
    begin(WEB, sys.executable, me, "send", "10.10.0.12")
    until("the machine that is let through gets there", lambda: os.path.getsize(SPOKE) > 0)
    n, _ = spell("with its filter", lambda: None)
    check("nothing gets to the closed port", n == 0)

    def bare():
        sh("nft", "flush", "ruleset", ns=NODE)
        time.sleep(0.5)
        apply()
    n, ms = spell("without anybody to look after it, for half a second", bare)
    check("the test sees what gets through", n > 200 and ms > 400)

    p = serve()
    time.sleep(3)
    kept = owned()
    say("the filter belongs to the service" if kept else "the filter cannot belong to anybody here")
    if WANT:
        check(f"it is {WANT}", kept == (WANT == "kept"))
    mark = lambda: [l.split()[1] for l in table().splitlines() if l.startswith("\tchain h_")]
    was, worst, most = mark(), 0, 0
    for i in range(20):
        n, ms = spell("the firewall is emptied", lambda: sh("nft", "flush", "ruleset", ns=NODE), 0.4)
        worst, most = max(worst, ms), max(most, n)
    say(f"       at most {most} packets in {worst:.1f} ms")
    check("emptying the firewall lets nothing through" if kept else "what emptying it lets through ends at once", most == 0 if kept else worst < 150, f"{most} {worst}")
    check("the filter is the same", mark() == was != [], table())
    if kept:
        sh("nft", "delete", "table", "bridge", "oxhive_net", ns=NODE, fine=True)
        check("no other program deletes it", mark() == was)
    else:
        # What the counters say moves all the time.
        rules = lambda: re.sub(r"packets \d+ bytes \d+", "", table())
        whole = rules()
        sh("nft", "flush", "table", "bridge", "oxhive_net", ns=NODE)
        until("the rules come back when only they are deleted", lambda: rules() == whole, 5)
    # Another process changes the networks: it is let to, and the service has it again afterwards.
    DECLARED["rules"][0]["services"].append("tcp/5433")
    open(f"{DIR}/net.json", "w").write(json.dumps(DECLARED))
    n, _ = spell("another process changes the networks", apply)
    check("the change is made and lets nothing else through", n == 0 and mark() != was, table())
    if kept:
        until("it belongs to the service again", owned)
        for i in range(20):
            DECLARED["rules"][0]["services"][-1] = f"tcp/{5434 + i}"
            open(f"{DIR}/net.json", "w").write(json.dumps(DECLARED))
            apply()
            if not until("it belongs to the service again", owned):
                break
            # At another moment of the service each time.
            time.sleep(i * 0.013)
        check("another process can always change them", f"{5434 + 19}" in table())
    was = mark()

    n, _ = spell("the service is killed", lambda: p.send_signal(signal.SIGKILL))
    p.wait()
    check("nothing gets through without the service", n == 0 and mark() == was)
    n, _ = spell("it starts again", lambda: globals().update(p=serve()), 3)
    check("nor when it starts again", n == 0 and mark() == was and owned() == kept, open(LOG).read()[-800:])
    n, _ = spell("the service ends", lambda: (p.send_signal(signal.SIGINT), p.wait()))
    check("nor when it ends", n == 0 and mark() == was, open(LOG).read()[-800:])
    check("it is left as every version writes it", "flags" not in table().splitlines()[1], table())
    old = "".join(f"add table {f} oxhive_net\ndelete table {f} oxhive_net\n" for f in ("bridge", "inet"))
    r = subprocess.run(["ip", "netns", "exec", NODE, "nft", "-c", "-f", "-"], input=old, capture_output=True, text=True)
    check("an earlier version can change it", r.returncode == 0, r.stderr)
    for _ in range(3):
        n, _ = spell("it is started and ended", lambda: (globals().update(p=serve()), time.sleep(1.5), p.send_signal(signal.SIGINT), p.wait()))
        check("nothing gets through", n == 0 and mark() == was)
    before = os.path.getsize(SPOKE)
    time.sleep(0.5)
    talk = open(SPOKE).read().split()
    check("the connection went on through all of it", os.path.getsize(SPOKE) > before and float(talk[-1]) < 1, talk[-1:])
    say(f"       its slowest answer took {talk[-1]} s")
except Exception as e:
    check("the test itself", False, repr(e))
finally:
    for p in running:
        p.kill()
        p.wait()
    print(open(LOG).read()[-3000:])
    for n in (NODE, WEB, DB):
        sh("ip", "netns", "del", n, fine=True)
    shutil.rmtree(DIR, ignore_errors=True)
sys.exit(f"{len(failures)} failed: {failures}" if failures else 0)
