#!/usr/bin/env python3
"""Our client of NBD with the replicated store at the other side: python3 nbd-store.py OXHIVE_STORE OXHIVE_IO

1. What the store answered is there after its three nodes die at once with nothing flushed: that is what `safe-answers=on` counts on. Here the nodes die and
   not their computers; that it is on the drive and not only in the memory of the system is proved by drive_cache.py of that crate.
2. A disk has one writer. The client loses its server, another node takes the disk and writes, and the first server comes back: the client, with writes that no
   flush covered and with none, has to be refused and to write nothing over the other."""
import hashlib, json, os, socket, subprocess as sp, sys, tempfile, time

STORE, IO = map(os.path.abspath, sys.argv[1:3])
ROOT, PORT = tempfile.mkdtemp(prefix="nbd-store-"), 21000
procs, bad = {}, []


def start(n):
    log = open(f"{ROOT}/n{n}.log", "a")
    procs[n] = sp.Popen([STORE, "--data", f"{ROOT}/n{n}", "--listen", "127.0.0.1:0", "--nodes", f"127.0.0.1:{PORT + n}"], stdout=log, stderr=log)


def kill(n):
    procs[n].kill()
    procs[n].wait()


def ask(n, q):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(60)
    s.connect(f"{ROOT}/n{n}/store/control.sock")
    s.sendall(json.dumps(q).encode() + b"\n")
    d = b""
    while b := s.recv(1 << 16):
        d += b
    r = json.loads(d)
    if "Err" in r:
        raise OSError(r["Err"]["message"])
    return r["Ok"]


def insist(what, f, limit=90):
    end = time.time() + limit
    while True:
        try:
            return f()
        except (OSError, ValueError) as e:
            if time.time() > end:
                raise SystemExit(f"too long waiting for {what}: {e}")
            time.sleep(.2)


def prepare():
    members = []
    for n in (1, 2, 3):
        d = f"{ROOT}/n{n}"
        os.makedirs(d + "/space")
        make = ["openssl", "req", "-x509", "-newkey", "ed25519", "-nodes", "-keyout", d + "/k", "-out", d + "/c", "-subj", "/CN=oxhive-node"]
        sp.run(make, check=True, stderr=sp.DEVNULL)
        with open(d + "/node.pem", "w") as f:
            f.write(open(d + "/c").read() + open(d + "/k").read())
        der = sp.run(["openssl", "x509", "-in", d + "/c", "-outform", "der"], check=True, stdout=sp.PIPE).stdout
        members.append(dict(slot=n, fingerprint=hashlib.sha256(der).hexdigest(), name=f"n{n}", address=f"127.0.0.1:{PORT + n}", witness=False, replaced=False))
    for n in (1, 2, 3):
        with open(f"{ROOT}/n{n}/nodes.json", "w") as f:
            json.dump([dict(name=m["name"], fingerprint=m["fingerprint"]) for m in members], f)
        start(n)
    for n in (1, 2, 3):
        insist("the service", lambda: ask(n, {"status": {}}))
        pool = dict(id="p1", name="safe", rev=1, members=members, failures=1)
        ask(n, {"join": {"share": {"pool": pool, "folder": f"{ROOT}/n{n}/space", "capacity_mib": 1024}}})


def disk():
    return insist("a new disk", lambda: ask(1, {"create": dict(pool="p1", label="x", size_gib=1, copies=3, failures=1)}))["id"]


def take(n, id, session):
    insist("the disk", lambda: ask(n, {"open": dict(disk=id, session=session, guard=None, force=True)}))


class Io:
    """The program, which is told one order at a time."""

    def __init__(self, n, id, session, options):
        where = f"driver=raw,file.driver=nbd,file.server.type=unix,file.server.path={ROOT}/n{n}/store/disks/p1/{id:012x}.nbd,file.export={session}"
        self.p = sp.Popen([IO, "-t", "writeback", "--image-opts", where + options], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.STDOUT, text=True, bufsize=1)

    def tell(self, *orders):
        for o in orders:
            self.p.stdin.write(o + "\n")
        self.p.stdin.flush()

    def end(self):
        try:
            return self.p.communicate("quit\n", timeout=120)[0]
        except sp.TimeoutExpired:
            self.p.kill()
            return "IT HANGS\n" + self.p.communicate()[0]


def one(n, id, session, options, *orders):
    io = Io(n, id, session, options)
    io.tell(*orders)
    return io.end()


def see(what, good, said):
    print(("as it should: " if good else "##### ") + what, flush=True)
    if not good:
        bad.append(what)
        print(said)


wrote = lambda said: said.count("wrote ")
right = lambda said, n: said.count("read ") == n and "failed" not in said and "error" not in said.lower()
prepare()

# 1
d = disk()
take(1, d, "s")
io = Io(1, d, "s", ",file.reconnect-delay=60,file.safe-answers=on")
io.tell(*[f"write -P {i + 1} {i * 5}M 64k" for i in range(40)], "flush", *[f"write -P {i + 101} {i * 5}M 64k" for i in range(40)])
# There is an answer for each one before they die.
said, seen = "", 0
while seen < 80 and (line := io.p.stdout.readline()):
    said += line
    seen += "wrote " in line
for n in (1, 2, 3):
    kill(n)
for n in (1, 2, 3):
    start(n)
take(1, d, "s")
io.tell("write -P 9 300M 64k", "flush", *[f"read -P {i + 101} {i * 5}M 64k" for i in range(40)], "read -P 9 300M 64k")
said += io.end()
see("what was answered is there after the nodes die, and the client goes on", seen == 80 and right(said, 41), said)
said = one(1, d, "s", "", *[f"read -P {i + 101} {i * 5}M 64k" for i in range(40)])
see("and for whoever comes afterwards", right(said, 40), said)

# 2
WAYS = (
    (",file.reconnect-delay=15", "with writes that no flush covered"),
    (",file.reconnect-delay=15,file.safe-answers=on", "with nothing pending"),
    ("", "without waiting for it"),
)
for options, what in WAYS:
    for dies in (True, False):
        d = disk()
        take(1, d, "a")
        io = Io(1, d, "a", options)
        io.tell("write -P 1 0 64k", "flush", "write -P 2 0 64k", "write -P 3 1M 64k")
        said, seen = "", 0
        while seen < 3 and (line := io.p.stdout.readline()):
            said += line
            seen += "wrote " in line
        if dies:
            kill(1)
        take(2, d, "b")
        other = one(2, d, "b", "", "write -P 7 0 64k", "write -P 7 1M 64k", "flush")
        if dies:
            start(1)
            insist("the service", lambda: ask(1, {"status": {}}))
        io.tell("write -P 4 2M 64k", "flush", "write -P 5 0 64k", "flush")
        said += io.end()
        after = one(2, d, "b", "", "read -P 7 0 64k", "read -P 7 1M 64k", "read -P 0 2M 64k")
        name = f"another node has the disk, {what}, and the first {'died and came back' if dies else 'was alive'}"
        see(name, seen == 3 and wrote(other) == 2 and wrote(said) == 3 and right(after, 3), "\n--\n".join((said, other, after)))

for p in procs.values():
    p.kill()
print(f"{len(bad)} went wrong")
sys.exit(bool(bad))
