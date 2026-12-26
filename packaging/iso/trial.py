#!/usr/bin/env python3
"""Trial of the image that installs a node, in test machines with virtual drives.

    sudo packaging/iso/trial.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

Needs KVM, qemu-system-x86, ovmf, xorriso, lvm2 and root, to look at the virtual drives. Only for a computer that is
thrown away after."""
import argparse, contextlib, hashlib, http.client, json, os, re, secrets, shutil, socket, ssl, subprocess, sys, threading, time

GIB = 1 << 30
PASSWORD = "trial-" + secrets.token_hex(8)
MAC = "02:00:00:00:00:01"
OVMF = "/usr/share/OVMF"
failed = []
prints = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return bool(good)


def sh(*a, **k):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **k).stdout.strip()


def wait(what, seconds, step=1.0):
    end = time.time() + seconds
    while True:
        v = what()
        if v or time.time() > end:
            return v
        time.sleep(step)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Page:
    """The page of a node, for the administrator."""

    cookie = None

    def __init__(self, host, port, password, https=True):
        self.host, self.port, self.password, self.https = host, port, password, https

    def api(self, method, path, body=None, raw=None, seconds=20):
        c = http.client.HTTPSConnection(self.host, self.port, timeout=seconds, context=ssl._create_unverified_context()) if self.https else http.client.HTTPConnection(self.host, self.port, timeout=seconds)
        try:
            c.request(method, "/api" + path, raw if body is None else json.dumps(body), {"x-oxhive": "1"} | ({"content-type": "application/json"} if raw is None else {}) | ({"cookie": self.cookie} if self.cookie else {}))
            r = c.getresponse()
            t = r.read().decode()
        except (OSError, http.client.HTTPException) as e:
            return 0, str(e)
        finally:
            c.close()
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(t) if t[:1] in ("{", "[") else t

    def alive(self):
        return True

    def login(self, seconds):
        self.cookie = None
        wait(lambda: not self.alive() or self.api("POST", "/login", {"user": "admin", "password": self.password})[0] == 200, seconds, 3)
        return bool(self.cookie)

    def fingerprint(self):
        der = ssl.PEM_cert_to_DER_cert(ssl.get_server_certificate((self.host, self.port)))
        return ":".join(f"{b:02X}" for b in hashlib.sha256(der).digest())

    def task(self, method, path, body=None):
        s, v = self.api(method, path, body)
        if s != 202:
            return False, (s, v)
        def ended():
            t = self.api("GET", f"/tasks/{v['task']}")[1]
            return t if isinstance(t, dict) and t.get("state") in ("ok", "error") else None
        t = wait(ended, 180)
        return bool(t) and t["state"] == "ok", t

    def modules(self):
        v = self.api("GET", "/modules")[1]
        return {x["name"]: x["state"] for x in (isinstance(v, dict) and v.get("data") or {}).get("modules", [])}

    def all_run(self, seconds=60):
        return wait(lambda: {"vm", "watch", "advice", "far"} <= (of := self.modules()).keys() and set(of.values()) == {"running"}, seconds)


