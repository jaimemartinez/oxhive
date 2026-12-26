#!/usr/bin/env python3
"""Three nodes lose power at once, and with it what their drive had accepted but not flushed.

    cargo build --release -p oxhive-store
    sudo python3 crates/oxhive-store/tests/real/drive_cache.py target/release/oxhive-store [CUTS] [SECONDS]

The folders of the nodes are on a dm-log-writes device, which records each write only when a flush
or FUA makes it durable. While a client writes, what has been confirmed so far is noted in that same
record. Then the drive is rebuilt as it was at random points of it, the nodes start from there, and
each block must have at least what had been confirmed.

Two controls, that have to find something, or this proves nothing. They end with 0 if they do:
LATE=1 is a drive that lies: it says that it has kept things a second before it does. The nodes have to start and answer, and
in some cut a block that was confirmed has to be missing.
NOSYNC=1 makes fsync do nothing in the service. What is left on the drive is in no order, and the nodes may say that it is damaged
and refuse, which is also right: why each one does not start is told apart from a block that is missing.
Needs root, dmsetup, the modules dm-log-writes and ext4, openssl, and cc for NOSYNC."""
import ctypes, hashlib, json, os, random, shutil, signal, socket, struct, subprocess as sp, sys, tempfile, threading, time

BIN, CUTS, SECONDS = os.path.abspath(sys.argv[1]), int((sys.argv[2:] + [30])[0]), float((sys.argv[3:] + [15])[0])
BLOCK, WORKERS, EACH, SECTOR = 4096, 4, 256, 512
ROOT = tempfile.mkdtemp(prefix="oxhive-store-cache-", dir=os.environ.get("TMPDIR", "/tmp"))
NAME, MNT = os.path.basename(ROOT), ROOT + "/m"
seed = int(os.environ.get("SEED", random.randrange(1 << 32)))
dice = random.Random(seed)
sh = lambda *a, **k: sp.run([str(x) for x in a], check=True, stdout=sp.PIPE, text=True, **k).stdout.strip()
env = dict(os.environ)
procs, loops = [], []
# Two of these at once do not meet.
PORT = 20000 + os.getpid() % 3000 * 4

def start():
    for n in (1, 2, 3):
        log = open(f"{ROOT}/n{n}.log", "a")
        procs.append(sp.Popen([BIN, "--data", f"{MNT}/n{n}", "--listen", "127.0.0.1:0", "--nodes", f"127.0.0.1:{PORT + n}"], stdout=log, stderr=log, env=env))

def stop():
    for p in procs: p.kill()
    for p in procs: p.wait()
    procs.clear()

def ask(n, q):
    s = socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect(f"{MNT}/n{n}/store/control.sock"); s.sendall(json.dumps(q).encode() + b"\n"); d = b""
    while b := s.recv(1 << 16): d += b
    r = json.loads(d)
    if "Err" in r: raise OSError(r["Err"]["message"])
    return r["Ok"]

def insist(what, f, limit=90):
    end = time.time() + limit
    while True:
        try: return f()
        except (OSError, ValueError, AssertionError) as e:
            if time.time() > end: raise SystemExit(f"too long waiting for {what}: {e}")
            time.sleep(.1)

class Client:
    def __init__(self, n, disk, session):
        self.s = s = socket.socket(socket.AF_UNIX); s.settimeout(90); s.connect(f"{MNT}/n{n}/store/disks/p1/{disk:012x}.nbd")
        assert self.get(18)[:16] == b"NBDMAGICIHAVEOPT"
        name = session.encode()
        s.sendall(struct.pack(">I8sIII", 3, b"IHAVEOPT", 7, len(name) + 6, len(name)) + name + b"\0\0")
        while True:
            _, _, kind, size = struct.unpack(">QIII", self.get(20)); data = self.get(size)
            if kind == 1: return
            if kind != 3: raise OSError(data)
    def get(self, n):
        d = b""
        while len(d) < n:
            b = self.s.recv(n - len(d))
            if not b: raise OSError("the connection ended")
            d += b
        return d
    def ask(self, kind, block, count, data=b""):
        self.s.sendall(struct.pack(">IHHQQI", 0x25609513, 0, kind, 7, block * BLOCK, count * BLOCK) + data)
        error, = struct.unpack(">4xI8x", self.get(16))
        if error: raise OSError(f"error {error}")
        return self.get(count * BLOCK) if kind == 0 else b""

