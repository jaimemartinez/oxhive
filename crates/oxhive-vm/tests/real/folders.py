#!/usr/bin/env python3
"""Folders of the node inside a small Linux, with the real virtiofsd and the unit of the package.

    small-guest.sh KERNEL virtiofs.ko guest.iso        (in tests/tools)
    CI=true python3 crates/oxhive-vm/tests/real/folders.py target/debug/oxhive-vm target/debug/oxhive-folders guest.iso [--load] [--silent] [--hours=N]
        [--drive=btrfs|zfs|nfs] [--hung]

It needs KVM, the package virtiofsd and sudo. It installs a service and a user: only for a machine that is
thrown away afterwards, and it refuses to run without CI=true. `--load` takes thousands of files to a slow drive,
`--silent` has one that stops answering and one that fails, and `--hours` uses the folders all that time.
`--drive` has the folder where what the drive does is not known, and needs the programs of that kind; `--hung` stops QEMU too. These two
do nothing else, so that each one can be in a machine of its own at the same time.
It ends with 1 if Oxhive did not do what it should (FAIL), and with 2 if the trial could not get to see it (BROKE).
"""
import base64, http.client, json, os, pwd, re, secrets, shutil, socket, struct, subprocess, sys, tempfile, threading, time, traceback

if os.environ.get("CI") != "true":
    sys.exit("it installs a service with sudo: only for a machine that is thrown away afterwards")
BIN, HELPER, ISO = map(os.path.abspath, sys.argv[1:4])
REPO = os.path.abspath(f"{os.path.dirname(__file__)}/../../../..")
ROOT = tempfile.mkdtemp(prefix="oxhive-folders-")
DATA, SRV, BEGAN, failures = f"{ROOT}/data", "/srv/oxhive-trial", time.time(), []
broken = []
os.environ["OXHIVE_CONFINEMENT"] = "required"


class Fail(Exception):
    """Oxhive did not do it."""


class Hung(Fail, OSError):
    """Oxhive or the guest does not answer, which `until` waits for."""


class Broke(Exception):
    """The trial did not get to see whether it does it."""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORT, SHELL = free_port(), free_port()


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good " if good else "FAIL ", what, detail if not good else "")
    if not good:
        failures.append(what)
    return good


def sudo(*cmd, text=None, ok=False):
    r = subprocess.run(["sudo", "-n", *cmd], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, input=text)
    if r.returncode and not ok:
        raise Broke(f"{' '.join(cmd[:6])} ended with {r.returncode}:\n{r.stdout[-2000:]}")
    return r.stdout


def until(what, f, secs=120, fault=Fail):
    end = time.time() + secs
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except OSError:
            pass
        time.sleep(0.2)
    raise fault(f"never, in {secs:.0f} s: {what}")


cookie = ""


def ask(method, path, body=None, raw=None):
    try:
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
        c.request(method, f"/api{path}", raw if raw is not None else None if body is None else json.dumps(body), {"content-type": "application/octet-stream" if raw is not None else "application/json", "x-oxhive": "1", "cookie": cookie})
        return c.getresponse()
    except (OSError, http.client.HTTPException) as e:
        raise Hung(f"Oxhive does not answer to {method} {path}: {e!r}")


def call(method, path, body=None, raw=None):
    r = ask(method, path, body, raw)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise Fail(f"{method} {path}: {r.status} {t}")
    return json.loads(t) if t else None


def end_of(method, path, body=None):
    task = call(method, path, body)["task"]
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 300)
    return t["state"], t.get("message") or ""


def do(method, path, body=None):
    state, message = end_of(method, path, body)
    if state != "ok":
        raise Fail(f"{method} {path}: {message}")


def machine():
    return next(v for v in call("GET", "/vms") if v["id"] == 100)


