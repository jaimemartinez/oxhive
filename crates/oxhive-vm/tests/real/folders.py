#!/usr/bin/env python3
"""Folders of the node inside a small Linux, with the real virtiofsd and the unit of the package.

    small-guest.sh KERNEL virtiofs.ko guest.iso        (in tests/tools)
    CI=true python3 crates/oxhive-vm/tests/real/folders.py target/debug/oxhive-vm target/debug/oxhive-folders guest.iso [--load] [--silent] [--hours=N]

It needs KVM, the package virtiofsd and sudo. It installs a service and a user: only for a machine that is
thrown away afterwards, and it refuses to run without CI=true. `--load` takes thousands of files to a slow drive,
`--silent` has one that stops answering and one that fails, and `--hours` uses the folders all that time.
"""
import base64, http.client, json, os, pwd, re, secrets, shutil, socket, struct, subprocess, sys, tempfile, threading, time

if os.environ.get("CI") != "true":
    sys.exit("it installs a service with sudo: only for a machine that is thrown away afterwards")
BIN, HELPER, ISO = map(os.path.abspath, sys.argv[1:4])
REPO = os.path.abspath(f"{os.path.dirname(__file__)}/../../../..")
ROOT = tempfile.mkdtemp(prefix="oxhive-folders-")
DATA, SRV, BEGAN, failures = f"{ROOT}/data", "/srv/oxhive-trial", time.time(), []
os.environ["OXHIVE_CONFINEMENT"] = "required"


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
    return good


def sudo(*cmd, text=None, ok=False):
    r = subprocess.run(["sudo", "-n", *cmd], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, input=text)
    if r.returncode and not ok:
        raise SystemExit(f"{' '.join(cmd[:6])} ended with {r.returncode}:\n{r.stdout[-2000:]}")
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


def end_of(method, path, body=None):
    task = call(method, path, body)["task"]
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 300)
    return t["state"], t.get("message") or ""


def do(method, path, body=None):
    state, message = end_of(method, path, body)
    if state != "ok":
        raise SystemExit(f"{method} {path}: {message}")


def machine():
    return next(v for v in call("GET", "/vms") if v["id"] == 100)


def guest(line, secs=60):
    """What the shell inside answers, and how it ended."""
    with socket.create_connection(("127.0.0.1", SHELL), timeout=secs) as s:
        s.sendall(f"({line}) 2>&1; echo done-$?-\n".encode())
        got = b""
        while not (m := re.search(rb"done-(\d+)-", got)):
            piece = s.recv(65536)
            if not piece:
                raise OSError("the guest hung up")
            got += piece
    return int(m[1]), got[: m.start()].decode(errors="replace").strip()


def alive():
    return machine()["status"] == "running" and guest("echo hello") == (0, "hello")


def served():
    """The processes, by the folder that each one has."""
    out = {}
    for pid in subprocess.run(["pgrep", "-x", "virtiofsd"], stdout=subprocess.PIPE, text=True).stdout.split():
        seen = sudo("ls", f"/proc/{pid}/root/folder", ok=True).split()
        out["media" if "hello.txt" in seen else "in"] = pid
    return out


def give(*folders):
    return end_of("PUT", "/vms/100/folders", {"folders": [{"name": n, "write": w} for n, w in folders]})


def install():
    me = pwd.getpwuid(os.getuid()).pw_name
    sudo("adduser", "--system", "--group", "--home", "/nonexistent", "--no-create-home", "oxhive-folders")
    for d in ("media", "in", "closed"):
        sudo("mkdir", "-p", f"{SRV}/{d}")
    sudo("tee", f"{SRV}/media/hello.txt", text="from the node\n")
    sudo("tee", f"{SRV}/secret", text="not for the guest\n")
    sudo("ln", "-s", "../secret", f"{SRV}/media/out")
    sudo("ln", "-s", "/etc/passwd", f"{SRV}/media/absolute")
    sudo("chown", "oxhive-folders", f"{SRV}/in")
    sudo("chmod", "700", f"{SRV}/closed")
    text = f'user = "{me}"\n' + "".join(f'[[folders]]\nname = "{n}"\npath = "{SRV}/{n}"\nwrite = {w}\n' for n, w in [("media", "false"), ("in", "true"), ("closed", "false")])
    sudo("mkdir", "-p", "/etc/oxhive", "/usr/lib/oxhive")
    sudo("tee", "/etc/oxhive/folders.toml", text=text)
    sudo("install", "-m", "755", HELPER, "/usr/lib/oxhive/oxhive-folders")
    sudo("install", "-m", "644", f"{REPO}/packaging/systemd/oxhive-folders.service", "/etc/systemd/system/")
    sudo("systemctl", "daemon-reload")
    say(sudo("systemd-analyze", "verify", "/etc/systemd/system/oxhive-folders.service", ok=True).strip())
    say(sudo("/usr/lib/oxhive/oxhive-folders", "check").strip())
    sudo("systemctl", "start", "oxhive-folders")
    until("the service answers", lambda: os.path.exists("/run/oxhive-folders/vm.sock"), 20)