class Machine(Page):
    """A computer with its drives, as [(file, serial number)]. Its card is alone with this computer, or in the network
    of the interface `tap`, with that address."""

    def __init__(self, name, disks, firmware="bios", image=None, answers=None, cable=True, answers_serial=None, vga="std", tap=None):
        super().__init__(*((tap[1], 8443) if tap else ("127.0.0.1", free_port())), PASSWORD)
        self.name = name
        self.serial, path = f"{WORK}/{name}.log", f"{WORK}/qmp"
        open(self.serial, "w").close()
        for old in (path, path + "-serial"):
            if os.path.exists(old):
                os.remove(old)
        self.port_file = path + "-serial"
        a = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "3072", "-display", "none", "-vga", vga, "-no-reboot"]
        a += ["-machine", "q35,smm=on" if firmware == "secure" else "q35", "-chardev", f"socket,id=s,path={path}-serial,server=on,wait=off,logfile={self.serial}", "-serial", "chardev:s"]
        a += ["-qmp", f"unix:{path},server=on,wait=off", "-S", "-device", "virtio-scsi-pci,id=scsi"]
        a += ["-netdev", f"tap,id=n,ifname={tap[0]},script=no,downscript=no" if tap else f"user,id=n,hostfwd=tcp:127.0.0.1:{self.port}-:8443", "-device", f"virtio-net-pci,id=card,netdev=n,mac={MAC}"]
        if firmware != "bios":
            code, own = (".secboot", ".ms") if firmware == "secure" else ("", "")
            kept = disks[0][0] + ".vars"
            if not os.path.exists(kept):
                shutil.copy(f"{OVMF}/OVMF_VARS_4M{own}.fd", kept)
            a += ["-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={OVMF}/OVMF_CODE_4M{code}.fd", "-drive", f"if=pflash,format=raw,unit=1,file={kept}"]
            if firmware == "secure":
                a += ["-global", "driver=cfi.pflash01,property=secure,value=on"]
        for n, (f, serial) in enumerate(disks):
            a += ["-drive", f"file={f},format=raw,if=none,id=d{n},cache=writeback,discard=unmap", "-device", f"ide-hd,bus=ide.{n},drive=d{n},serial={serial},bootindex={2 + n}"]
        if image:
            a += ["-drive", f"file={image},format=raw,media=cdrom,readonly=on,if=none,id=i", "-device", "scsi-cd,bus=scsi.0,drive=i,bootindex=1"]
        if answers is not None:
            at = f"{WORK}/{name}-answers"
            shutil.rmtree(at, ignore_errors=True)
            os.makedirs(at)
            with open(f"{at}/oxhive.toml", "w") as f:
                f.write(answers)
            sh("xorriso", "-as", "mkisofs", "-quiet", "-V", "OXHIVE", "-r", "-o", f"{at}.iso", at, stderr=subprocess.DEVNULL)
            if answers_serial:
                # A drive where it could be installed, if the answers were not on it.
                os.truncate(f"{at}.iso", 20 * GIB)
                a += ["-drive", f"file={at}.iso,format=raw,if=none,id=a", "-device", f"ide-hd,bus=ide.5,drive=a,serial={answers_serial}"]
            else:
                a += ["-drive", f"file={at}.iso,format=raw,media=cdrom,readonly=on,if=none,id=a", "-device", "scsi-cd,bus=scsi.0,drive=a"]
        self.p = subprocess.Popen(a)
        self.s = socket.socket(socket.AF_UNIX)
        if not wait(lambda: self.p.poll() is not None or self.s.connect_ex(path) == 0, 20, 0.1) or self.p.poll() is not None:
            raise SystemExit(f"{name}: QEMU does not start")
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.qmp("qmp_capabilities")
        if not cable:
            self.qmp("set_link", name="card", up=False)
        self.qmp("cont")

    def qmp(self, what, **args):
        self.f.write(json.dumps({"execute": what, "arguments": args}) + "\n")
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "return" in r or "error" in r:
                return r

    def alive(self):
        return self.p.poll() is None

    def text(self):
        with open(self.serial, errors="replace") as f:
            return f.read().replace("\r", "")

    def writes(self, text):
        """As if somebody typed it at the other end of the serial cable."""
        if not hasattr(self, "wire"):
            self.wire = socket.socket(socket.AF_UNIX)
            self.wire.connect(self.port_file)
            # If nobody takes what comes, QEMU holds the machine when it writes more.
            threading.Thread(target=self.empties, daemon=True).start()
        # A key that is several bytes has to come whole.
        for c in re.findall(r"\x1b\[.|.", text, re.S):
            self.wire.sendall(c.encode())
            time.sleep(0.05)

    def empties(self):
        with contextlib.suppress(OSError):
            while self.wire.recv(65536):
                pass

    def until(self, words, seconds):
        """The first of the words that the console shows, or None if the machine or the time ends."""
        seen = lambda: next((w for w in words if w in self.text()), None)
        wait(lambda: seen() or self.p.poll() is not None, seconds, 0.3)
        return seen()

    def cut(self):
        """As pulling the plug: what the system inside had not written is lost."""
        self.p.kill()
        self.p.wait()
        self.s.close()

    def ended(self, seconds):
        try:
            self.p.wait(seconds)
            return True
        except subprocess.TimeoutExpired:
            return False

    # ---- its console ----

    def root(self, seconds=120):
        """Comes in as root by the serial port. Only with `as_root` in the answers: without it nobody can."""
        self.writes("")
        for _ in range(3):
            before = self.text().count("login: ")
            self.type("\r")
            wait(lambda: self.text().count("login: ") > before, seconds / 3, 0.3)
            self.type("root\r")
            time.sleep(3)
            self.type(PASSWORD + "\r")
            time.sleep(3)
            # A shell that does not write back what it is told.
            self.type("exec sh\r")
            time.sleep(1)
            self.type("stty -echo; PS1=; PS2=\r")
            time.sleep(1)
            try:
                return self.run("true", 10)[0] == 0
            except TimeoutError:
                continue
        return False

    def type(self, text):
        self.wire.sendall(text.encode())

    def run(self, command, seconds=60):
        """What a command says, and how it ended."""
        self.turn = getattr(self, "turn", 0) + 1
        self.type(f'echo; echo @begin {self.turn}; ( {command}\n) </dev/null 2>&1; e=$?; echo; echo @end {self.turn} $e\n'.replace("\n", "\r"))
        found = wait(lambda: re.search(rf"^@begin {self.turn}\n(.*?)^@end {self.turn} (\d+)$", self.text(), re.S | re.M), seconds, 0.2)
        if not found:
            raise TimeoutError(command)
        return int(found[2]), found[1].strip()


