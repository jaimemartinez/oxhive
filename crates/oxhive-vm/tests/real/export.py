#!/usr/bin/env python3
"""A real export: a small Linux goes on writing while its machine leaves, and others read what arrived.

    small-guest.sh KERNEL MODULE... guest.iso        (in tests/tools)
    python3 crates/oxhive-vm/tests/real/export.py target/debug/oxhive-vm guest.iso OUTPUT_FOLDER

It needs KVM. What it exports stays in the output folder, to be opened with other programs. Everything
else is deleted at the end. With `--drive` it also fills a small drive, which it mounts with sudo: only
for a machine that is thrown away afterwards, and it refuses that without CI=true.
"""
import hashlib, http.client, json, os, re, secrets, shutil, socket, subprocess, sys, tarfile, tempfile, threading, time
import xml.dom.minidom

BIN, ISO, OUT = map(os.path.abspath, sys.argv[1:4])
DRIVE = "--drive" in sys.argv
if DRIVE and os.environ.get("CI") != "true":
    sys.exit("--drive mounts a drive with sudo: only for a machine that is thrown away afterwards")
ROOT = tempfile.mkdtemp(prefix="oxhive-export-")
DATA, BEGAN, failures = f"{ROOT}/small/data", time.time(), []
MIB, DISKS = 1 << 20, ["traveller-disk1.vmdk", "traveller-disk2.vmdk"]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORT, SHELL = free_port(), free_port()


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, detail if not good else "")
    if not good:
        failures.append(what)


def run(*cmd, **more):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(cmd[:5])} ended with {r.returncode}:\n{r.stdout[-2000:]}")
    return r.stdout


def until(what, f, secs=120):
    end = time.time() + secs
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except OSError:
            pass
        time.sleep(0.2)
    raise SystemExit(f"never: {what}")


cookie = ""


def ask(method, path, body=None, raw=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
    c.request(method, f"/api{path}", raw if raw is not None else None if body is None else json.dumps(body), {"content-type": "application/octet-stream" if raw is not None else "application/json", "x-oxhive": "1", "cookie": cookie})
    return c.getresponse()


def call(method, path, body=None, raw=None):
    r = ask(method, path, body, raw)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise SystemExit(f"{method} {path}: {r.status} {t}")
    return json.loads(t) if t else None


def end_of(task):
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 600)
    return t["state"], t.get("message") or ""


def do(method, path, body=None, raw=None):
    state, message = end_of(call(method, path, body, raw)["task"])
    if state != "ok":
        raise SystemExit(f"{method} {path}: {message}")
    return message


def machine(id=100):
    return next(v for v in call("GET", "/vms") if v["id"] == id)


def guest(line, secs=120):
    """What the shell inside answers."""
    with socket.create_connection(("127.0.0.1", SHELL), timeout=secs) as s:
        s.sendall(f"{line}; echo done-$?-\n".encode())
        got = b""
        while not (m := re.search(rb"done-(\d+)-", got)):
            piece = s.recv(65536)
            if not piece:
                raise OSError("the guest hung up")
            got += piece
    if m[1] != b"0":
        raise SystemExit(f"in the guest, {line}: {got.decode(errors='replace')}")
    return got[: m.start()].decode().strip()


def export(**what):
    """Until it can be fetched."""
    task = call("POST", "/vms/100/export", what)["task"]
    until("the export is ready", lambda: (machine()["export"] or {}).get("stage") == "ready" or call("GET", f"/tasks/{task}")["state"] != "running", 300)
    return task


def fetch(to):
    r = ask("GET", "/vms/100/export/file")
    if r.status != 200:
        raise SystemExit(f"{r.status} {r.read()}")
    size, name = int(r.getheader("content-length")), re.search('filename="([^"]+)"', r.getheader("content-disposition"))[1]
    whole = hashlib.sha256()
    with open(f"{to}/{name}", "wb") as f:
        while piece := r.read(MIB):
            whole.update(piece)
            f.write(piece)
    if os.path.getsize(f"{to}/{name}") != size:
        raise http.client.IncompleteRead(b"")
    return f"{to}/{name}", whole.hexdigest()


def sum_of(path, size=None):
    h, left = hashlib.sha256(), size if size is not None else os.path.getsize(path)
    with open(path, "rb") as f:
        while left and (b := f.read(min(left, MIB))):
            h.update(b)
            left -= len(b)
    return h.hexdigest()