def talk(**question):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(40)
        s.connect("/run/oxhive-folders/vm.sock")
        s.sendall(json.dumps(question).encode() + b"\n")
        return json.loads(s.makefile().read())


def by_hand():
    """Each virtiofsd without QEMU, which only says that it could not. What failed below is seen with strace."""
    main = sudo("systemctl", "show", "-p", "MainPID", "--value", "oxhive-folders").strip()
    trace = subprocess.Popen(["sudo", "-n", "strace", "-f", "-s", "160", "-o", f"{ROOT}/trace", "-p", main], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)
    bad = len(failures)
    for name, write in (("media", False), ("in", True), ("in", False)):
        r = talk(op="open", name=name, write=write)
        opened = r.get("Ok")
        check(f"by hand, {name} is opened{' to write' if write else ''}", opened, r)
        if not opened:
            continue
        try:
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(20)
                s.connect(opened["socket"])
                # VHOST_USER_GET_FEATURES, version 1, without a body.
                s.sendall(struct.pack("<III", 1, 1, 0))
                kind, flags, size = struct.unpack("<III", s.recv(12, socket.MSG_WAITALL))
                has = struct.unpack("<Q", s.recv(8, socket.MSG_WAITALL))[0]
                check(f"by hand, {name} answers like virtiofsd", kind == 1 and size == 8 and has >> 32 & 1, (kind, flags, size, hex(has)))
                check(f"by hand, {name} works", "working" in json.dumps(talk(op="look", ids=[opened["id"]])), talk(op="look", ids=[opened["id"]]))
        except (OSError, struct.error) as e:
            check(f"by hand, {name} answers like virtiofsd", False, repr(e))
        talk(op="end", id=opened["id"])
    until("nothing is left of what was opened by hand", lambda: not served(), 20)
    sudo("pkill", "-INT", "-x", "strace", ok=True)
    trace.wait(20)
    if len(failures) > bad:
        # Only what the system refused, and how each one ended.
        lines = [l for l in sudo("cat", f"{ROOT}/trace").splitlines() if re.search(r" = -1 E(?!AGAIN|INTR)|\+\+\+|execve", l)]
        say("refused by the system:\n" + "\n".join(lines[-150:]))


def part(name, f):
    """One that fails does not hide those that come after."""
    say("--", name)
    try:
        f()
    except (SystemExit, OSError, KeyError, ValueError, StopIteration, subprocess.SubprocessError, http.client.HTTPException) as e:
        check(name, False, repr(e)[-1500:])


def trial():
    global cookie
    install()
    part("by hand", by_hand)
    secret = secrets.token_hex(12)
    subprocess.run([BIN, "--data", DATA, "passwd"], input=secret + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
    log = open(f"{ROOT}/log", "w")
    server = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}"], stdout=log, stderr=log)
    try:
        until("it answers", lambda: ask("GET", "/login/directory").status == 200)
        cookie = ask("POST", "/login", {"user": "admin", "password": secret}).getheader("set-cookie").split(";")[0]
        with open(ISO, "rb") as f:
            call("PUT", "/isos/guest.iso", raw=f.read())
        do("POST", "/vms", {"id": 100, "settings": {"name": "reader", "cores": 2, "memory_mib": 512, "iso": "guest.iso", "boot": "cdrom", "networks": [{"mode": "user", "forwards": [{"host": SHELL, "guest": 7000}]}]}, "disks": [{"size_gib": 1}]})
        walk()
    finally:
        try:
            if any(v["status"] != "stopped" for v in call("GET", "/vms")):
                do("POST", "/vms/100/power/stop")
        except (SystemExit, OSError) as e:
            say("could not stop the machine:", e)
        server.terminate()
        server.wait(60)
        log.close()
        if failures or sys.exc_info()[0]:
            say(open(f"{ROOT}/log").read()[-6000:])
        say(sudo("journalctl", "-u", "oxhive-folders", "--no-pager", ok=True))
        say("what the kernel says:", sudo("sh", "-c", "journalctl -k --no-pager | grep -iE 'seccomp|landlock|apparmor=.DENIED|audit.*(virtiofsd|qemu)' | tail -30", ok=True))