def disk(name, size=24 * GIB):
    p = f"{WORK}/{name}.img"
    for f in (p, p + ".vars"):
        if os.path.exists(f):
            os.remove(f)
    with open(p, "wb") as f:
        f.truncate(size)
    return p


def put(path, at=0):
    with open(path, "r+b") as f:
        f.seek(at)
        f.write(b"data of somebody" * 100000)


def answers(drive="DISK1", erase=False, more="", net='address = "dhcp"'):
    return f"name = \"trial1\"\nkeyboard = \"es\"\npassword_hash = '{HASH}'\ndrives = [\"{drive}\"]\nerase = {str(erase).lower()}\nafter = \"poweroff\"\n{more}\n[network]\n{net}\n"


def as_root():
    """For the answers: the same password also opens the console."""
    return f"root_password_hash = '{sh('openssl', 'passwd', '-6', '-stdin', input=PASSWORD + chr(10))}'\n"


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while b := f.read(1 << 24):
            h.update(b)
    return h.hexdigest()


def tail(m, lines=40):
    print("\n".join("    | " + x for x in m.text().replace(PASSWORD, "(password)").splitlines()[-lines:]), flush=True)


def installs(name, disks, firmware="bios", erase=False, cable=True, **more):
    """Installs with the file of answers until it turns itself off."""
    m = Machine(name, disks, firmware, image=IMAGE, answers=answers(erase=erase, **more), cable=cable)
    try:
        t = time.time()
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
        if not check(r == "OXHIVE-INSTALL done", name, "it installs", r, f"{time.time() - t:.0f} s"):
            tail(m)
            return False
        return check(m.ended(90), name, "it turns itself off")
    finally:
        m.cut()