def guest(line, secs=60):
    """What the shell inside answers, and how it ended."""
    got = b""
    try:
        with socket.create_connection(("127.0.0.1", SHELL), timeout=secs) as s:
            s.sendall(f"({line}) 2>&1; echo done-$?-\n".encode())
            while not (m := re.search(rb"done-(\d+)-", got)):
                piece = s.recv(65536)
                if not piece:
                    raise OSError("it hung up")
                got += piece
    except OSError as e:
        raise Hung(f"the guest does not answer to {line[:80]}: {e!r}, after {got[-200:]!r}")
    return int(m[1]), got[: m.start()].decode(errors="replace").strip()


def alive():
    return machine()["status"] == "running" and guest("echo hello") == (0, "hello")


def served():
    """The processes, by the folder that each one has."""
    out = {}
    for pid in subprocess.run(["pgrep", "-x", "virtiofsd"], stdout=subprocess.PIPE, text=True).stdout.split():
        # Nobody looks into the folder: with its drive silent, whoever does waits for it too, and so did this trial.
        seen = next((l.split()[3] for l in sudo("cat", f"/proc/{pid}/mountinfo", ok=True).splitlines() if l.split()[4] == "/folder"), None)
        if seen:
            out["media" if seen.endswith("/media") else "in"] = pid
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
    """What goes wrong in it is of this part, and the others go on."""
    say("--", name)
    try:
        f()
    except Fail as e:
        check(name, False, str(e)[-1500:])
    except Exception as e:
        why = str(e) if isinstance(e, Broke) else traceback.format_exc()
        say("BROKE", name, why[-3000:])
        broken.append(f"{name}: {why.strip().splitlines()[-1][:300]}")


slow = 0


def alone():
    """How long the same guest takes with QEMU alone, with the usual memory and with the one that the folders need: a
    machine inside another one inside another one can take minutes, and that is not of Oxhive."""
    global slow
    say("the processor:", sudo("sh", "-c", "grep -m1 'model name' /proc/cpuinfo", ok=True).strip())
    say("the node:", sudo("sh", "-c", "uname -r; qemu-system-x86_64 --version | head -1; systemd-detect-virt; nproc; grep . /sys/kernel/mm/transparent_hugepage/*enabled /sys/module/kvm_*/parameters/ept /sys/module/kvm_*/parameters/npt", ok=True).replace("\n", "; "))
    shared = ["-object", "memory-backend-memfd,id=ram,size=512M,share=on", "-machine", "memory-backend=ram"]

    def takes(kind, memory, secs):
        qemu = subprocess.Popen(["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "512", *memory, "-display", "none", "-cdrom", ISO,
                                 "-netdev", f"user,id=n,hostfwd=tcp:127.0.0.1:{SHELL}-:7000", "-device", "virtio-net-pci,netdev=n"], stdout=subprocess.DEVNULL)
        began = time.time()
        try:
            until(f"the guest answers with QEMU alone and {kind}", lambda: guest("echo hello", 10) == (0, "hello"), secs, Broke)
            say(f"with QEMU alone and {kind} the guest answers after {time.time() - began:.0f} s")
            return time.time() - began
        finally:
            qemu.kill()
            qemu.wait(30)

    usual = takes("the usual memory", [], 900)
    try:
        slow = takes("shared memory", shared, 300)
    except Broke as e:
        # Without Oxhive. Seen in 3 models of AMD where this node is a machine inside another: its guest stops at the same page, or takes more than 3 minutes.
        # Large pages asked for its shared memory, or changes in the node outside, did not help. In an Intel it takes the same as with the usual memory.
        raise Broke(f"{e}. It is not of Oxhive: this node cannot say anything, and the trial has to be done in another, better with an Intel") from None
    if any(a.startswith("--hours=") and float(a[8:]) >= 1 for a in sys.argv) and slow > usual * 1.5 + 5:
        # In an AMD that took 28 s and 51 s, writing 100 MiB and reading them took an hour: 4 times in the whole trial, and 850 in an Intel.
        raise Broke(f"with shared memory it takes {slow:.0f} s and with the usual one {usual:.0f} s, with QEMU alone: in this node the hours would not do enough to say anything")