def start_of(image, kind, size):
    run("qemu-img", "convert", "-f", kind, "-O", "raw", image, f"{ROOT}/x.raw")
    s = sum_of(f"{ROOT}/x.raw", size)
    os.remove(f"{ROOT}/x.raw")
    return s


def open_ova(path, wanted, stored):
    """Read by nobody of ours: the tar of Python, its sums, its XML, and the disks by QEMU."""
    into = tempfile.mkdtemp(dir=ROOT)
    with tarfile.open(path) as t:
        names = t.getnames()
        check("the archive has what it should, in order", names == (["traveller.ovf", *DISKS, "traveller.mf"] if stored else ["traveller.ovf", "traveller.mf", *DISKS]), names)
        t.extractall(into, filter="data")
    lines = dict(re.findall(r"SHA1\(([^)]+)\)= ([0-9a-f]{40})\n", open(f"{into}/traveller.mf").read()))
    real = {n: hashlib.file_digest(open(f"{into}/{n}", "rb"), "sha1").hexdigest() for n in names if not n.endswith(".mf")}
    check("its manifest says the sums of all", lines == real, (lines, real))
    xml.dom.minidom.parse(f"{into}/traveller.ovf")
    for n in DISKS:
        run("qemu-img", "check", "-f", "vmdk", f"{into}/{n}")
    check("the first disk is as when it was asked", start_of(f"{into}/{DISKS[0]}", "vmdk", 40 * MIB) == wanted)
    shutil.rmtree(into)


def trial():
    global cookie
    os.makedirs(OUT, exist_ok=True)
    os.mkdir(f"{ROOT}/small")
    if DRIVE:
        run("truncate", "-s", "3G", f"{ROOT}/small.img")
        run("mkfs.ext4", "-q", "-F", f"{ROOT}/small.img")
        run("sudo", "-n", "mount", "-o", "loop", f"{ROOT}/small.img", f"{ROOT}/small")
        run("sudo", "-n", "chown", f"{os.getuid()}:{os.getgid()}", f"{ROOT}/small")
    secret = secrets.token_hex(12)
    run(BIN, "--data", DATA, "passwd", input=secret + "\n")
    log = open(f"{ROOT}/log", "w")
    server = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}"], stdout=log, stderr=log)
    try:
        until("it answers", lambda: ask("GET", "/login/directory").status == 200)
        r = ask("POST", "/login", {"user": "admin", "password": secret})
        cookie = r.getheader("set-cookie").split(";")[0]
        with open(ISO, "rb") as f:
            call("PUT", "/isos/guest.iso", raw=f.read())
        do("POST", "/vms", {"id": 100, "settings": {"name": "traveller", "cores": 2, "memory_mib": 512, "iso": "guest.iso", "boot": "cdrom", "networks": [{"mode": "user", "forwards": [{"host": SHELL, "guest": 7000}]}]}, "disks": [{"size_gib": 1}, {"size_gib": 1, "bus": "sata"}]})
        do("POST", "/vms/100/power/start")
        # A minute or two from its disc, when this node is a machine itself.
        until("the guest answers", lambda: guest("echo hello") == "hello", 400)
        say("the guest runs:", guest("uname -r"), "disks:", guest("cat /proc/partitions | grep -v loop | tr '\\n' ' '"))
        fill = "dd if=/dev/urandom of=/dev/vda bs=1M count=40 conv=fsync 2>/dev/null"
        first = "dd if=/dev/vda bs=1M count=40 iflag=direct 2>/dev/null | sha256sum | cut -c1-64"
        journeys(fill, first)
        if DRIVE:
            full_drive(fill, first)
        else:
            say("NOT TRIED: a full drive, which needs --drive")
    finally:
        try:
            if any(v["status"] != "stopped" for v in call("GET", "/vms")):
                do("POST", "/vms/100/power/stop")
        except (SystemExit, OSError) as e:
            say("could not stop the machine:", e)
        server.terminate()
        server.wait(60)
        log.close()
        if failures:
            say(open(f"{ROOT}/log").read()[-3000:])