def both():
    """The machine running with its two folders, whatever happened before."""
    now = machine()
    if now["status"] == "running" and len(served()) == 2 and not now["folder_trouble"]:
        return
    if now["status"] != "stopped":
        do("POST", "/vms/100/power/stop")
    give(("media", False), ("in", True))
    up()
    for n in ("media", "in"):
        guest(f"mkdir -p /mnt/{n}; mount -t virtiofs {n} /mnt/{n}")


def up():
    do("POST", "/vms/100/power/start")
    until("the guest answers", lambda: guest("echo hello") == (0, "hello"))


def refused():
    seen = call("GET", "/vms/100/folders")
    check("the page is told what there is", [f["name"] for f in seen["folders"]] == ["media", "in", "closed"] and seen["missing"] is None, seen)
    state, why = give(("media", True))
    check("nobody writes where it is only to be read", state == "error", why)
    say("it says:", why)
    check("a folder without permission can be asked for", give(("closed", False))[0] == "ok")
    state, why = end_of("POST", "/vms/100/power/start")
    check("and then it does not start, and says who cannot open it", state == "error" and "oxhive-folders cannot open" in why, why)
    say("it says:", why)
    check("nothing is left of it", not served() and machine()["status"] == "stopped")


def inside():
    give(("media", False), ("in", True))
    up()
    say("the guest runs:", guest("uname -r")[1], "confinement:", machine()["confinement"])
    check("QEMU goes on as confined as always", (machine()["confinement"] or {}).get("level") == "full", machine()["confinement"])
    for n in ("media", "in"):
        check(f"{n} is mounted", (r := guest(f"mkdir -p /mnt/{n} && mount -t virtiofs {n} /mnt/{n}"))[0] == 0, r)
    check("it reads", (r := guest("cat /mnt/media/hello.txt")) == (0, "from the node"), r)
    check("it does not write where it is only to be read", (r := guest("echo x > /mnt/media/new"))[0] != 0 and "Read-only" in r[1], r)
    check("nor deletes", (r := guest("rm /mnt/media/hello.txt"))[0] != 0 and os.path.exists(f"{SRV}/media/hello.txt"), r)
    r = guest("dd if=/dev/urandom of=/mnt/in/big bs=1M count=64 2>/dev/null; sync; sha256sum < /mnt/in/big | cut -c1-64")
    check("it writes where it can, and it arrives whole", sudo("sha256sum", f"{SRV}/in/big")[:64] == r[1], r)
    check("what it writes is of the user of the folders", sudo("stat", "-c", "%U", f"{SRV}/in/big").strip() == "oxhive-folders")
    for link in ("out", "absolute"):
        r = guest(f"cat /mnt/media/{link}")
        check(f"the link {link} leads to nothing of the node", "not for the guest" not in r[1] and "root:" not in r[1], r)
    r = guest("ln -s /etc/shadow /mnt/in/s; mkdir /mnt/in/d; mv /mnt/in/s /mnt/in/d/; cat /mnt/in/d/s; ls /mnt/in/../..")
    check("nor one that the guest makes", "root:" not in r[1] and "secret" not in r[1], r)


def process():
    both()
    pids = served()
    check("there is one process for each folder", len(pids) == 2, pids)
    for name, pid in pids.items():
        status = dict(l.split(":\t", 1) for l in open(f"/proc/{pid}/status").read().splitlines() if ":\t" in l)
        uid = str(pwd.getpwnam("oxhive-folders").pw_uid)
        check(f"{name}: its user, without capabilities or a way to get them, and with a filter",
              status["Uid"].split() == [uid] * 4 and int(status["CapPrm"], 16) == 0 and status["NoNewPrivs"] == "1" and status["Seccomp"] == "2",
              {k: status[k] for k in ("Uid", "CapPrm", "CapEff", "NoNewPrivs", "Seccomp")})
        top = set(sudo("ls", f"/proc/{pid}/root/").split())
        check(f"{name}: nothing else of the node in view", top <= {"usr", "lib", "lib64", "lib32", "bin", "etc", "folder", "proc", "processes"} and sudo("ls", f"/proc/{pid}/root/etc").split() == ["ld.so.cache"], top)
        others = [p for p in sudo("ls", f"/proc/{pid}/root/proc/").split() if p not in ("self", "sys", pid)]
        check(f"{name}: of /proc, only itself and one number", not others and sudo("find", f"/proc/{pid}/root/proc/sys", "-type", "f").split() == [f"/proc/{pid}/root/proc/sys/fs/nr_open"], others)
        check(f"{name}: no network", sudo("readlink", f"/proc/{pid}/ns/net") != sudo("readlink", "/proc/1/ns/net"))
        say(name, "sees:", sorted(top), "mounts:", len(sudo("cat", f"/proc/{pid}/mounts").splitlines()))