def trial():
    global cookie
    install()
    alone()
    part("by hand", by_hand)
    secret = secrets.token_hex(12)
    subprocess.run([BIN, "--data", DATA, "passwd"], input=secret + "\n", text=True, check=True, stdout=subprocess.DEVNULL)
    log = open(f"{ROOT}/log", "w")
    server = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}"], stdout=log, stderr=log)
    try:
        until("Oxhive answers", lambda: ask("GET", "/login/directory").status == 200)
        cookie = ask("POST", "/login", {"user": "admin", "password": secret}).getheader("set-cookie").split(";")[0]
        with open(ISO, "rb") as f:
            call("PUT", "/isos/guest.iso", raw=f.read())
        do("POST", "/vms", {"id": 100, "settings": {"name": "reader", "cores": 2, "memory_mib": 512, "iso": "guest.iso", "boot": "cdrom", "networks": [{"mode": "user", "forwards": [{"host": SHELL, "guest": 7000}]}]}, "disks": [{"size_gib": 1}]})
        walk()
    finally:
        try:
            if any(v["status"] != "stopped" for v in call("GET", "/vms")):
                do("POST", "/vms/100/power/stop")
        except Fail as e:
            check("the machine is switched off at the end", False, e)
        server.terminate()
        server.wait(60)
        log.close()
        if failures or broken or sys.exc_info()[0]:
            say(open(f"{ROOT}/log").read()[-6000:])
        say(sudo("journalctl", "-u", "oxhive-folders", "--no-pager", ok=True))
        say("what the kernel says:", sudo("sh", "-c", "journalctl -k --no-pager | grep -iE 'seccomp|landlock|apparmor=.DENIED|audit.*(virtiofsd|qemu)' | tail -30", ok=True))


def sees(name):
    """Whether the guest has that folder, and not one of its own with the same name."""
    return guest(f"grep -q ' /mnt/{name} virtiofs ' /proc/mounts")[0] == 0


def mount(name):
    r = guest(f"mkdir -p /mnt/{name} && mount -t virtiofs {name} /mnt/{name}")
    if r[0] or not sees(name):
        raise Fail(f"the guest cannot mount {name}: {r}")


def both():
    """The machine running with its two folders, whatever happened before."""
    now = machine()
    if now["status"] == "running" and len(served()) == 2 and not now["folder_trouble"]:
        try:
            if sees("media") and sees("in"):
                return
        except OSError:
            pass
    if now["status"] != "stopped":
        do("POST", "/vms/100/power/stop")
    state, why = give(("media", False), ("in", True))
    if state != "ok":
        raise Fail(f"the folders are not given: {why}")
    up()
    for n in ("media", "in"):
        mount(n)


def up():
    do("POST", "/vms/100/power/start")
    began = time.time()
    # As long as without Oxhive, and something more.
    until("the guest answers", lambda: guest("echo hello", 10) == (0, "hello"), 60 + slow * 3)
    say(f"the guest answers after {time.time() - began:.0f} s")