def journeys(fill, first):
    left = call("GET", "/vms/100/export")["left_behind"]
    say("\n         - ".join(["said before:", *left["ova"]]))
    for how in [{"format": "ova"}, {"format": "ova", "uncompressed": True}]:
        guest(fill)
        wanted, began = guest(first), time.time()
        task = export(**how)
        ready = time.time() - began
        # It overwrites everything while the file is made.
        writer = threading.Thread(target=guest, args=(f"{fill}; {fill}; {fill}",))
        writer.start()
        path, whole = fetch(OUT)
        writer.join()
        state, message = end_of(task)
        say(f"{how}: ready in {ready:.1f} s, {os.path.getsize(path) / MIB:.1f} MiB;", message)
        check("the sum that it says is the one of what arrived", state == "ok" and whole in message, message)
        check("the guest changed its disk meanwhile", guest(first) != wanted)
        stored = "uncompressed" in how
        open_ova(path, wanted, stored)
        os.rename(path, path.replace(".ova", "-stored.ova" if stored else "-compressed.ova"))
    for how in [{"format": "qcow2"}, {"format": "raw", "disk": 0}]:
        wanted = guest(first)
        task = export(**how)
        path, whole = fetch(ROOT)
        check(f"{how} arrives whole", end_of(task)[0] == "ok")
        if path.endswith(".tar"):
            with tarfile.open(path) as t:
                t.extractall(f"{ROOT}/disks", filter="data")
            say(run("sha256sum", "-c", "SHA256SUMS", cwd=f"{ROOT}/disks").replace("\n", " "))
            run("qemu-img", "check", f"{ROOT}/disks/traveller-disk1.qcow2")
            check("qcow2 as it was", start_of(f"{ROOT}/disks/traveller-disk1.qcow2", "qcow2", 40 * MIB) == wanted)
        else:
            check("raw as it was", sum_of(path, 40 * MIB) == wanted)
        os.remove(path)

    # Cut in the middle, and asked for again.
    task = export(format="ova", uncompressed=True)
    r = ask("GET", "/vms/100/export/file")
    r.read(5 * MIB)
    r.close()
    until("it can be fetched again", lambda: machine()["export"]["stage"] == "ready", 30)
    path, whole = fetch(ROOT)
    state, message = end_of(task)
    check("cut in the middle, the second time it arrives whole", state == "ok" and whole in message, message)

    # And ours reads it too.
    with open(path, "rb") as f:
        call("PUT", "/imports/back.ova", raw=f.read())
    do("POST", "/imports/back.ova", {"id": 101})
    back = machine(101)
    check("it comes back as it left", (back["settings"]["name"], back["settings"]["cores"], back["settings"]["memory_mib"], [d["size_gib"] for d in back["disks"]]) == ("traveller", 2, 512, [1, 1]), back["settings"])
    do("DELETE", "/vms/101")
    os.remove(path)


def full_drive(fill, first):
    """No room to set aside what the guest overwrites: the export ends, the guest does not notice."""
    guest("dd if=/dev/urandom of=/dev/vda bs=1M count=600 conv=fsync 2>/dev/null", 300)
    task = export(format="raw", disk=0)
    room = os.statvfs(DATA)
    run("fallocate", "-l", str(max(1, room.f_bavail * room.f_frsize - 100 * MIB)), f"{DATA}/filler")
    guest("dd if=/dev/urandom of=/dev/vda bs=1M count=600 conv=fsync 2>/dev/null", 300)
    wanted = guest(first)
    os.remove(f"{DATA}/filler")
    try:
        fetch(ROOT)
        whole = True
    except (OSError, http.client.HTTPException, SystemExit) as e:
        whole = False
        say("whoever fetches it sees:", repr(e)[:200])
    state, message = end_of(task)
    check("with the drive full it never looks whole", not whole and state == "error", message)
    say("it says:", message)
    check("the guest goes on and lost nothing", guest(f"{first}") == wanted and machine()["status"] == "running", machine()["status"])
    task = export(format="raw", disk=0)
    path, _ = fetch(ROOT)
    check("with room again it works", end_of(task)[0] == "ok" and sum_of(path, 40 * MIB) == wanted)


try:
    trial()
finally:
    if DRIVE:
        subprocess.run(["sudo", "-n", "umount", f"{ROOT}/small"])
    shutil.rmtree(ROOT, ignore_errors=True)
say(f"{len(failures)} failures", failures)
sys.exit(bool(failures))