def rest():
    both()
    settings = machine()["settings"]
    r = ask("PUT", "/vms/100", {**settings, "folders": [{"name": "closed", "write": False}]})
    text = r.read()
    check("they are not changed with the rest of the settings, and it is said at once", r.status == 400 and b"Folders of the node" in text and machine()["settings"]["folders"] == settings["folders"], text)
    check("a backup of it works", (r := end_of("POST", "/vms/100/backups", {}))[0] == "ok", r)


def restarted():
    both()
    pids = served()
    sudo("systemctl", "restart", "oxhive-folders")
    check("with the service restarted the folder goes on", guest("cat /mnt/media/hello.txt") == (0, "from the node") and served() == pids, served())


def stuck():
    both()
    pids = served()
    sudo("kill", "-STOP", pids["in"])
    began = time.time()
    until("it is said that it does not move", lambda: any("does not answer" in t for t in machine()["folder_trouble"]), 60)
    say(f"said after {time.time() - began:.0f} s:", machine()["folder_trouble"])
    check("with one stopped the machine goes on, and the other folder too", alive() and guest("cat /mnt/media/hello.txt")[0] == 0)
    sudo("kill", "-CONT", pids["in"])
    until("it is known that it moves again", lambda: not machine()["folder_trouble"], 60)
    check("and it works", guest("echo again > /mnt/in/again") == (0, "") and sudo("cat", f"{SRV}/in/again") == "again\n")


def killed():
    both()
    pids = served()
    guest("echo again > /mnt/in/again")
    sudo("kill", "-KILL", pids["in"])
    until("it is said that it ended", lambda: any("has ended" in t for t in machine()["folder_trouble"]), 60)
    say("it says:", machine()["folder_trouble"])
    check("with one killed the machine goes on, and the other folder too", alive() and guest("cat /mnt/media/hello.txt")[0] == 0)
    do("POST", "/vms/100/power/stop")
    until("the other one ends with its machine", lambda: not served(), 30)
    up()
    check("after starting again both are there, without anything to say", len(served()) == 2 and not machine()["folder_trouble"])
    check("and what was written", guest("mkdir -p /mnt/in; mount -t virtiofs in /mnt/in && cat /mnt/in/again") == (0, "again"))


def taken():
    both()
    check("taking them away waits for the next start", give()[0] == "ok" and (machine()["next"] or {}).get("folders") is None and machine()["settings"]["folders"])
    do("POST", "/vms/100/power/stop")
    up()
    check("and then there are none", guest("mount -t virtiofs media /mnt/media")[0] != 0 and not served())