# Spread over all the parts of the disk.
place = lambda w, i: w * 20011 + i
content = lambda b, v: struct.pack("<QQ", b, v) * (BLOCK // 16) if v else bytes(BLOCK)

def prepare():
    members = []
    for n in (1, 2, 3):
        d = f"{MNT}/n{n}"; os.makedirs(d + "/space")
        sp.run(["openssl", "req", "-x509", "-newkey", "ed25519", "-nodes", "-keyout", d + "/k", "-out", d + "/c", "-subj", "/CN=oxhive-node"], check=True, stderr=sp.DEVNULL)
        with open(d + "/node.pem", "w") as f: f.write(open(d + "/c").read() + open(d + "/k").read())
        der = sp.run(["openssl", "x509", "-in", d + "/c", "-outform", "der"], check=True, stdout=sp.PIPE).stdout
        members.append(dict(slot=n, fingerprint=hashlib.sha256(der).hexdigest(), name=f"n{n}", address=f"127.0.0.1:{PORT + n}", witness=False, replaced=False))
    for n in (1, 2, 3):
        with open(f"{MNT}/n{n}/nodes.json", "w") as f: json.dump([dict(name=m["name"], fingerprint=m["fingerprint"]) for m in members], f)
    os.sync()
    start()
    for n in (1, 2, 3):
        insist("the service", lambda: ask(n, {"status": {}}))
        ask(n, {"join": {"share": {"pool": dict(id="p1", name="safe", rev=1, members=members, failures=1), "folder": f"{MNT}/n{n}/space", "capacity_mib": 1024}}})
    # What it answers is already on the drives, so nothing else is flushed from here on.
    return insist("the disk", lambda: ask(1, {"create": dict(pool="p1", label="x", size_gib=1, copies=3, failures=1)}))["id"]

def write(disk, seconds):
    """The confirmed versions of each block, for each mark in the record."""
    insist("the disk", lambda: ask(1, {"open": dict(disk=disk, session="s", guard=None, force=True)}))
    confirmed, marks, lock, end, count, broken = {}, [], threading.Lock(), time.time() + seconds, [0], []
    def work(w):
        try:
            c, r = Client(1, disk, "s"), random.Random(seed + w)
            while time.time() < end:
                n = 1 + r.randrange(24); at = r.randrange(EACH - n)
                with lock: count[0] += 1; v = count[0]
                c.ask(1, place(w, at), n, b"".join(content(place(w, at + i), v) for i in range(n)))
                with lock:
                    for i in range(n): confirmed[place(w, at + i)] = v
        except Exception as e: broken.append(e)
    all = [threading.Thread(target=work, args=(w,)) for w in range(WORKERS)]
    for t in all: t.start()
    while any(t.is_alive() for t in all):
        with lock: marks.append(dict(confirmed))
        sh("dmsetup", "message", NAME, 0, "mark", f"m{len(marks) - 1}")
        time.sleep(.05)
    if broken: raise SystemExit(f"the client failed: {broken}")
    return marks, count[0]

def entries(path):
    """Position, sectors, flags and place of the data of each entry, and the text of the marks."""
    with open(path, "rb") as f:
        magic, version, n, size = struct.unpack("<QQQI", f.read(28))
        assert magic == 0x6a736677736872 and version == 1, "not a record of dm-log-writes"
        at, out = size, []
        for _ in range(n):
            f.seek(at); sector, sectors, flags, length = struct.unpack("<QQQQ", f.read(32))
            text = f.read(length).decode() if flags & 8 else None
            # Sectors are of 512 bytes, whatever the drive has.
            out.append((sector * SECTOR, sectors * SECTOR, flags, at + size, text))
            at += size + (0 if flags & (4 | 8) else sectors * SECTOR)
    return out

def replay(log, image, some):
    with open(log, "rb") as f, open(image, "r+b") as o:
        for at, size, flags, data, _ in some:
            if flags & 8 or not size: continue
            if flags & 4:
                # FALLOC_FL_KEEP_SIZE | FALLOC_FL_PUNCH_HOLE
                assert ctypes.CDLL(None, use_errno=True).fallocate64(o.fileno(), 3, ctypes.c_long(at), ctypes.c_long(size)) == 0
                continue
            f.seek(data); o.seek(at); o.write(f.read(size))

def reasons():
    """Why the nodes do not serve, in their own words."""
    out = []
    for n in (1, 2, 3):
        try: said = [x["problem"] for l in ask(n, {"status": {}}) for x in l["nodes"] if x["slot"] == l["me"]]
        except Exception as e: said = f"it does not answer: {e}"
        with open(f"{ROOT}/n{n}.log") as f: f.seek(told.get(n, 0)); log = f.read().split("\n")
        out.append(f"n{n}: {said}; its log ends with {[l for l in log if l][-3:]}")
    return " | ".join(out)

told = {}

def check(disk, k, floor, last):
    for n in (1, 2, 3): told[n] = os.path.getsize(f"{ROOT}/n{n}.log")
    start()
    n, session, t = 1 + k % 3, f"cut{k}", time.time()
    insist("enough nodes", lambda: ask(n, {"open": dict(disk=disk, session=session, guard=None, force=True)}), 40)
    took, c, wrong = time.time() - t, Client(n, disk, session), []
    for w in range(WORKERS):
        d = c.ask(0, place(w, 0), EACH)
        for i in range(EACH):
            b, got = place(w, i), d[i * BLOCK:(i + 1) * BLOCK]
            v = struct.unpack_from("<Q", got, 8)[0]
            if got != content(b, v) or not floor.get(b, 0) <= v <= last: wrong.append(f"block {b} has {v if got == content(b, v) else 'damage'} and {floor.get(b, 0)} was confirmed")
    stop()
    return took, wrong

def mount(dev):
    sh("mount", "-t", "ext4", dev, MNT)

def loop(path):
    d = sh("losetup", "--find", "--show", path); loops.append(d); return d

def unloop(d):
    sh("losetup", "-d", d); loops.remove(d)

def clean():
    stop()
    for _ in range(50):
        if not os.path.ismount(MNT) or sp.run(["umount", MNT], stderr=sp.DEVNULL).returncode == 0: break
        time.sleep(.2)
    sp.run(["dmsetup", "remove", NAME], stderr=sp.DEVNULL, stdout=sp.DEVNULL)
    for d in loops: sp.run(["losetup", "-d", d])

def main():
    print("seed", seed, "in", ROOT, flush=True)
    sh("modprobe", "dm-log-writes")
    if os.environ.get("NOSYNC"):
        with open(ROOT + "/n.c", "w") as f: f.write("int fsync(int f){return 0;} int fdatasync(int f){return 0;} int syncfs(int f){return 0;}")
        sh("cc", "-shared", "-fPIC", "-o", ROOT + "/n.so", ROOT + "/n.c")
    os.mkdir(MNT)
    for f, size in (("drive", 6), ("log", 16), ("now", 6)):
        with open(f"{ROOT}/{f}", "wb") as x: x.truncate(size << 30)
    drive, log = loop(ROOT + "/drive"), loop(ROOT + "/log")
    sh("dmsetup", "create", NAME, "--table", f"0 {(6 << 30) // SECTOR} log-writes {drive} {log}")
    sh("mkfs.ext4", "-q", f"/dev/mapper/{NAME}")
    mount(f"/dev/mapper/{NAME}")
    disk = prepare()
    if os.environ.get("NOSYNC"):
        # From here on, so that it is the contents of the disk that are missing.
        stop(); os.sync(); env["LD_PRELOAD"] = ROOT + "/n.so"; start()
    marks, last = write(disk, SECONDS)
    stop(); sh("umount", MNT); sh("dmsetup", "remove", NAME); unloop(drive); unloop(log); os.sync()
    all = entries(ROOT + "/log")
    first = next(i for i, e in enumerate(all) if e[4] == "m0")
    # Any point while it was being written, not only just after what was confirmed.
    end = next(i for i in reversed(range(len(all))) if all[i][4])
    points = sorted(dice.sample(range(first + 1, end + 2), min(CUTS, end + 1 - first)))
    print(f"{last} writes, {len(marks)} marks, {len(all)} entries in the record, {len(points)} cuts", flush=True)
    done, slowest, bad, refused = 0, 0, 0, 0
    env.pop("LD_PRELOAD", None)
    for k, p in enumerate(points):
        replay(ROOT + "/log", ROOT + "/now", all[done:p]); done = p
        m = int(next(e[4] for e in reversed(all[:p]) if e[4])[1:])
        if os.environ.get("LATE"): m = min(m + 20, len(marks) - 1)
        sh("cp", "--sparse=always", ROOT + "/now", ROOT + "/cut")
        d = loop(ROOT + "/cut")
        try:
            mount(d); took, wrong = check(disk, k, marks[m], last)
        except (Exception, SystemExit) as e: took, wrong = 0, [f"it does not start: {e} | {reasons()}"]; refused += 1; stop()
        sh("umount", MNT); unloop(d)
        slowest = max(slowest, took); bad += bool(wrong)
        print(f"cut {k} at entry {p}, mark {m}, {len(marks[m])} blocks confirmed: {'ok' if not wrong else f'{len(wrong)} WRONG, such as {wrong[0]}'}", flush=True)
    print(f"{len(points)} cuts, {last} writes, {bad - refused} cuts with confirmed data missing, {refused} where it does not start, the slowest disk was ready in {slowest * 1e3:.0f} ms")
    if os.environ.get("LATE"):
        good = bad > refused and not refused
        print("the control is good: the nodes start, and what is missing is seen" if good else "THE CONTROL PROVES NOTHING")
        return not good
    if os.environ.get("NOSYNC"):
        print("something is noticed without fsync" if bad else "THE CONTROL PROVES NOTHING")
        return not bad
    return bad

bad = 1
# Stopped by whoever launched it, it takes away its devices too.
signal.signal(signal.SIGTERM, lambda *_: sys.exit(2))
try: bad = main()
finally:
    clean()
    if bad and not os.environ.get("NOSYNC"): print(f"What was left is in {ROOT}")
    else: shutil.rmtree(ROOT, ignore_errors=True)
sys.exit(bad > 0)