def goes_on(when):
    """The machine and the folder that nothing was done to, each one by itself."""
    def tried(f):
        try:
            return f(), ""
        except OSError as e:
            return False, repr(e)
    good, why = tried(alive)
    a = check(f"{when} the machine goes on", good, why or machine()["status"])
    r, why = tried(lambda: guest("cat /mnt/media/hello.txt"))
    return check(f"{when} the other folder goes on", r == (0, "from the node"), why or r) and a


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
        mount(n)
        check(f"{n} is mounted", True)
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
    goes_on("with one stopped")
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
    goes_on("with one killed")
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
        if waits <= 100 or time.time() - began <= 30:
            raise Broke(f"the drive was not slow: {waits}")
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
        sudo("sh", "-c", f"truncate -s 1G {ROOT}/drive")
        self.loop = sudo("losetup", "-f", "--show", f"{ROOT}/drive").strip()
        self.size = sudo("blockdev", "--getsz", self.loop).strip()
        sudo("dmsetup", "create", "oxhive-trial", "--table", f"0 {self.size} linear {self.loop} 0")
        self.fill(self.PATH)
        self.give()
        say("the folder is in:", sudo("findmnt", "-no", "SOURCE,FSTYPE,MAJ:MIN,OPTIONS", f"{SRV}/in").strip())
        return self

    PATH = "/dev/mapper/oxhive-trial"

    def root(self, when):
        """Only the server of a network folder treats root in its own way."""

    def afresh(self):
        """Only a network folder is asked to another whose it is."""

    def fill(self, drive):
        sudo("mkfs.ext4", "-q", "-F", drive)
        sudo("mount", drive, f"{SRV}/in")

    def give(self):
        sudo("chown", "oxhive-folders", f"{SRV}/in")

    def leave(self):
        sudo("umount", "-l", f"{SRV}/in", ok=True)

    def silent(self):
        sudo("dmsetup", "suspend", "--noflush", "--nolockfs", "oxhive-trial")

    def answers(self):
        sudo("dmsetup", "resume", "oxhive-trial")

    def fails(self):
        self.silent()
        sudo("dmsetup", "reload", "oxhive-trial", "--table", f"0 {self.size} error")
        self.answers()

    def gone(self):
        """For longer. It is the same, unless there is somebody else in between."""
        self.silent()

    def back(self):
        self.answers()

    def __exit__(self, *_):
        sudo("dmsetup", "resume", "oxhive-trial", ok=True)
        try:
            if machine()["status"] != "stopped":
                do("POST", "/vms/100/power/stop")
        finally:
            self.leave()
            sudo("dmsetup", "remove", "--retry", "oxhive-trial", ok=True)
            sudo("losetup", "-d", self.loop, ok=True)


class Btrfs(Drive):
    def fill(self, drive):
        sudo("mkfs.btrfs", "-q", "-f", drive)
        sudo("mount", drive, f"{SRV}/in")


class Zfs(Drive):
    def fill(self, drive):
        sudo("zpool", "create", "-f", "-O", f"mountpoint={SRV}/in", "oxhivetrial", drive)

    def leave(self):
        super().leave()
        sudo("zpool", "destroy", "-f", "oxhivetrial", ok=True)