def loaded():
    """Thousands of files, each one taken to a drive that is made slow. It works: nobody may say that it does not."""
    if machine()["status"] != "stopped":
        do("POST", "/vms/100/power/stop")
    sudo("sh", "-c", f"truncate -s 1G {ROOT}/slow && mkfs.ext4 -q -F {ROOT}/slow")
    drive = sudo("losetup", "-f", "--show", f"{ROOT}/slow").strip()
    sudo("mount", drive, f"{SRV}/in")
    try:
        sudo("chown", "oxhive-folders", f"{SRV}/in")
        # Of the service, and so of each virtiofsd: only for this drive.
        sudo("systemctl", "set-property", "--runtime", "oxhive-folders", f"IOWriteIOPSMax={drive} 60", f"IOWriteBandwidthMax={drive} 2M", f"IOReadIOPSMax={drive} 60")
        both()
        pid, answer, trouble, waits, looks, longest, since = served()["in"], [], [], 0, 0, 0, {}
        line = ("mkdir -p /mnt/in/many; (dd if=/dev/zero of=/mnt/in/one bs=1M count=60 conv=fsync 2>/dev/null) & "
                "i=0; while [ $i -lt 3000 ]; do dd if=/dev/zero of=/mnt/in/many/$i bs=4k count=1 conv=fsync 2>/dev/null || echo failed $i; i=$((i+1)); done; wait; ls /mnt/in/many | wc -l")
        t = threading.Thread(target=lambda: answer.append(guest(line, 1500)))
        began = time.time()
        t.start()
        asked = 0
        while t.is_alive():
            now = time.time()
            for task in os.listdir(f"/proc/{pid}/task"):
                try:
                    state = open(f"/proc/{pid}/task/{task}/stat").read().rsplit(")", 1)[1].split()[0]
                    steps = re.findall(r"ctxt_switches:\s+(\d+)", open(f"/proc/{pid}/task/{task}/status").read())
                except OSError:
                    continue
                looks += 1
                waits += state == "D"
                if state == "D":
                    longest = max(longest, now - since.setdefault((task, *steps), now))
            if now - asked > 1:
                asked = now
                trouble += machine()["folder_trouble"]
            time.sleep(0.05)
        say(f"{time.time() - began:.0f} s; a thread was waiting for the drive in {waits} of {looks} looks, and the longest without a step was {longest:.1f} s")
        check("the files arrive", answer and answer[0] == (0, "3000"), answer)
        check("the drive was really slow", waits > 100 and time.time() - began > 30, waits)
        check("and nobody says that it does not move", not trouble, sorted(set(trouble)))
        do("POST", "/vms/100/power/stop")
        until("its processes end", lambda: not served(), 60)
        check("they are in the drive", len(sudo("ls", f"{SRV}/in/many").split()) == 3000)
    finally:
        if machine()["status"] != "stopped":
            do("POST", "/vms/100/power/stop")
        sudo("systemctl", "revert", "oxhive-folders", ok=True)
        sudo("umount", f"{SRV}/in", ok=True)
        sudo("losetup", "-d", drive, ok=True)


class Drive:
    """A drive with a folder, which can stop answering, or fail, as when its cable is pulled."""

    def __enter__(self):
        if machine()["status"] != "stopped":
            do("POST", "/vms/100/power/stop")
        sudo("sh", "-c", f"truncate -s 1G {ROOT}/drive && mkfs.ext4 -q -F {ROOT}/drive")
        self.loop = sudo("losetup", "-f", "--show", f"{ROOT}/drive").strip()
        self.size = sudo("blockdev", "--getsz", self.loop).strip()
        sudo("dmsetup", "create", "oxhive-trial", "--table", f"0 {self.size} linear {self.loop} 0")
        sudo("mount", "/dev/mapper/oxhive-trial", f"{SRV}/in")
        sudo("chown", "oxhive-folders", f"{SRV}/in")
        return self

    def silent(self):
        sudo("dmsetup", "suspend", "--noflush", "--nolockfs", "oxhive-trial")

    def answers(self):
        sudo("dmsetup", "resume", "oxhive-trial")

    def fails(self):
        self.silent()
        sudo("dmsetup", "reload", "oxhive-trial", "--table", f"0 {self.size} error")
        self.answers()

    def __exit__(self, *_):
        sudo("dmsetup", "resume", "oxhive-trial", ok=True)
        try:
            if machine()["status"] != "stopped":
                do("POST", "/vms/100/power/stop")
        finally:
            sudo("umount", "-l", f"{SRV}/in", ok=True)
            sudo("dmsetup", "remove", "--retry", "oxhive-trial", ok=True)
            sudo("losetup", "-d", self.loop, ok=True)


def writes(answer, name):
    line = f"dd if=/dev/urandom of=/tmp/{name} bs=1M count=20 2>/dev/null; dd if=/tmp/{name} of=/mnt/in/{name} bs=1M conv=fsync 2>/dev/null && sha256sum < /tmp/{name} | cut -c1-64"

    def ask():
        try:
            answer.append(guest(line, 900))
        except OSError as e:
            answer.append((-1, repr(e)))
    t = threading.Thread(target=ask, daemon=True)
    t.start()
    return t