def works(name, disks, firmware="bios", machine=True, called="trial1"):
    """Starts without the image: the page answers, the screen shows its fingerprint, and a machine starts."""
    m = Machine(name, disks, firmware)
    try:
        t = time.time()
        if not check(m.login(300), name, "the page lets the administrator in over HTTPS", f"{time.time() - t:.0f} s"):
            tail(m, 60)
            return
        shown = m.fingerprint()
        prints.append(shown)
        good = check(wait(lambda: shown in re.sub(r"\n\s*", "", m.text()), 60), name, "the console shows its fingerprint")
        good &= check(":8443" in m.text() and f"Oxhive on {called}\n" in m.text(), name, "the console shows its address")
        good &= check(not re.search(r"(accepting it|not ready yet)\.\s*Oxhive on", m.text()), name, "and only once each time")
        if not good:
            tail(m)
        if firmware == "secure":
            check(re.search(r"secure ?boot( is)? enabled", m.text(), re.I), name, "Secure Boot is on")
        s, v = m.api("POST", "/backups/hours/preview", {"every_hours": 1, "hours": {"from": "22:00", "until": "06:00"}})
        check(s == 200 and v["longest_wait_hours"] == 17 and v["zone"] and not v["error"], name, "it knows the hours for the backups", s, v)
        if machine:
            good, v = m.task("POST", "/vms", {"id": 101, "settings": {"name": "small", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
            check(good, name, "a machine is made", "" if good else v)
            good, v = m.task("POST", "/vms/101/power/start")
            time.sleep(5)
            seen = m.api("GET", "/vms/101")[1]
            check(good and "running" in json.dumps(seen), name, "it starts and runs", "" if good else v)
            closed = seen.get("confinement") if isinstance(seen, dict) else None
            check(closed and closed["level"] == "full", name, "it is closed in from the others", json.dumps(closed))
            check(m.all_run(), name, "all the modules run", m.modules())
            for p in ("/drives", "/updates"):
                s, v = m.api("GET", p)
                check(s == 200 and v["state"] in ("ok", "waiting"), name, p, json.dumps(v)[:300])
        m.qmp("system_powerdown")
        check(m.ended(180), name, "it turns off in order")
    finally:
        m.cut()


def inside(name, path):
    """What is on the drive: what has to be there, what must not, and what no other node may have."""
    loop, at, group = sh("losetup", "--find", "--show", "-P", path), f"{WORK}/mnt", None
    os.makedirs(at, exist_ok=True)
    try:
        sh("udevadm", "settle")
        group = sh("pvs", "--noheadings", "-o", "vg_name", f"{loop}p3")
        sh("vgchange", "-ay", group)
        sh("mount", "-o", "ro,noload", f"/dev/{group}/system", at)

        def read(f):
            with open(f"{at}/{f}", errors="replace") as x:
                return x.read()

        menu = re.findall(r"^\s*(?:menuentry|submenu) '([^']*)", read("boot/grub/grub.cfg"), re.M)
        check(menu and "Oxhive" in menu[0] and "debian" not in "".join(menu).lower(), name, "the menu has our name", menu[:3])
        gone = [f for f in ("usr/lib/oxhive-install", "etc/lvm/lvmlocal.conf", "root/pool", "usr/share/initramfs-tools/scripts/live") if os.path.lexists(f"{at}/{f}")]
        check(not gone, name, "nothing of the installer stays", gone)
        check('XKBLAYOUT="es"' in read("etc/default/keyboard"), name, "the keyboard is the one asked for")
        apt = "".join(read("etc/apt/" + "/".join(p)) for p in [("sources.list",)] + [(d, f) for d in ("apt.conf.d", "preferences.d") for f in sorted(os.listdir(f"{at}/etc/apt/{d}"))])
        check("Check-Valid-Until" not in apt and "snapshot" not in apt, name, "its packages come from today's archive, and an old list is refused")
        r = sh("chroot", at, "dpkg-query", "-W", "-f", "${Package} ${Section}\\n")
        other = sorted(x.split()[0] for x in r.splitlines() if re.search(r" (contrib|non-free)", x))
        check(other == ["firmware-bnx2", "firmware-bnx2x", "firmware-qlogic", "firmware-realtek"], name, "of what is not free, only the four of firmware", other)
        log = read("var/log/oxhive-install.log")
        check(PASSWORD not in log and HASH not in log, name, "neither the password nor its hash is in the log")
        return {f: hashlib.sha256(read(f).encode()).hexdigest() for f in ("etc/machine-id", "etc/ssh/ssh_host_ed25519_key.pub")}
    finally:
        subprocess.run(["umount", at], stderr=subprocess.DEVNULL)
        if group:
            subprocess.run(["vgchange", "-an", group], stdout=subprocess.DEVNULL)
        sh("losetup", "-d", loop)


def nowhere(name, path):
    r = subprocess.run(["grep", "-qaF", "-e", PASSWORD, path]).returncode
    check(r == 1, name, "the password is nowhere on the drive in clear")


def normal(firmware):
    d, other = disk(firmware), disk(firmware + "-other")
    put(other)
    before, disks = digest(other), [(d, "DISK1"), (other, "OTHER")]
    if not installs(firmware, disks, firmware):
        return None
    one = inside(firmware, d)
    works(firmware + "-node", disks, firmware)
    check(digest(other) == before, firmware, "the other drive is the same")
    nowhere(firmware, d)
    return one


def bios():
    one = normal("bios")
    # A second node of the same image.
    d = disk("second")
    if one and installs("second", [(d, "DISK1")]):
        two = inside("second", d)
        works("second-node", [(d, "DISK1")], machine=False)
        check(all(one[k] != two[k] for k in one) and len(set(prints)) == len(prints) == 2, "two nodes of the same image share no key")


def refused():
    empty, full, small, old = disk("empty"), disk("full"), disk("small", 4 * GIB), disk("old", 20 * GIB)
    put(full, 0)
    sh("mkfs.ext4", "-qF", "-L", "photos", old)
    all_ = [(empty, "DISK1"), (full, "FULL"), (small, "SMALL"), (old, "OLD")]
    before = [digest(f) for f, _ in all_]
    for name, why, a, serial, twin in (
        ("full", "is not empty: it has something that is not recognised", answers("FULL"), None, False),
        ("old", "called 'photos'", answers("OLD"), None, False),
        ("small", "too small", answers("SMALL", True), None, False),
        ("missing", "no drive with the serial number NONE", answers("NONE", True), None, False),
        ("unknown-word", "not known: colour", answers(more='colour = "red"'), None, False),
        ("in-clear", "not the hash of a password", answers().replace(HASH, "a password in clear"), None, False),
        ("bad-network", "The network is not right", answers(net='address = "192.0.2.10"'), None, False),
        ("own-drive", "the installer started from it", answers("ANSWERS", True), "ANSWERS", False),
        ("twice", "There are 2 drives", answers("DISK1", True), None, True),
    ):
        m = Machine("refused-" + name, all_ + ([(disk("twin"), "DISK1")] if twin else []), image=IMAGE, answers=a, answers_serial=serial)
        r = m.until(["OXHIVE-INSTALL stopped", "OXHIVE-INSTALL done"], 300)
        time.sleep(1)
        if not check(r == "OXHIVE-INSTALL stopped" and why in m.text(), "refused", name, r, (re.findall(r"stopped: (.*)", m.text()) or [""])[0]):
            tail(m)
        m.cut()
        if not check([digest(f) for f, _ in all_] == before, "refused", name, "no drive has changed"):
            return


def offline():
    d = disk("offline")
    if not installs("offline", [(d, "DISK1")], cable=False):
        return
    m = Machine("offline-node", [(d, "DISK1")], cable=False)
    t = time.time()
    check(m.until(["has no address on the network"], 400), "offline", "the console says that there is no address", f"{time.time() - t:.0f} s")
    m.qmp("set_link", name="card", up=True)
    if not check(m.login(180), "offline", "with a cable, the page answers without restarting"):
        tail(m)
    check(wait(lambda: ":8443" in m.text(), 60), "offline", "and the console shows it")
    m.cut()


def cuts():
    """The plug is pulled while it installs, each time at another moment."""
    d, other = disk("cuts"), disk("cuts-other")
    put(other)
    before, empty = digest(other), digest(d)
    disks = [(d, "DISK1"), (other, "OTHER")]
    m = Machine("cut-early", disks, image=IMAGE, answers=answers())
    m.until(["Linux version"], 120)
    time.sleep(3)
    m.cut()
    check("Erasing" not in m.text() and digest(d) == empty, "cuts", "before it begins, nothing is written")

    m = Machine("cut-whole", disks, image=IMAGE, answers=answers())
    begins = check(m.until(["Erasing", "stopped"], 300) == "Erasing", "cuts", "it begins")
    t = time.time()
    good = begins and m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200) == "OXHIVE-INSTALL done"
    whole = time.time() - t
    m.cut()
    if not check(good, "cuts", f"without cuts it takes {whole:.0f} s"):
        return tail(m)
    # More of them near the end, where the loader is.
    moments = [0.02, 0.05, 0.1, 0.2, 0.35, 0.5, 0.65, 0.75, 0.82, 0.87, 0.91, 0.94, 0.96, 0.98, 1.0]
    started = 0
    for n, x in enumerate(moments):
        name = f"cut at {x:.0%}"
        disk("cuts")
        m = Machine(f"cut-{n}", disks, image=IMAGE, answers=answers())
        check(m.until(["Erasing", "stopped"], 300) == "Erasing", "cuts", name, "it had begun")
        time.sleep(whole * x)
        m.cut()
        # It either works, or does not start: never something halfway.
        m = Machine(f"cut-{n}-after", disks)
        if m.until(["Linux version"], 40):
            started += 1
            if not check(m.login(300), "cuts", name, "it starts, so it has to work"):
                tail(m, 60)
        else:
            check(True, "cuts", name, "it does not start")
        m.cut()
        # And over what is left it can be installed again.
        if n % 3 == 0 and installs(f"cut-{n}-again", disks, erase=True):
            works(f"cut-{n}-node", disks, machine=False)
    print(f"     of {len(moments)} cuts, after {started} it started")
    check(digest(other) == before, "cuts", "the other drive is the same")


def first():
    """The plug is pulled in the first start, while the keys are made."""
    d = disk("first")
    if not installs("first", [(d, "DISK1")], more=as_root()):
        return
    whole = d + ".whole"
    sh("cp", "--sparse=always", d, whole)
    for after in (2, 4, 6, 8, 10, 13, 16, 20):
        sh("cp", "--sparse=always", whole, d)
        m = Machine(f"first-{after}", [(d, "DISK1")])
        m.until(["Linux version"], 60)
        time.sleep(after)
        m.cut()
        works(f"first-{after}-next", [(d, "DISK1")], machine=False)
    os.rename(whole, d)
    m = Machine("first-memory", [(d, "DISK1")])
    if check(m.login(300), "first", "the page answers, to look at the memory"):
        memory(m)
    m.cut()


# By itself, after whoever came in has gone out.
MEMORY = """exec >/dev/ttyS0
echo; echo @memory
grep -E "^Mem(Total|Available):" /proc/meminfo
for p in /proc/[0-9]*; do
n=$(tr "\\0" " " <$p/cmdline | grep -oE "/usr/lib/oxhive/[a-z-]+" | head -n 1)
[ -z "$n" ] || echo $(basename $n) $(sed -nE "s/^Pss(_Anon)?: +([0-9]+) kB/\\2/p" $p/smaps_rollup)
done 2>/dev/null
echo @memory ends"""


def memory(m):
    """How much an installed node uses without machines, after two quiet minutes. It only says it."""
    if not check(m.root(), m.name, "root comes in by the console"):
        return tail(m)
    m.run(f"cat >/root/memory.sh <<'E'\n{MEMORY}\nE")
    code, said = m.run("systemd-run -q --on-active=130 --timer-property=AccuracySec=1s sh /root/memory.sh")
    m.type("exit\r")
    if not check(code == 0 and m.until(["@memory ends"], 240), m.name, "the memory is measured", said):
        return tail(m)
    lines = [x.split() for x in m.text().split("@memory\n")[1].split("@memory ends")[0].splitlines()]
    total, free = (next(int(x[1]) for x in lines if x and x[0] == k) for k in ("MemTotal:", "MemAvailable:"))
    ours = sorted(((x[0], int(x[1]), int(x[2])) for x in lines if len(x) == 3 and x[0].startswith("oxhive")), key=lambda x: -x[1])
    check(ours, m.name, "the memory of each module is known")
    show = lambda name, *of: print(f"     {name:<34}" + "".join(f"{x / 1024:>10.1f}" for x in of), flush=True)
    print(f"     Memory without machines, MiB{'':<6}{'Pss':>10}{'Pss_Anon':>10}")
    for x in ours:
        show(*x)
    show("all of Oxhive", *(sum(x[k] for x in ours) for k in (1, 2)))
    show("the whole node (total - available)", total - free)
    show("of", total)


# What it is, how begins the question that the installer says that is on the screen, and the keys. Without the second,
# the same page goes on with another look.
IN_TEXT = (
    ("language", "Language", ["ret"]),
    ("keyboard", "Keyboard", ["ret"]),
    ("the drives", "Which drive?", ["down", "down", "ret"]),
    ("the drive with something asks for its number", "QEMU HARDDISK, 26 GB, serial number FULL1234", [*"xxxx", "ret"]),
    ("it was not accepted", "That is not it. Nothing was erased.", ["ret"]),
    ("the drives again", "Which drive?", ["down", "ret"]),
    ("network card", "Network card", ["ret"]),
    ("address", "Address of the node", ["ret"]),
    ("name", "Name of the node", ["ret"]),
    ("password", "Password of the administrator", [*PASSWORD, "ret"]),
    ("password again", "The same password again", [*PASSWORD, "ret"]),
    # What is chosen at first is to start again.
    ("the summary", "Name: oxhive-0001", ["tab", "ret"]),
)
WITH_GRAPHICS = (
    ("language and keyboard", "Language", ["tab", "tab", "tab", "ret"]),
    ("no drive is chosen: it does not go on", "Drive", ["ret", "ret", "down", "down"]),
    ("the drive with something is chosen", None, ["ret"]),
    ("it asks for its number", "NotEmpty", [*"xxxx", "ret"]),
    ("it was not accepted", None, ["esc"]),
    ("the drives again", "Drive", ["up"]),
    ("the empty drive is chosen", None, ["ret"]),
    ("network", "Network", ["ret"]),
    ("name and password", "Access", ["tab", *PASSWORD, "tab", *PASSWORD]),
    ("the same password twice", None, ["ret"]),
    ("the summary", "Review", ["right"]),
    ("the button that erases", None, ["ret"]),
)


def blind():
    """Without a screen that can be drawn on, the questions are in text by themselves."""
    d = disk("blind")
    for name, vga, pick in (("no screen", "none", 0), ("the simple graphics of BIOS", "std", 3), ("asked for in the menu", "std", 1)):
        m = Machine("blind", [(d, "DISK1")], image=IMAGE, vga=vga)
        time.sleep(4)
        for k in ["down"] * pick + ["ret"]:
            m.qmp("send-key", keys=[{"type": "qcode", "data": k}])
            time.sleep(0.3)
        r = m.until(["on the screen, in text", "on the screen, with graphics"], 200)
        check(r == "on the screen, in text", "blind", name, r)
        m.cut()


def person(m, name, steps, pick=0):
    """Answers as a person, by the keyboard, looking at each screen before. True if it installs."""
    shots = 0

    def screen():
        m.qmp("screendump", filename=f"{WORK}/screen.ppm")
        with open(f"{WORK}/screen.ppm", "rb") as f:
            return f.read()

    def keep(b):
        nonlocal shots
        with open(f"{WORK}/asked-{name}-{shots:02}.ppm", "wb") as f:
            f.write(b)
        shots += 1

    def ours(b):
        """Our white page with letters and the blue of what is chosen or the red of what erases, and not the text of the start."""
        if steps is not WITH_GRAPHICS:
            return True
        head = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", b)
        body = b[head.end():]
        seen = [body[k:k + 3] for k in range(0, len(body) - 2, 3 * 7)]
        part = lambda *c: sum(x == bytes(c) for x in seen) / len(seen)
        return part(255, 255, 255) > 0.3 and part(0x1B, 0x1B, 0x1D) > 0.0003 and part(0x0A, 0x62, 0xCF) + part(0xC6, 0x2A, 0x20) > 0.0005

    def settled(old, seconds=60):
        """Waits for a screen of ours that is not the old one and does not change. The cursor blinks: few bytes."""
        apart = lambda a, b: len(a) != len(b) or sum(x != y for x, y in zip(a[::97], b[::97])) > 40
        end = time.time() + seconds
        while time.time() < end:
            a = screen()
            time.sleep(1.5)
            b = screen()
            if (old is None or apart(old, b)) and not apart(a, b) and ours(b):
                keep(b)
                return b
        # What there was, to see why.
        keep(screen())
        return None

    def keys(all_):
        for c in all_:
            m.qmp("send-key", keys=[{"type": "qcode", "data": {"-": "minus"}.get(c, c)}])
            time.sleep(0.1)

    if pick:
        time.sleep(4)
        keys(["down"] * pick + ["ret"])
    how = "with graphics" if steps is WITH_GRAPHICS else "in text"
    if not check(m.until([f"on the screen, {how}"], 200), name, "the questions are", how):
        return tail(m)
    said = lambda: re.findall(r"^asks: (.*)$", m.text(), re.M)
    now, known = None, 0
    for what, question, k in steps:
        if question:
            # Exactly the next one: another one in between is a failure too.
            wait(lambda: len(said()) > known, 60, 0.3)
            known += 1
        now = settled(now)
        last = said()
        right = now and len(last) == known and (not question or last[-1].startswith(question))
        if not check(right and "Erasing" not in m.text(), name, what, "" if right else f"{'the screen changed' if now else 'the screen did not change'}, and the questions were {last}"):
            return tail(m)
        keys(k)
    r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
    settled(None)
    if not check(r == "OXHIVE-INSTALL done", name, "it installs", r):
        return tail(m)
    keys(["ret"])
    return True


def asked(name="asked", firmware="bios", steps=WITH_GRAPHICS, pick=0):
    """With the questions, answered by the keyboard. The pictures of the screen stay in the folder of work."""
    d, full = disk(name), disk(name + "-full")
    sh("mkfs.ext4", "-qF", "-L", "photos", full)
    before = digest(full)
    m = Machine(name, [(full, "FULL1234"), (d, "DISK1")], firmware, image=IMAGE)
    try:
        if not person(m, name, steps, pick):
            return
        check(m.ended(90), name, "and it restarts when it is told")
    finally:
        m.cut()
    check(digest(full) == before, name, "the drive with something is the same")
    nowhere(name, d)
    m = Machine(name + "-node", [(d, "DISK1"), (full, "FULL1234")], firmware)
    if not check(m.login(300), name, "the typed password opens the page"):
        tail(m)
    m.cut()


def serial():
    """The questions by the serial port, without a screen."""
    d = disk("serial")
    m = Machine("serial", [(d, "DISK1")], image=IMAGE, vga="none")
    try:
        # The menu goes by there too. One more down than needed would be another way of starting.
        check(m.until(["Install Oxhive"], 60), "serial", "the menu is there")
        m.writes("\x0e\x0e\r")
        if not check(m.until(["are here, in text"], 200), "serial", "the questions are there"):
            return tail(m)
        for wait_for, answer in (("Language", "\r"), ("Keyboard", "\r"), ("Which drive", "\x1b[B\r"), ("Network card", "\r"), ("Address of the node", "\r"), ("Name of the node", "\r"), ("Password of the", PASSWORD + "\r"), ("same password again", PASSWORD + "\r"), ("Nothing has been written", "\t\r")):
            if not check(m.until([wait_for], 60), "serial", wait_for):
                return tail(m)
            time.sleep(1.5)
            m.writes(answer)
        check(m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200) == "OXHIVE-INSTALL done", "serial", "it installs") or tail(m)
    finally:
        m.cut()
    # Nobody changed the name that is proposed.
    works("serial-node", [(d, "DISK1")], machine=False, called="oxhive-" + MAC.replace(":", "")[-4:])


def prepare(image, hash_with, work):
    global IMAGE, WORK, HASH
    IMAGE, WORK = os.path.abspath(image), os.path.abspath(work)
    os.makedirs(WORK, exist_ok=True)
    HASH = subprocess.run([hash_with, "hash-password"], input=PASSWORD + "\n", stdout=subprocess.PIPE, text=True, check=True).stdout.strip()


def everything(cases, known):
    for c in cases:
        print(f"== {c}", flush=True)
        known[c]()
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))


CASES = {"bios": bios, "uefi": lambda: normal("uefi"), "secure": lambda: normal("secure"), "refused": refused, "offline": offline, "asked": asked, "uefi-asked": lambda: asked("uefi-asked", "uefi"), "text": lambda: asked("text", steps=IN_TEXT, pick=1), "blind": blind, "serial": serial, "cuts": cuts, "first": first}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--image", required=True)
    p.add_argument("--hash-with", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    prepare(a.image, a.hash_with, a.work)
    everything(a.cases, CASES)