class Nfs(Drive):
    """A server in this same machine, with that drive. Its drive can stop, and it can leave."""
    THERE = "/srv/oxhive-export"

    def fill(self, drive):
        sudo("mkfs.ext4", "-q", "-F", drive)
        sudo("mkdir", "-p", self.THERE, "/etc/exports.d")
        sudo("mount", drive, self.THERE)
        sudo("tee", "/etc/exports.d/oxhive.exports", text=f"{self.THERE} 127.0.0.1(rw,sync,no_subtree_check,fsid=77)\n")
        sudo("systemctl", "restart", "nfs-server")
        self.connect()

    def give(self):
        """As docs/FOLDERS.md says: in the server, by number. The root of the node is nobody there, and cannot even look."""
        number = str(pwd.getpwnam("oxhive-folders").pw_uid)
        sudo("chown", number, self.THERE)
        sudo("chmod", "700", self.THERE)
        self.serves()
        if "denied" not in sudo("ls", f"{SRV}/in", ok=True):
            raise Broke("the root of the node can look into the folder of the server, which is not what is usual")

    def root(self, when):
        """Whether the server tells the root of the node even whose the folder is. What this system knows of it lasts a second here, and not a minute."""
        time.sleep(2)
        r = subprocess.run(["sudo", "-n", "stat", "-c", "%u %a", f"{SRV}/in"], capture_output=True, text=True)
        say(f"{when}, the root of the node asks whose the folder is:", r.stdout.strip() or "refused: " + r.stderr.strip())

    def connect(self):
        sudo("mount", "-t", "nfs", "-o", "vers=4.2,hard,timeo=50,retrans=2,actimeo=1", f"127.0.0.1:{self.THERE}", f"{SRV}/in")

    def afresh(self):
        """Connected again, and used by its user. The kernel 7.0 wants then to be told of the changes in that folder, and asks for it together with the
        next question about it. If who asks is root, the server refuses all of it, once: whoever asks later does not see it. So nobody asks here."""
        sudo("umount", f"{SRV}/in")
        self.connect()
        sudo("-u", "oxhive-folders", "ls", f"{SRV}/in")
        time.sleep(2)

    def serves(self):
        # One that has just started gives nothing new until those from before could ask for theirs, up to 90 s.
        user = ["-u", "oxhive-folders", "timeout", "20", "flock", "-n", f"{SRV}/in/.lock", "true"]
        until("the NFS server lets files be opened and locked", lambda: subprocess.run(["sudo", "-n", *user], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0, 240, Broke)

    def gone(self):
        sudo("systemctl", "stop", "nfs-server")

    def back(self):
        sudo("systemctl", "start", "nfs-server")

    def __exit__(self, *all):
        # Without it, what waits for it would not end.
        sudo("systemctl", "start", "nfs-server", ok=True)
        super().__exit__(*all)

    def leave(self):
        super().leave()
        sudo("systemctl", "stop", "nfs-server", ok=True)
        sudo("rm", "-f", "/etc/exports.d/oxhive.exports", ok=True)
        sudo("umount", "-l", self.THERE, ok=True)


def writes(answer, name):
    line = f"mkdir -p /tmp; dd if=/dev/urandom of=/tmp/{name} bs=1M count=20 2>/dev/null; dd if=/tmp/{name} of=/mnt/in/{name} bs=1M conv=fsync 2>/dev/null && sha256sum < /tmp/{name} | cut -c1-64"

    def ask():
        try:
            answer.append(guest(line, 900))
        except OSError as e:
            answer.append((-1, repr(e)))
    t = threading.Thread(target=ask, daemon=True)
    t.start()
    return t


def waiting(pid):
    """The threads of a process that wait for the drive, with the steps that each one has taken."""
    out = set()
    for task in os.listdir(f"/proc/{pid}/task"):
        try:
            if open(f"/proc/{pid}/task/{task}/stat").read().rsplit(")", 1)[1].split()[0] == "D":
                out.add((task, *re.findall(r"ctxt_switches:\s+(\d+)", open(f"/proc/{pid}/task/{task}/status").read())))
        except OSError:
            pass
    return out


def silent():
    """The drive stops answering while the guest writes in it."""
    with Drive() as drive:
        both()
        guest("echo before > /mnt/in/before; sync")
        asked = time.time()
        alive(), guest("cat /mnt/media/hello.txt")
        usual = time.time() - asked
        drive.silent()
        began, answer = time.time(), []
        t = writes(answer, "a")
        # Without a thread that waits for the drive there is nothing to say.
        try:
            still = until("something waits for the drive", lambda: waiting(served()["in"]), 60 + slow, Broke)
        except Broke as e:
            raise Broke(f"{e}. The guest: {answer or 'still writing'}")
        say(f"{len(still)} threads wait for the drive after {time.time() - began:.0f} s")
        began = time.time()
        until("it is said that it does not move", lambda: any("does not answer" in x for x in machine()["folder_trouble"]), 90)
        say(f"said after {time.time() - began:.0f} s:", machine()["folder_trouble"])
        slowest, good = 0, True
        while good and time.time() - began < 90:
            asked = time.time()
            good = alive() and guest("cat /mnt/media/hello.txt") == (0, "from the node")
            slowest = max(slowest, time.time() - asked)
            time.sleep(1)
        check("meanwhile the machine goes on, and the other folder too", good and t.is_alive(), answer)
        check("and nobody waits for that drive", slowest < 5 + usual * 3, f"{slowest:.1f} s, and before {usual:.1f} s")
        drive.answers()
        t.join(300)
        until("it is known that it moves again", lambda: not machine()["folder_trouble"], 90)
        check("when it answers again what was being written arrives whole", answer and answer[0][0] == 0 and sudo("sha256sum", f"{SRV}/in/a")[:64] == answer[0][1], answer)

        # Nobody can end a process that waits for a drive, not even root.
        drive.silent()
        writes([], "b")
        until("something waits for the drive again", lambda: waiting(served()["in"]), 60 + slow, Broke)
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
        check("and afterwards all works", (r := guest("cat /mnt/in/before")) == (0, "before") and not machine()["folder_trouble"], (r, machine()["folder_trouble"]))

        drive.fails()
        r = guest("dd if=/dev/zero of=/mnt/in/c bs=1M count=5 conv=fsync", 120)
        check("with one that fails the guest is told so", r[0] != 0, r)
        say("the guest is told:", r[1])
        goes_on("with one that fails")


def qemu():
    """The process of the machine: there is no other."""
    all = subprocess.run(["pgrep", "-x", "qemu-system-x86"], stdout=subprocess.PIPE, text=True).stdout.split()
    if len(all) != 1:
        raise Broke(f"which one is QEMU? {all}")
    return all[0]


def taken_away():
    """The folders that Oxhive took from a QEMU that did not answer."""
    return re.findall(r"its folder (\S+) does not move: it is taken away from it", open(f"{ROOT}/log").read())


def how_it_waits(pid):
    """Of each thread, in what it is: for when it is not told as it should."""
    return sudo("sh", "-c", f"for t in /proc/{pid}/task/*; do echo $t $(grep -hE 'State|ctxt' $t/status); head -8 $t/stack; done; grep xprt: /proc/{pid}/mountstats", ok=True)


def stuck_write(name, pid):
    """The guest writes, and does not end because the drive does not answer. `pid` serves its folder: nobody else may
    look into it now, because they would wait too."""
    answer = []
    t = writes(answer, name)
    try:
        until("a thread waits for the drive", lambda: waiting(pid), 90 + slow, Broke)
    except Broke:
        if not t.is_alive():
            raise Broke(f"the drive answered: {answer}")
        raise Fail(f"the guest waits, and it cannot be seen in what serves its folder:\n{how_it_waits(pid)}")
    return t, answer, time.time()


def told(began, secs, what, pid):
    """All that is said until `what` is, with when."""
    seen = {}

    def look():
        for x in machine()["folder_trouble"]:
            seen.setdefault(x, time.time() - began)
        return any(what in x for x in seen)
    try:
        until(f"it is said: {what}", look, secs)
    except Fail as e:
        raise Fail(f"{e}. It was said: {seen}. What serves it:\n{how_it_waits(pid)}")
    for x, at in seen.items():
        say(f"said after {at:.0f} s:", x)
    return seen


SLOW, LOST, SURE = "may be only slow", "for 2 minutes", "does not answer"


def arrives(name, t, answer):
    t.join(400)
    until("nothing is said any more", lambda: not machine()["folder_trouble"], 90)
    check(f"what was being written arrives whole ({name})", answer and answer[0][0] == 0 and sudo("-u", "oxhive-folders", "sha256sum", f"{SRV}/in/{name}")[:64] == answer[0][1], answer or "it did not end")


def unknown_drive():
    """Where nobody can know whether the drive does something: it is said that something waits, and no more."""
    kind = next(a.split("=")[1] for a in sys.argv if a.startswith("--drive="))
    with {"btrfs": Btrfs, "zfs": Zfs, "nfs": Nfs}[kind]() as drive:
        drive.root("at first")
        both()
        answer = []
        t = writes(answer, "first")
        t.join(300)
        arrives("first", t, answer)

        # It takes long for one thing, and then goes on.
        pid = served()["in"]
        drive.silent()
        t, answer, began = stuck_write("slow", pid)
        seen = told(began, 60, SLOW, pid)
        goes_on("with one that is slow")
        time.sleep(max(0, began + 40 - time.time()))
        for x in machine()["folder_trouble"]:
            seen.setdefault(x, time.time() - began)
        drive.answers()
        check("of one that is slow it is not affirmed that it does not answer", not any(SURE in x or LOST in x for x in seen), seen)
        check("and it is not said before its time", min(seen.values()) >= 14, seen)
        arrives("slow", t, answer)
        drive.root("after the slow drive")

        # And now for good.
        drive.gone()
        t, answer, began = stuck_write("lost", pid)
        seen = told(began, 200, LOST, pid)
        check("after 2 minutes, and not before", next(at for x, at in seen.items() if LOST in x) >= 118, seen)
        check("nor then is it affirmed that it does not answer", not any(SURE in x for x in seen), seen)
        goes_on("with one that waits for more than 2 minutes")
        drive.back()
        arrives("lost", t, answer)
        drive.root("after the server came back")

        # With a QEMU that does not answer either, the machine matters more, but not before the 2 minutes.
        drive.silent()
        t, answer, began = stuck_write("away", pid)
        q = qemu()
        sudo("kill", "-STOP", q)
        try:
            until("the folder is taken away", taken_away, 240)
            after = time.time() - began
            say(f"taken away after {after:.0f} s:", taken_away())
            check("it is not taken away while it may be only slow", after >= 118, after)
            # Oxhive waited each time for a minute to ask its clock to that QEMU, and looked at nothing meanwhile: it took 1, 2 or more minutes longer.
            check("nor much later", after < 150, after)
            check("only that one is", taken_away() == ["in"], taken_away())
        finally:
            sudo("kill", "-CONT", q, ok=True)
            drive.answers()
        until("QEMU answers again", lambda: machine()["status"] == "running", 60)
        goes_on("without that folder")
        until("what served it ends", lambda: set(served()) == {"media"}, 90)
        until("it is said that it ended", lambda: any("has ended" in x for x in machine()["folder_trouble"]), 60)
        drive.root("before it starts again")
        both()
        check("after starting again all is there", (r := guest("ls /mnt/in; cat /mnt/media/hello.txt"))[0] == 0 and {"first", "slow", "lost"} <= set(r[1].split()) and not machine()["folder_trouble"], r)

        # And with the folder just connected.
        do("POST", "/vms/100/power/stop")
        drive.afresh()
        drive.root("just connected and used")
        drive.afresh()
        both()
        check("it starts too with a folder just connected", (r := guest("ls /mnt/in; cat /mnt/media/hello.txt"))[0] == 0 and {"first", "slow", "lost"} <= set(r[1].split()) and not machine()["folder_trouble"], r)


def hung():
    """A QEMU that does not answer, with its folders well, and then with one that is stopped."""
    both()
    q, pids = qemu(), served()
    sudo("kill", "-STOP", q)
    try:
        until("it is known that QEMU does not answer", lambda: machine()["status"] == "unknown", 90)
        time.sleep(45)
        check("its folders are not taken away from it if they are well", served() == pids and not taken_away() and not machine()["folder_trouble"], (served(), taken_away(), machine()["folder_trouble"]))
    finally:
        sudo("kill", "-CONT", q, ok=True)
    until("QEMU answers again", lambda: machine()["status"] == "running", 60)
    goes_on("after QEMU was stopped")
    check("and the folder is there too", (r := guest("echo here > /mnt/in/here; cat /mnt/in/here")) == (0, "here"), r)

    sudo("kill", "-STOP", pids["in"])
    sudo("kill", "-STOP", q)
    began = time.time()
    try:
        until("the folder that does not move is taken away", taken_away, 90)
        say(f"taken away after {time.time() - began:.0f} s:", taken_away())
        until("what served it ends", lambda: "in" not in served(), 30)
        check("only that one is taken away", taken_away() == ["in"] and served() == {"media": pids["media"]}, (taken_away(), served()))
    finally:
        sudo("kill", "-CONT", q, ok=True)
    until("QEMU answers again", lambda: machine()["status"] == "running", 60)
    goes_on("without that folder")
    until("it is said that it ended", lambda: any("has ended" in x for x in machine()["folder_trouble"]), 60)
    say("it says:", machine()["folder_trouble"])
    both()
    check("after starting again both are there", (r := guest("cat /mnt/in/here /mnt/media/hello.txt"))[0] == 0 and not machine()["folder_trouble"], r)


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
            # It has the whole memory of the machine mapped, and each page of it that it once wrote to counts as in use by both.
            kinds, of = dict.fromkeys(("own", "files", "machine"), 0), None
            for l in sudo("cat", f"/proc/{pid}/smaps").splitlines():
                if re.match(r"[0-9a-f]+-[0-9a-f]+ ", l):
                    path = (l.split(None, 5) + [""])[5]
                    of = "machine" if path.startswith(("/memfd:", "/dev/shm/")) else "files" if path.startswith("/") else "own"
                elif l.startswith("Rss:"):
                    kinds[of] += int(l.split()[1])
                elif l.startswith("Anonymous:") and of == "files":
                    # What it changed of a file is only its own.
                    kinds["files"] -= int(l.split()[1])
                    kinds["own"] += int(l.split()[1])
            status = sudo("cat", f"/proc/{pid}/status")
            out[name] = {**{k: round(v / 1024, 1) for k, v in kinds.items()}, "all": int(re.search(r"VmRSS:\s+(\d+)", status)[1]) >> 10,
                         "open": len(sudo("ls", f"/proc/{pid}/fd").split()), "threads": int(re.search(r"Threads:\s+(\d+)", status)[1])}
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
            say("done:", done(), "MiB of each kind, files open and threads:", seen[-1])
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
    say("MiB of each kind, files open and threads, after a tenth of the time:", early, "and at the end:", last)
    for name in pids:
        # How fast each kind grew in each fifth of the time: what stops tends to 0, and what is never given back does not.
        fifth = max(1, len(seen) // 5)
        for kind in ("own", "files", "machine"):
            at = [seen[min(i * fifth, len(seen) - 1)][name][kind] for i in range(6)]
            say(f"MEASURE {name}, {kind}: {at} MiB,", [round((y - x) / (how_long / 5 / 3600), 1) for x, y in zip(at, at[1:])], "MiB each hour")
        top = max(s[name]["own"] + s[name]["files"] for s in seen[-(len(seen) // 5 + 1):])
        first = early[name]["own"] + early[name]["files"]
        check(f"{name}: its own memory does not go on growing", top <= first * 1.5 + 16, (first, top))
        check(f"{name}: of the machine it has no more than there is", 0 < last[name]["machine"] <= 512, last[name])
        check(f"{name}: nor what it has open", last[name]["open"] <= early[name]["open"] + 100, (early[name], last[name]))
    # If what grew is the memory of the machine, reading something large at once takes it there at once, and nothing else grows.
    sudo("sh", "-c", f"head -c 300M /dev/urandom > {SRV}/media/large && chmod 644 {SRV}/media/large")
    guest("cat /mnt/media/large > /dev/null", 600)
    after = takes()
    say("after reading 300 MiB at once:", after)
    check("then only the memory of the machine is more", after["media"]["machine"] >= last["media"]["machine"] + 50 and after["media"]["own"] <= last["media"]["own"] + 16, (last["media"], after["media"]))
    sudo("rm", f"{SRV}/media/large")
    errors = guest("dmesg | grep -iE 'fuse|virtiofs|hung|blocked for' | grep -iE 'error|fail|hung|blocked'")
    check("the kernel of the guest complains of nothing", errors[0] != 0, errors[1][-1500:])
    left = [l for w in (1, 2, 3) for l in sudo("ls", f"{SRV}/in/w{w}").split()]
    check("and nothing is left of what was deleted", not left, left)


def walk():
    given = {a.split("=")[0] for a in sys.argv}
    apart = [f for k, f in {"--drive": unknown_drive, "--hung": hung}.items() if k in given]
    more = [f for k, f in {"--load": loaded, "--silent": silent, "--hours": hours}.items() if k in given]
    for f in apart or (refused, inside, process, rest, restarted, stuck, killed, taken, *more):
        part(f.__name__, f)


try:
    part("the trial", trial)
finally:
    sudo("systemctl", "stop", "oxhive-folders", ok=True)
    shutil.rmtree(ROOT, ignore_errors=True)
say(f"FAIL: {len(failures)}, BROKE: {len(broken)}")
for kind, all in (("FAIL", failures), ("BROKE", broken)):
    for what in all:
        say(kind, what)
sys.exit(1 if failures else 2 if broken else 0)