def silent():
    """The drive stops answering while the guest writes in it."""
    with Drive() as drive:
        both()
        guest("echo before > /mnt/in/before; sync")
        drive.silent()
        began, answer = time.time(), []
        t = writes(answer, "a")
        until("it is said that it does not move", lambda: any("does not answer" in x for x in machine()["folder_trouble"]), 90)
        say(f"said after {time.time() - began:.0f} s:", machine()["folder_trouble"])
        slowest, good = 0, True
        while good and time.time() - began < 90:
            asked = time.time()
            good = alive() and guest("cat /mnt/media/hello.txt") == (0, "from the node")
            slowest = max(slowest, time.time() - asked)
            time.sleep(1)
        check("meanwhile the machine goes on, and the other folder too", good and t.is_alive(), answer)
        check("and nobody waits for that drive", slowest < 5, f"{slowest:.1f} s")
        drive.answers()
        t.join(300)
        until("it is known that it moves again", lambda: not machine()["folder_trouble"], 90)
        check("when it answers again what was being written arrives whole", answer and answer[0][0] == 0 and sudo("sha256sum", f"{SRV}/in/a")[:64] == answer[0][1], answer)

        # Nobody can end a process that waits for a drive, not even root.
        drive.silent()
        writes([], "b")
        time.sleep(5)
        began = time.time()
        state, why = end_of("POST", "/vms/100/power/stop")
        say(f"asked to stop meanwhile: {state} after {time.time() - began:.0f} s.", why)
        check("the machine can be stopped meanwhile", state == "ok" and machine()["status"] == "stopped", (state, why, machine()["status"]))
        state, why = end_of("POST", "/vms/100/power/start")
        say(f"asked to start meanwhile: {state}.", why)
        drive.answers()
        if machine()["status"] != "stopped":
            do("POST", "/vms/100/power/stop")
        until("nothing is left of it", lambda: not served(), 90)
        both()
        check("and afterwards all works", guest("cat /mnt/in/before") == (0, "before") and not machine()["folder_trouble"], machine()["folder_trouble"])

        drive.fails()
        r = guest("dd if=/dev/zero of=/mnt/in/c bs=1M count=5 conv=fsync", 120)
        check("with one that fails the guest is told so", r[0] != 0, r)
        say("the guest is told:", r[1])
        check("and the machine goes on, with the other folder", alive() and guest("cat /mnt/media/hello.txt") == (0, "from the node"))


WORK = r"""
bad() { echo "$1 $(date)" >> /tmp/bad; }
# One of several that work at the same time, each one in its folder.
many() {
  n=0
  while [ ! -e /tmp/stop ]; do
    d=/mnt/in/w$1/$n; mkdir -p $d || bad mkdir
    for i in $(seq 0 29); do dd if=/dev/urandom of=$d/f$i bs=$((i * 1111 + 7)) count=3 2>/dev/null || bad write; done
    (cd $d && sha256sum f*) > /tmp/sums$1
    sync; echo 3 > /proc/sys/vm/drop_caches
    mv $d $d.new || bad rename
    (cd $d.new && sha256sum -c -s /tmp/sums$1) || bad read
    [ $(ls $d.new | wc -l) = 30 ] || bad list
    rm -r $d.new || bad delete
    n=$((n + 1)); echo $n > /tmp/n.many$1
  done
}
big() {
  n=0
  while [ ! -e /tmp/stop ]; do
    dd if=/dev/urandom bs=1M count=100 2>/dev/null | tee /mnt/in/big | sha256sum > /tmp/one
    sync; echo 3 > /proc/sys/vm/drop_caches
    sha256sum < /mnt/in/big > /tmp/two; cmp -s /tmp/one /tmp/two || bad big
    n=$((n + 1)); echo $n > /tmp/n.big
  done
}
# Two that take turns with a lock of the folder.
count() {
  n=0
  while [ ! -e /tmp/stop ]; do
    flock /mnt/in/lock sh -c 'echo $(($(cat /mnt/in/count) + 1)) > /mnt/in/count' || bad lock
    n=$((n + 1)); echo $n > /tmp/n.count$1
  done
}
# What the node changes in the one that is only read.
look() {
  n=0
  while [ ! -e /tmp/stop ]; do
    grep -q 'from the node' /mnt/media/hello.txt || bad hello
    [ $(ls /mnt/media/moving | wc -l) -le 21 ] || bad moving
    n=$((n + 1)); echo $n > /tmp/n.look; usleep 200000
  done
}
rm -f /tmp/stop /tmp/bad /tmp/n.*; echo 0 > /mnt/in/count; : > /mnt/in/lock
many 1 & many 2 & many 3 & big & count 1 & count 2 & look &
"""


def hours():
    """Everything at the same time, for hours, looking at what each process takes."""
    how_long = float(next(a for a in sys.argv if a.startswith("--hours=")).split("=")[1]) * 3600
    both()
    sudo("mkdir", "-p", f"{SRV}/media/moving")
    text = base64.b64encode(WORK.encode()).decode()
    guest(f"mkdir -p /tmp; echo {text} | base64 -d > /tmp/work.sh; sh /tmp/work.sh < /dev/null > /dev/null 2>&1")
    began, seen, trouble, restarted, n, said = time.time(), [], [], False, 0, 0
    pids = served()

    def takes():
        out = {}
        for name, pid in pids.items():
            status = sudo("cat", f"/proc/{pid}/status")
            out[name] = (int(re.search(r"VmRSS:\s+(\d+)", status)[1]) >> 10, len(sudo("ls", f"/proc/{pid}/fd").split()), int(re.search(r"Threads:\s+(\d+)", status)[1]))
        return out

    def done():
        return {l.split()[0]: int(l.split()[1]) for l in guest("cd /tmp; for f in n.*; do echo ${f#n.} $(cat $f); done")[1].splitlines() if len(l.split()) == 2}

    while time.time() - began < how_long:
        time.sleep(15)
        n += 1
        # The node changes what the guest reads.
        sudo("sh", "-c", f"echo {n} > {SRV}/media/moving/{n}; rm -f {SRV}/media/moving/{n - 20}")
        if machine()["status"] != "running" or served() != pids:
            break
        trouble += machine()["folder_trouble"]
        seen.append(takes())
        if not restarted and time.time() - began > how_long / 2:
            restarted = True
            sudo("systemctl", "restart", "oxhive-folders")
            say("the service was restarted, with everything working")
        if time.time() - said > 900:
            said = time.time()
            say("done:", done(), "MiB, files open and threads:", seen[-1])
    if not check("the machine and its folders go on", alive() and served() == pids, (served(), machine()["folder_trouble"])):
        return
    guest("touch /tmp/stop")
    until("the work ends", lambda: guest("ps | grep -c '[w]ork.sh'")[1] == "0", 300)
    total = done()
    say(f"{(time.time() - began) / 3600:.1f} h, done:", total)
    check("all of them worked all the time", len(total) == 7 and min(total.values()) > how_long / 300, total)
    check("nothing was lost, changed or refused", (r := guest("cat /tmp/bad"))[0] != 0, r[1][:1500])
    counted = int(guest("cat /mnt/in/count")[1])
    check("the lock is only of one at a time", counted == total["count1"] + total["count2"], (counted, total))
    check("nobody said that a folder did not answer", not trouble, sorted(set(trouble)))
    check("the last thing that the node wrote is seen", until("it is seen", lambda: guest(f"cat /mnt/media/moving/{n}") == (0, str(n)), 30))
    guest("sync; echo 3 > /proc/sys/vm/drop_caches")
    time.sleep(5)
    last, early = takes(), seen[len(seen) // 10]
    say("MiB, files open and threads, after a tenth of the time:", early, "and at the end:", last)
    for name in pids:
        top = max(s[name][0] for s in seen[-(len(seen) // 5 + 1):])
        check(f"{name}: its memory does not go on growing", top <= early[name][0] * 1.5 + 32, (early[name], top))
        check(f"{name}: nor what it has open", last[name][1] <= early[name][1] + 100, (early[name], last[name]))
    errors = guest("dmesg | grep -iE 'fuse|virtiofs|hung|blocked for' | grep -iE 'error|fail|hung|blocked'")
    check("the kernel of the guest complains of nothing", errors[0] != 0, errors[1][-1500:])
    left = [l for w in (1, 2, 3) for l in sudo("ls", f"{SRV}/in/w{w}").split()]
    check("and nothing is left of what was deleted", not left, left)


def walk():
    more = {"--load": loaded, "--silent": silent, "--hours": hours}
    for f in (refused, inside, process, rest, restarted, stuck, killed, taken, *(f for k, f in more.items() if any(a.split("=")[0] == k for a in sys.argv))):
        part(f.__name__, f)


try:
    trial()
finally:
    sudo("systemctl", "stop", "oxhive-folders", ok=True)
    shutil.rmtree(ROOT, ignore_errors=True)
say(f"{len(failures)} failures", failures)
sys.exit(bool(failures))
