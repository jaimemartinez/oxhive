#!/usr/bin/env python3
"""Trial of the image that installs a node, in test machines with virtual drives.

    sudo packaging/iso/trial.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

Needs KVM, qemu-system-x86, ovmf, xorriso, lvm2, mdadm and root, to look at the virtual drives. Only for a computer that is
thrown away after."""
import argparse, contextlib, errno, functools, glob, hashlib, http.client, http.server, json, mmap, os, random, re, secrets, shutil, socket, ssl, struct, subprocess, sys, tempfile, threading, time, traceback

sys.dont_write_bytecode = True
import thin

GIB = 1 << 30
# What the installer asks for.
SMALLEST = 16 * GIB
PASSWORD = "trial-" + secrets.token_hex(8)
MAC = "02:00:00:00:00:01"
OVMF = "/usr/share/OVMF"
failed = []
broke = []
# The computers that were started.
started = []
prints = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return bool(good)


class Broke(Exception):
    """The trial could not look: it proves nothing, neither good nor bad."""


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
    """Below those that the system gives to whoever goes out, which could take it before QEMU does."""
    while True:
        port = random.randrange(20000, 32000)
        with socket.socket() as s, contextlib.suppress(OSError):
            s.bind(("127.0.0.1", port))
            return port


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


# How a drive is connected: what it hangs from, and itself.
HOW = {
    "sata": (None, "ide-hd,bus=ide.{n}"),
    # Behind a port of its own, as in a server. Straight on the main bus, with 3 GiB, SeaBIOS 1.16.3 cannot reach it.
    "nvme": ("pcie-root-port,id=port{n},chassis=1{n},slot=1{n}", "nvme,bus=port{n}"),
    "virtio": (None, "virtio-blk-pci"),
    # Every SAS drive has a WWN, which is its address: without one, Linux does not see it.
    "sas": ("mptsas1068,id=sas", "scsi-hd,bus=sas.0,scsi-id={n},wwn=0x5000c500a1b2c30{n}"),
    "raid": ("megasas,id=raid", "scsi-hd,bus=raid.0,scsi-id={n}"),
    "usb": ("qemu-xhci,id=usb", "usb-storage,bus=usb.0"),
    # The only one here that can be taken out and put back while it runs.
    "scsi": (None, "scsi-hd,bus=scsi.0,id=disk{n}"),
}
# What starts QEMU: that of this computer, or that of the system in another folder.
QEMU = ["qemu-system-x86_64"]
LARGE = ",logical_block_size=4096,physical_block_size=4096"


class Machine(Page):
    """A computer with its drives, as [(file, serial number, how)]. `how` is one of HOW, SATA if it is not said, with "4k" after it
    for sectors of 4096 bytes. `log`: what is written to the first one goes there too, in its order. Its card is alone with this computer, or in the network
    of the interface `tap`, with that address. `tpm`: the folder of its TPM, made of software; without it, it has none.
    `kernel`: what it starts with, as (kernel, initrd, options), without asking its firmware. `net`: more for the network of QEMU, such as its addresses. `mac`: of its card.
    `vars_`: the file of what its UEFI keeps, if it is not that of the first drive. Without `order`, only its firmware says which drive it starts from.
    `limits`: how fast each drive is at the most, as QEMU says it."""

    chip = None

    def __init__(self, name, disks, firmware="bios", image=None, answers=None, cable=True, answers_serial=None, vga="std", tap=None, stick=False, log=None, tpm=None, kernel=None, net="", mac=MAC, vars_=None, order=True, limits=""):
        super().__init__(*((tap[1], 8443) if tap else ("127.0.0.1", free_port())), PASSWORD)
        self.name = name
        self.serial, path = f"{WORK}/{name}.log", f"{WORK}/qmp"
        open(self.serial, "w").close()
        for old in (path, path + "-serial"):
            if os.path.exists(old):
                os.remove(old)
        self.port_file = path + "-serial"
        a = [*QEMU, "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "3072", "-display", "none", "-vga", vga, "-no-reboot"]
        a += ["-machine", "q35,smm=on" if firmware == "secure" else "q35", "-chardev", f"socket,id=s,path={path}-serial,server=on,wait=off,logfile={self.serial}", "-serial", "chardev:s"]
        a += ["-qmp", f"unix:{path},server=on,wait=off", "-S", "-device", "virtio-scsi-pci,id=scsi"]
        a += ["-netdev", f"tap,id=n,ifname={tap[0]},script=no,downscript=no" if tap else f"user,id=n,hostfwd=tcp:127.0.0.1:{self.port}-:8443{net}", "-device", f"virtio-net-pci,id=card,netdev=n,mac={mac}"]
        if firmware != "bios":
            code, own = (".secboot", ".ms") if firmware == "secure" else ("", "")
            kept = vars_ or disks[0][0] + ".vars"
            if not os.path.exists(kept):
                shutil.copy(f"{OVMF}/OVMF_VARS_4M{own}.fd", kept)
            a += ["-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={OVMF}/OVMF_CODE_4M{code}.fd", "-drive", f"if=pflash,format=raw,unit=1,file={kept}"]
            if firmware == "secure":
                a += ["-global", "driver=cfi.pflash01,property=secure,value=on"]
        if kernel:
            a += ["-kernel", kernel[0], "-initrd", kernel[1], "-append", kernel[2]]
        if tpm:
            at = f"{os.path.dirname(tpm)}/sock"
            with contextlib.suppress(FileNotFoundError):
                os.remove(at)
            os.makedirs(tpm, exist_ok=True)
            # It ends when QEMU lets go of it.
            self.chip = subprocess.Popen(["swtpm", "socket", "--tpm2", "--terminate", "--tpmstate", f"dir={tpm}", "--ctrl", f"type=unixio,path={at}"])
            started.append(self.chip)
            if not wait(lambda: os.path.exists(at) or self.chip.poll() is not None, 20, 0.1) or self.chip.poll() is not None:
                raise Broke(f"{name}: the TPM of software does not start")
            a += ["-chardev", f"socket,id=t,path={at}", "-tpmdev", "emulator,id=tpm0,chardev=t", "-device", "tpm-crb,tpmdev=tpm0"]
        hubs = ["qemu-xhci,id=usb", "usb-bot,id=stick,bus=usb.0,serial=STICK"] if image and stick else []
        for n, (f, serial, *how) in enumerate(disks):
            how = how[0] if how else "sata"
            hub, device = HOW[how.removesuffix("4k")]
            hub = hub and hub.format(n=n)
            if hub and hub not in hubs:
                hubs.append(hub)
            if log and n == 0:
                open(log, "w").close()
                a += ["-drive", f"driver=blklogwrites,if=none,id=d0,cache=writeback,discard=unmap,file.driver=raw,file.file.driver=file,file.file.filename={f},log.driver=file,log.filename={log},log-sector-size=512"]
            else:
                # One of the device mapper is read past the memory of this computer, or it would give back what that drive lost.
                a += ["-drive", f"file={f},format=raw,if=none,id=d{n},cache={'none' if f.startswith('/dev/') else 'writeback'},discard=unmap{limits and ',' + limits}"]
            a += ["-device", f"{device.format(n=n)},drive=d{n},serial={serial}{f',bootindex={2 + n}' if order else ''}{LARGE if how.endswith('4k') else ''}"]
        # Before what hangs from them.
        at = a.index("-S") + 1
        a[at:at] = [x for h in hubs for x in ("-device", h)]
        if image and stick:
            # As large as those that people have: it could be installed there.
            if stick != "small":
                at = f"{WORK}/{name}-stick.img"
                sh("cp", "--sparse=always", image, at)
                os.truncate(at, 30_752_000_000)
                image = stick = at
            a += ["-drive", f"file={image},format=raw,snapshot=on,if=none,id=i", "-device", "scsi-hd,bus=stick.0,drive=i,vendor=Example,product=USB Flash Disk,serial=STICK,bootindex=1"]
        elif image:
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
        started.append(self.p)
        self.s = socket.socket(socket.AF_UNIX)
        if not wait(lambda: self.p.poll() is not None or self.s.connect_ex(path) == 0, 20, 0.1) or self.p.poll() is not None:
            raise Broke(f"{name}: QEMU does not start")
        if image and stick not in (False, "small"):
            # It has it open, and nobody else needs it.
            os.remove(stick)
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

    def connects(self, path, serial, **more):
        """One more drive, while it runs."""
        self.late = getattr(self, "late", 0) + 1
        node = f"late{self.late}"
        for r in (self.qmp("blockdev-add", **{"driver": "raw", "node-name": node, "file": {"driver": "host_device" if path.startswith("/dev/") else "file", "filename": path}}), self.qmp("device_add", driver="scsi-hd", bus="scsi.0", drive=node, serial=serial, id=node, **more)):
            if "error" in r:
                raise Broke(f"{self.name}: the drive is not connected: {r['error']}")
        return node

    def takes(self, id_):
        """Somebody pulls out a drive, of those of `scsi`, while it runs."""
        r = self.qmp("device_del", id=id_)
        if "error" in r:
            raise Broke(f"{self.name}: the drive is not taken out: {r['error']}")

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
        # Its folder may be for the next one.
        if self.chip and not wait(lambda: self.chip.poll() is not None, 10, 0.1):
            self.chip.kill()
            self.chip.wait()

    def ended(self, seconds):
        try:
            self.p.wait(seconds)
            return True
        except subprocess.TimeoutExpired:
            return False

    # ---- its console ----

    def root(self, seconds=120):
        """Comes in as root by the serial port. Only with `as_root` in the answers: without it nobody can. Each thing is written when
        the console asks for it: the prompt is drawn again when the address or the fingerprint changes, and what was half written is lost."""
        self.writes("")
        plain = lambda t: re.sub(r"\x1b(\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\))", "", t)

        def says(what, seen, seconds):
            at = len(self.text())
            self.type(what + "\r")
            return wait(lambda: re.search(seen, plain(self.text()[at:]), re.M), seconds, 0.2)
        end, refused = time.time() + seconds, 0
        while time.time() < end:
            if not says("", r"login: \Z", 10) or not says("root", r"^Password: \Z", 10) or not (r := says(PASSWORD, r"^root@.*# |Login incorrect", 20)):
                continue
            if r[0] == "Login incorrect":
                refused += 1
                # A letter that was lost does not repeat itself so much. This would be of the node.
                if refused == 3:
                    return False
                continue
            # A shell that does not write back what it is told.
            says("exec sh", r"^# \Z", 10)
            self.type("stty -echo; PS1=; PS2=\r")
            time.sleep(1)
            try:
                if self.run("true", 10)[0] == 0:
                    return True
            except TimeoutError:
                pass
            # Out of whatever it is, to begin again.
            self.type("\x03\x04")
            time.sleep(2)
        tail(self)
        raise Broke(f"{self.name}: the trial could not come in by the console")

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


# None of them is UTC, and two are at half an hour.
ZONES = {"bios": "America/Bogota", "uefi": "Asia/Kolkata", "secure": "Australia/Adelaide"}


def answers(drive="DISK1", erase=False, more="", net='address = "dhcp"', zone=ZONES["bios"]):
    return f"name = \"trial1\"\nkeyboard = \"es\"\ntimezone = \"{zone}\"\npassword_hash = '{HASH}'\ndrives = {json.dumps([drive] if isinstance(drive, str) else list(drive))}\nerase = {str(erase).lower()}\nafter = \"poweroff\"\n{more}\n[network]\n{net}\n"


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


def installs(name, disks, firmware="bios", erase=False, cable=True, stick=False, log=None, **more):
    """Installs with the file of answers until it turns itself off."""
    m = Machine(name, disks, firmware, image=IMAGE, answers=answers(erase=erase, **more), cable=cable, stick=stick, log=log)
    try:
        t = time.time()
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
        if not check(r == "OXHIVE-INSTALL done", name, "it installs", r, f"{time.time() - t:.0f} s"):
            tail(m)
            return False
        return check(m.ended(90), name, "it turns itself off")
    finally:
        m.cut()


def works(name, disks, firmware="bios", machine=True, called="trial1", kernel=None):
    """Starts without the image: the page answers, the screen shows its fingerprint, and a machine starts."""
    m = Machine(name, disks, firmware, kernel=kernel)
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


MD = "/dev/md97"


@contextlib.contextmanager
def opened(path, sector=512):
    """The system of a drive, and the partition that it starts from: (folder, folder). Nothing is written to it, not even to the half of
    its mirror, which would no longer be the same as the other one."""
    loop, at, start, group = sh("losetup", "--find", "--show", "-P", "--sector-size", str(sector), path), f"{WORK}/mnt", f"{WORK}/mnt-start", None
    os.makedirs(at, exist_ok=True)
    os.makedirs(start, exist_ok=True)
    try:
        sh("udevadm", "settle")
        sh("mdadm", "--assemble", "--run", "--readonly", "--config=/dev/null", MD, f"{loop}p3", stderr=subprocess.STDOUT)
        group = sh("pvs", "--noheadings", "-o", "vg_name", MD)
        sh("vgchange", "-ay", "--config", f'activation {{ auto_activation_volume_list=[] read_only_volume_list=["{group}"] }}', group)
        sh("mount", "-o", "ro,noload", f"/dev/{group}/system", at)
        sh("mount", "-o", "ro", f"{loop}p2", start)
        yield at, start
    finally:
        for x in (at, start):
            subprocess.run(["umount", x], stderr=subprocess.DEVNULL)
        if group:
            subprocess.run(["vgchange", "-an", group], stdout=subprocess.DEVNULL)
        subprocess.run(["mdadm", "--quiet", "--stop", MD], stderr=subprocess.DEVNULL)
        sh("losetup", "-d", loop)


def menu_of(start):
    """The menu of now of a partition to start from."""
    of = {}
    for f in ("start.env", "start2.env"):
        with open(f"{start}/oxhive/{f}") as x:
            said = dict(l.split("=", 1) for l in x.read().splitlines() if "=" in l)
        if int(said["oxhive_life"]) >= int(of.get("oxhive_life", 0)):
            of = said
    with open(f"{start}/oxhive/menu-{of['oxhive_menu']}.cfg") as x:
        return x.read(), of


def inside(name, path, sector=512, zone=ZONES["bios"], keyboard="es"):
    """What is on the drive: what has to be there, what must not, and what no other node may have."""
    with opened(path, sector) as (at, start):
        def read(f):
            with open(f"{at}/{f}", errors="replace") as x:
                return x.read()

        menu = re.findall(r"^\s*(?:menuentry|submenu) '([^']*)", menu_of(start)[0], re.M)
        check(menu and "Oxhive" in menu[0] and "debian" not in "".join(menu).lower(), name, "the menu has our name", menu[:3])
        gone = [f for f in ("usr/lib/oxhive-install", "etc/lvm/lvmlocal.conf", "root/pool", "usr/share/initramfs-tools/scripts/live") if os.path.lexists(f"{at}/{f}")]
        check(not gone, name, "nothing of the installer stays", gone)
        check(f'XKBLAYOUT="{keyboard}"' in read("etc/default/keyboard"), name, "the keyboard is the one asked for")
        link = os.readlink(f"{at}/etc/localtime")
        check(link == f"/usr/share/zoneinfo/{zone}" and os.path.isfile(at + link) and read("etc/timezone") == zone + "\n", name, "the time zone is the one asked for", link)
        apt = "".join(read("etc/apt/" + "/".join(p)) for p in [("sources.list",)] + [(d, f) for d in ("apt.conf.d", "preferences.d") for f in sorted(os.listdir(f"{at}/etc/apt/{d}"))])
        check("Check-Valid-Until" not in apt and "snapshot" not in apt, name, "its packages come from today's archive, and an old list is refused")
        r = sh("chroot", at, "dpkg-query", "-W", "-f", "${Package} ${Section}\\n")
        other = sorted(x.split()[0] for x in r.splitlines() if re.search(r" (contrib|non-free)", x))
        check(other == ["firmware-bnx2", "firmware-bnx2x", "firmware-qlogic", "firmware-realtek"], name, "of what is not free, only the four of firmware", other)
        kernels = [os.path.basename(f) for f in glob.glob(f"{at}/boot/vmlinuz-*") + glob.glob(f"{at}/boot/initrd.img-*")]
        version = kernels[0].split("-", 1)[1] if kernels else "none"
        check(sorted(kernels) == [f"initrd.img-{version}", f"vmlinuz-{version}"], name, "it has its own kernel, and what it starts with", kernels)
        check(not (bad := list(thin.verify(at, f"linux-image-{version}", "shim-signed", "grub-efi-amd64-signed"))), name, "the kernel and the loaders are those of their packages", bad[:5])
        check(not (bad := list(thin.there(at, thin.rules()))), name, "what is left out is not there", len(bad), bad[:3])
        log = read("var/log/oxhive-install.log")
        print("     what took longest:", "; ".join(f"{t} s {c[:60]}" for c, t in re.findall(r"^[$#] (.*?)(?: -> 0)?, ([0-9.]+) s$", log, re.M) if float(t) > 4), flush=True)
        check(PASSWORD not in log and HASH not in log, name, "neither the password nor its hash is in the log")
        return {f: hashlib.sha256(read(f).encode()).hexdigest() for f in ("etc/machine-id", "etc/ssh/ssh_host_ed25519_key.pub")}


def starts_with(name, path, sector):
    """Its own kernel, with what its menu gives it. A real SAS card brings what a computer needs to start from its drives. That of QEMU does not, and
    neither SeaBIOS nor the UEFI of Ubuntu see them. So the menu is not tried here, but whether the system that was installed finds its drive is."""
    with opened(path, sector) as (_, start):
        text, of = menu_of(start)
        id_, options = re.search(r"^\s*oxhive_start '([^']+)' (.*)$", text, re.M).groups()
        options = " ".join(re.findall(r"'([^']*)'", options)) + f" oxhive.half={of['oxhive_half']}"
        files = []
        for x in ("vmlinuz", "initrd"):
            files.append(f"{WORK}/{name}-{x}")
            shutil.copy(f"{start}/oxhive/k/{id_}/{x}", files[-1])
        print(f"     {name}: its firmware does not see SAS drives here, so it starts by hand with {id_} {options}", flush=True)
        return *files, options


def nowhere(name, path):
    r = subprocess.run(["grep", "-qaF", "-e", PASSWORD, path]).returncode
    check(r == 1, name, "the password is nowhere on the drive in clear")


def normal(firmware):
    d, other = disk(firmware), disk(firmware + "-other")
    put(other)
    before, disks = digest(other), [(d, "DISK1"), (other, "OTHER")]
    if not installs(firmware, disks, firmware, zone=ZONES[firmware]):
        return None
    one = inside(firmware, d, zone=ZONES[firmware])
    works(firmware + "-node", disks, firmware)
    check(digest(other) == before, firmware, "the other drive is the same")
    nowhere(firmware, d)
    return one


def drives(firmware, *hows):
    """The image on a USB stick, and the drive connected in each way, with another one that has something."""
    said = subprocess.run([*QEMU, "--version"], stdout=subprocess.PIPE, text=True).stdout
    if "raid" in hows and int(re.search(r"version (\d+)", said)[1]) < 9:
        raise Broke("the RAID card of a QEMU before version 9 fails in every read, so it needs a newer one: --system")
    for how in hows:
        name = f"{firmware}-{how}"
        d, other = disk(name), disk(name + "-other", 2 * GIB)
        put(other)
        before, disks = digest(other), [(d, "DISK1", how), (other, "OTHER", "usb" if how == "sata" else "sata")]
        if installs(name, disks, firmware, stick=True):
            sector = 4096 if how.endswith("4k") else 512
            inside(name, d, sector)
            # With that card, SeaBIOS does not even start a kernel that it is handed: nothing comes out. The system that is tried is the same one.
            sas = how.startswith("sas")
            works(name + "-node", disks, "uefi" if sas else firmware, kernel=starts_with(name, d, sector) if sas else None)
            check(digest(other) == before, name, "the other drive is the same")
        for f in (d, other):
            os.remove(f)


def cannot():
    """What this computer could not start from, or is the image itself, is refused with nothing written."""
    for name, how, serial, why in (("nvme4k", "nvme4k", "DISK1", "cannot start from it"), ("sas4k", "sas4k", "DISK1", "cannot start from it"), ("stick", "sata", "STICK", "the installer started from it"), ("small-stick", "sata", "STICK", "the installer started from it")):
        d = disk("cannot")
        before = digest(d)
        m = Machine("cannot-" + name, [(d, "DISK1", how)], image=IMAGE, answers=answers(serial, True), stick="small" if name == "small-stick" else True)
        r = m.until(["OXHIVE-INSTALL stopped", "OXHIVE-INSTALL done"], 300)
        time.sleep(1)
        if not check(r == "OXHIVE-INSTALL stopped" and why in m.text(), "cannot", name, r, (re.findall(r"stopped: (.*)", m.text()) or [""])[0]):
            tail(m)
        m.cut()
        check(digest(d) == before, "cannot", name, "the drive has not changed")


def two(firmware="uefi"):
    """Oxhive on both drives of the same computer: each one starts by itself, with the other there or not, and does not touch it."""
    a, b = (disk("two-a"), "DISK1", "sata"), (disk("two-b"), "DISK2", "nvme")
    if not installs("two-a", [a, b], firmware):
        return
    before = digest(a[0])
    if not installs("two-b", [b, a], firmware, drive="DISK2"):
        return
    check(digest(a[0]) == before, "two", "installing on the second one does not change the first one")
    for one, other, called in ((a, b, "first"), (b, a, "second")):
        before = digest(other[0])
        works(f"two-{called}", [one, other], firmware)
        check(digest(other[0]) == before, "two", called, "the other drive is the same")
        works(f"two-{called}-alone", [one], firmware, machine=False)


# ---- Drives that say that they saved something and did not ----


class Made:
    """A drive made by the device mapper over a file. `table` is written with {0} for the file."""

    def __init__(self, name, path, *table):
        self.name, self.loop = f"oxhive-trial-{name}", sh("losetup", "--find", "--show", path)
        self.path = f"/dev/mapper/{self.name}"
        sh("dmsetup", "create", self.name, input=self.lines(table))
        # Where no udev does it.
        if not os.path.exists(self.path):
            sh("dmsetup", "mknodes", self.name)

    def lines(self, table):
        out, at = "", 0
        for size, what in table:
            out += f"{at} {size // 512} {what.format(self.loop)}\n"
            at += size // 512
        return out

    def becomes(self, *table):
        sh("dmsetup", "suspend", self.name)
        sh("dmsetup", "load", self.name, input=self.lines(table))
        sh("dmsetup", "resume", self.name)

    def given(self):
        """Sectors that it was told to write until now, whatever it did with them."""
        n = os.stat(self.path).st_rdev
        with open(f"/sys/dev/block/{os.major(n)}:{os.minor(n)}/stat") as f:
            return int(f.read().split()[6])

    def lies(self, at, turns_up=None, direct=True):
        """Whether what is written there is not there afterwards, or is also in `turns_up`. Everything is left as it was. Past the
        memory of this computer, as the machine sees it: through it any drive seems to keep everything."""
        f = os.open(self.path, os.O_RDWR | (os.O_DIRECT if direct else 0))
        # In a page of its own, as it has to be to go past the memory.
        page = mmap.mmap(-1, BLOCK)

        def read(where):
            os.preadv(f, [page], where)
            return page[:]

        def write(where, what):
            page[:] = what
            os.pwritev(f, [page], where)
            os.fsync(f)
        try:
            new, before = secrets.token_bytes(BLOCK), read(at)
            other = turns_up is not None and read(turns_up)
            write(at, new)
            lost = read(at) != new if turns_up is None else read(turns_up) == new
            if read(at) == new:
                write(at, before)
            if turns_up is not None and read(turns_up) != other:
                write(turns_up, other)
            return lost
        except OSError as e:
            if e.errno != errno.EIO:
                raise
            return True
        finally:
            os.close(f)

    def gone(self):
        sh("udevadm", "settle")
        sh("dmsetup", "remove", "--retry", self.name)
        sh("losetup", "-d", self.loop)


WHOLE = "linear {0} 0"
# It answers that everything was written, and keeps nothing from then on.
KEEPS_NOTHING = "flakey {0} 0 0 1 1 drop_writes"
BLOCK = 4096


# What each drive that lies from the beginning is made of, where it loses what is written, and where that turns up instead.
FALSE = (
    ("it has 6 GiB and says 24", ((6 * GIB, WHOLE), (18 * GIB, "zero")), 6 * GIB, None),
    ("it has 20 GiB and says 24", ((20 * GIB, WHOLE), (4 * GIB, "zero")), 20 * GIB, None),
    ("it has 16 GiB, says 24 and begins again", ((16 * GIB, WHOLE), (8 * GIB, WHOLE)), 16 * GIB + BLOCK, BLOCK),
    ("it keeps nothing", ((24 * GIB, "zero"),), 0, None),
    ("a part of it gives errors", ((10 * GIB, WHOLE), (4 * GIB, "error"), (10 * GIB, "linear {0} " + str(14 * GIB // 512))), 10 * GIB, None),
)


def lies():
    """The installer never says that it is done over a drive that did not keep what it was given."""
    size = 24 * GIB

    def blind(name, why):
        broke.append(("lies", name, why))
        print("BROKE", *broke[-1], flush=True)

    def why(m):
        return (re.findall(r"stopped: (.*)", m.text()) or [""])[0]

    for name, table, at, turns_up in FALSE:
        d = Made("lies", disk("lies", size), *table)
        if not d.lies(at, turns_up):
            blind(name, "that drive does not lie, so the installer was not tried")
            d.gone()
            continue
        # One that gives errors is not known to be empty.
        m = Machine("lies", [(d.path, "DISK1")], image=IMAGE, answers=answers(erase=True))
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
        time.sleep(1)
        if not check(r == "OXHIVE-INSTALL stopped" and ("did not keep" in why(m) or "cannot be written or read" in why(m) or "it cannot be read" in why(m)), "lies", name, why(m) or r):
            tail(m)
        m.cut()
        d.gone()
    if subprocess.run(["modprobe", "dm-flakey"]).returncode:
        raise Broke(f"the kernel {os.uname().release} has no dm-flakey, so a drive that stops keeping what is written was not tried")
    for step, after in (("Copying the system", 1), ("Copying the system", 15), ("Setting it up", 0), ("Setting it up", 4), ("Making it able to start", 0), ("Making it able to start", 0.7), ("Making it able to start", 1.5)):
        name = f"it keeps nothing from {after} s after '{step}'"
        d = Made("lies", disk("lies", size), (size, WHOLE))
        m = Machine("lies", [(d.path, "DISK1")], image=IMAGE, answers=answers())
        began = m.until([step, "OXHIVE-INSTALL stopped"], 600) == step
        time.sleep(after)
        early = "OXHIVE-INSTALL done" not in m.text()
        d.becomes((size, KEEPS_NOTHING))
        given = d.given()
        # At its end, where nothing is written after the first moment.
        lying = d.lies(size - BLOCK)
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
        time.sleep(1)
        # Without what this same trial wrote to look.
        lost = d.given() - given - BLOCK // 512
        if not began or not early:
            tail(m)
            blind(name, "it had ended before")
        elif not lying:
            blind(name, "that drive does not lie, so the installer was not tried")
        elif lost <= 0:
            blind(name, "nothing more was written, so nothing was lost")
        elif not check(r == "OXHIVE-INSTALL stopped", "lies", name, r, why(m), f"{lost} sectors were lost"):
            tail(m)
        m.cut()
        d.gone()


class Written:
    """What a computer wrote to its drive, in its order, as QEMU keeps it (the format of dm-log-writes). A drive has a memory
    of its own, that it only has to empty when it is told: the power may take away anything written after that."""

    SECTOR, FLUSH, FUA, DISCARD = 512, 1, 2, 4

    def __init__(self, path):
        self.path, self.all = path, []
        with open(path, "rb") as f:
            end, at = os.fstat(f.fileno()).st_size, self.SECTOR
            while at + self.SECTOR <= end:
                f.seek(at)
                sector, n, flags, _ = struct.unpack("<QQQQ", f.read(32))
                data = 0 if flags & self.DISCARD else n * self.SECTOR
                if at + self.SECTOR + data > end:
                    break
                self.all.append((at + self.SECTOR, sector * self.SECTOR, data, flags))
                at += self.SECTOR + data

    def until(self, size):
        """How many of them there were when the file had that size."""
        return sum(at + data <= size for at, _, data, _ in self.all)

    def safe(self, count):
        """How many of the first ones were there when the drive was last told to empty its memory."""
        return max((k + 1 for k in range(count) if self.all[k][3] & self.FLUSH), default=0)

    def put(self, disk, some, stays=lambda: True):
        """Writes them, in pieces of 4 KiB: those that stay, and those that were sent past the memory of the drive."""
        with open(self.path, "rb") as f, open(disk, "r+b") as d:
            for at, where, data, flags in some:
                f.seek(at)
                for k in range(0, data, 4096):
                    b = f.read(min(4096, data - k))
                    if flags & self.FUA or stays():
                        d.seek(where + k)
                        d.write(b)


def after_power(w, base, done, count, to, luck):
    """The drive as it could be if the power went after `count` of them. `base` has the first `done`. Returns how many it has now.
    Without `luck`, the worst: nothing that it had not been told to keep."""
    safe = max(w.safe(count), done)
    w.put(base, w.all[done:safe])
    sh("cp", "--sparse=always", base, to)
    w.put(to, w.all[safe:count], (lambda: luck.random() < 0.5) if luck else (lambda: False))
    return safe


def washed():
    """The power goes while it installs, and with it what the drive had only in its memory."""
    d, log = disk("washed"), f"{WORK}/washed.written"
    m = Machine("washed", [(d, "DISK1")], image=IMAGE, answers=answers(), log=log)
    good = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1800) == "OXHIVE-INSTALL done"
    size = os.path.getsize(log)
    if not check(good, "washed", "it installs"):
        tail(m)
        return m.cut()
    m.cut()
    w = Written(log)
    end, seed = w.until(size), secrets.randbits(32)
    print(f"     {end} writes, {sum(x[3] & w.FLUSH for x in w.all[:end])} orders to keep them, seed {seed}", flush=True)
    luck = random.Random(seed)
    base, to, done, started = disk("washed-base"), disk("washed-after"), 0, 0
    os.truncate(base, 24 * GIB)
    for x in (0.02, 0.2, 0.5, 0.8, 0.9, 0.95, 0.97, 0.98, 0.985, 0.99, 0.993, 0.996, 0.998, 0.999):
        done = after_power(w, base, done, int(end * x), to, luck)
        m = Machine("washed-after", [(to, "DISK1")])
        if m.until(["Linux version"], 40):
            started += 1
            if not check(m.login(300), "washed", f"after {x:.1%} of what it wrote", "it starts, so it has to work"):
                tail(m, 60)
        else:
            check(True, "washed", f"after {x:.1%} of what it wrote", "it does not start")
        m.cut()
    print(f"     after {started} it started")
    # Once it says that it is done, nothing may be missing.
    after_power(w, base, done, end, to, None)
    works("washed-done", [(to, "DISK1")])
    for f in (log, base, to):
        os.remove(f)


def woken():
    """The power goes in the first start, while the keys are made, and with it what the drive had only in its memory."""
    d, log = disk("woken"), f"{WORK}/woken.written"
    if not installs("woken", [(d, "DISK1")]):
        return
    base, to = f"{WORK}/woken-base.img", f"{WORK}/woken-after.img"
    sh("cp", "--sparse=always", d, base)
    m = Machine("woken-whole", [(d, "DISK1")], log=log)
    good = check(m.login(300), "woken", "the page answers")
    size = os.path.getsize(log)
    m.cut()
    if not good:
        return tail(m)
    w, done, seed = Written(log), 0, secrets.randbits(32)
    end, luck = w.until(size), random.Random(seed)
    print(f"     {end} writes, {sum(x[3] & w.FLUSH for x in w.all[:end])} orders to keep them, seed {seed}", flush=True)
    for n in range(1, 13):
        count = end * n // 12
        for how, chance in (("nothing more", None), ("some more", luck)):
            done = after_power(w, base, done, count, to, chance)
            # The screen shows the fingerprint of the certificate that the page gives, so the keys are whole.
            works(f"woken-{n}-{how.split()[0]}", [(to, "DISK1")], machine=n % 4 == 0)
    for f in (log, base, to):
        os.remove(f)


def kept():
    """What the page says that is done has to be there after the power goes, with what the drive had only in its memory lost."""
    d, log = disk("kept"), f"{WORK}/kept.written"
    if not installs("kept", [(d, "DISK1")]):
        return
    base, to = f"{WORK}/kept-base.img", f"{WORK}/kept-after.img"
    sh("cp", "--sparse=always", d, base)
    m = Machine("kept-node", [(d, "DISK1")], log=log)
    if not check(m.login(300), "kept", "the page answers"):
        tail(m)
        return m.cut()
    small = lambda n: {"id": n, "settings": {"name": f"vm{n}", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]}
    has = lambda p, n: p.api("GET", f"/vms/{n}")[0] == 200
    snaps = lambda p: json.dumps(p.api("GET", "/vms/101/snapshots")[1])
    acts = (
        ("a machine is made", ("POST", "/vms", small(101)), lambda p: has(p, 101)),
        ("another one is made", ("POST", "/vms", small(102)), lambda p: has(p, 102)),
        ("a snapshot is taken", ("POST", "/vms/101/snapshots", {"name": "one"}), lambda p: "one" in snaps(p)),
        ("one is deleted", ("DELETE", "/vms/102", None), lambda p: not has(p, 102)),
        ("another snapshot is taken", ("POST", "/vms/101/snapshots", {"name": "two"}), lambda p: "two" in snaps(p) and "one" in snaps(p)),
        ("the first one is deleted", ("DELETE", "/vms/101/snapshots/one", None), lambda p: "two" in snaps(p) and '"one"' not in snaps(p)),
    )
    sizes = []
    for what, ask, there in acts:
        good, v = m.task(*ask)
        sizes.append(os.path.getsize(log))
        if not check(good and there(m), "kept", what, "" if good else v):
            return m.cut()
        time.sleep(1)
    m.cut()
    w, done, seed = Written(log), 0, secrets.randbits(32)
    print(f"     {len(w.all)} writes, seed {seed}", flush=True)
    luck = random.Random(seed)
    for (what, _, there), size in zip(acts, sizes):
        for how, chance in (("nothing more", None), ("some more", luck)):
            done = after_power(w, base, done, w.until(size), to, chance)
            m = Machine("kept-after", [(to, "DISK1")])
            if not check(m.login(300), "kept", f"{what}, the power goes with {how} written", "the node starts") or not check(there(m), "kept", what, "and it is there"):
                tail(m, 60)
            else:
                good, v = m.task("POST", "/vms/101/power/start")
                check(good, "kept", what, "and the machine starts", "" if good else v)
            m.cut()
    for f in (log, base, to):
        os.remove(f)


def bios():
    one = normal("bios")
    # A second node of the same image.
    d = disk("second")
    if one and installs("second", [(d, "DISK1")]):
        two = inside("second", d)
        works("second-node", [(d, "DISK1")], machine=False)
        check(all(one[k] != two[k] for k in one) and len(set(prints)) == len(prints) == 2, "two nodes of the same image share no key")


def half_a_mirror(path):
    """What `mdadm` leaves in each of the two drives of a mirror, called files:0, without having to make one here."""
    b = bytearray(256 + 2 * 128)
    struct.pack_into("<IIII16s32sQIIQII", b, 0, 0xA92B4EFC, 1, 0, 0, secrets.token_bytes(16), b"files:0", 0, 1, 0, 8 * GIB // 512, 0, 2)
    struct.pack_into("<QQQQII16s", b, 128, 2048, 8 * GIB // 512, 8, 0, 0, 0, secrets.token_bytes(16))
    struct.pack_into("<I", b, 220, 128)
    total = sum(struct.unpack(f"<{len(b) // 4}I", b))
    struct.pack_into("<I", b, 216, (total & 0xFFFFFFFF) + (total >> 32) & 0xFFFFFFFF)
    with open(path, "r+b") as f:
        f.seek(4096)
        f.write(b)


def of_a_group(path):
    """The whole drive for LVM, without partitions."""
    loop = sh("losetup", "-f", "--show", path)
    try:
        sh("pvcreate", "-qqffy", loop)
    finally:
        sh("losetup", "-d", loop)


def refused():
    empty, full, small, old = disk("empty"), disk("full"), disk("small", 4 * GIB), disk("old", 20 * GIB)
    put(full, 0)
    sh("mkfs.ext4", "-qF", "-L", "photos", old)
    # As a computer with another system has it: what matters is inside of a partition.
    parted = disk("parted", 20 * GIB)
    sh("sfdisk", "-q", parted, input="label: gpt\nsize=100M, type=uefi\nstart=1G, size=2G\n")
    sh("mkfs.ext4", "-qF", "-L", "holidays", "-E", f"offset={GIB}", parted, "2G")
    all_ = [(empty, "DISK1"), (full, "FULL"), (small, "SMALL"), (old, "OLD"), (parted, "PARTED")]
    # Without partitions, the whole drive is of something that is not a file system.
    group, mirror = disk("group", 20 * GIB), disk("mirror", 20 * GIB)
    of_a_group(group)
    half_a_mirror(mirror)
    all_ += [(group, "GROUP", "virtio"), (mirror, "MIRROR", "virtio")]
    before = [digest(f) for f, *_ in all_]
    for name, why, a, serial, twin in (
        ("full", "is not empty: it has something that is not recognised", answers("FULL"), None, False),
        ("old", "called 'photos'", answers("OLD"), None, False),
        ("parted", "called 'holidays'", answers("PARTED"), None, False),
        ("group", "is not empty: it has part of a group of LVM", answers("GROUP"), None, False),
        ("mirror", "is not empty: it has part of a RAID called 'files:0'", answers("MIRROR"), None, False),
        ("small", "too small", answers("SMALL", True), None, False),
        ("missing", "no drive with the serial number NONE", answers("NONE", True), None, False),
        ("unknown-word", "not known: colour", answers(more='colour = "red"'), None, False),
        ("in-clear", "not the hash of a password", answers().replace(HASH, "a password in clear"), None, False),
        ("no-zone", "lacks 'timezone'", answers().replace("timezone", "# "), None, False),
        ("bad-zone", "The time zone 'Bogota' is not known", answers(zone="Bogota"), None, False),
        ("bad-network", "The network is not right", answers(net='address = "192.0.2.10"'), None, False),
        ("own-drive", "the installer started from it", answers("ANSWERS", True), "ANSWERS", False),
        ("twice", "There are 2 drives", answers("DISK1", True), None, True),
    ):
        m = Machine("refused-" + name, all_ + ([(disk("twin"), "DISK1", "virtio")] if twin else []), image=IMAGE, answers=a, answers_serial=serial)
        r = m.until(["OXHIVE-INSTALL stopped", "OXHIVE-INSTALL done"], 300)
        time.sleep(1)
        if not check(r == "OXHIVE-INSTALL stopped" and why in m.text(), "refused", name, r, (re.findall(r"stopped: (.*)", m.text()) or [""])[0]):
            tail(m)
        m.cut()
        if not check([digest(f) for f, *_ in all_] == before, "refused", name, "no drive has changed"):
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


def connect(m):
    """It is too small, so the arrows skip it."""
    m.connects(disk(m.name + "-late", GIB), "LATE1234")


# What it is, how begins the question that the installer says that is on the screen, and the keys, or what is done. Without the
# second, the same page goes on with another look.
IN_TEXT = (
    ("language", "Language", ["ret"]),
    ("keyboard", "Keyboard", ["ret"]),
    ("no time zone is taken for known", "Time zone.", ["ret"]),
    ("a place that is not there", "City or country", [*"xq", "ret"]),
    ("it is said", "Not found.", ["ret"]),
    ("the time zones again", "Time zone.", ["ret"]),
    ("a place", "City or country", [*"kolkata", "ret"]),
    ("the one that was found", "Time zone.", ["ret"]),
    ("the drives", "Which drive?", connect),
    ("one that is connected is seen by itself", "Which drive?", ["down", "down", "ret"]),
    ("the drive with something asks for its number", "QEMU HARDDISK, 26 GB, serial number FULL1234", [*"xxxx", "ret"]),
    ("it was not accepted", "That is not it. Nothing was erased.", ["ret"]),
    ("the drives again", "Which drive?", ["down", "ret"]),
    ("a second one, for a mirror", "A second drive, as a mirror?", ["down", "ret"]),
    ("network card", "Network card", ["ret"]),
    ("address", "Address of the node", ["ret"]),
    ("name", "Name of the node", ["ret"]),
    ("password", "Password of the administrator", [*PASSWORD, "ret"]),
    ("password again", "The same password again", [*PASSWORD, "ret"]),
    # What is chosen at first is to start again.
    ("the summary", "Name: oxhive-0001", ["tab", "ret"]),
)
WITH_GRAPHICS = (
    ("language and keyboard", "Language", ["tab", "tab", *"xq"]),
    ("a place that is not there is said", None, ["backspace", "backspace", *"kolkata"]),
    ("the place is found", None, ["ret"]),
    ("the time zone is chosen", None, ["tab", "tab", "ret"]),
    ("the drives", "Drive", connect),
    ("one that is connected is seen by itself, and none is chosen: it does not go on", None, ["ret", "ret", "down", "down"]),
    ("the drive with something is chosen", None, ["ret"]),
    ("it asks for its number", "NotEmpty", [*"xxxx", "ret"]),
    ("it was not accepted", None, ["esc"]),
    ("the drives again", "Drive", ["up"]),
    ("the empty drive is chosen", None, ["ret"]),
    ("a second one, for a mirror: nothing is chosen, so it does not go on", "Second", ["ret", "down"]),
    ("only one drive is chosen", None, ["ret"]),
    ("network", "Network", ["ret"]),
    ("name and password", "Access", ["tab", *PASSWORD, "tab", *PASSWORD]),
    ("the same password twice", None, ["ret"]),
    ("the summary", "Review", ["right"]),
    ("the button that erases", None, ["ret"]),
)


# What dpkg would bring back if it did not have the list.
BACK = """find /usr/share/man /usr/share/info /usr/share/locale /usr/lib/modules/*/kernel/sound/pci /usr/lib/modules/*/kernel/drivers/net/wireless /usr/lib/firmware/rtw89 -type f 2>/dev/null | grep -v locale.alias | head -5"""


def kernel():
    """The packages are updated as whoever has the node would do it, with those of today. With Secure Boot, which has to accept
    the kernel that comes."""
    name, d = "kernel", disk("kernel")
    if not installs(name, [(d, "DISK1")], "secure", more=as_root()):
        return
    m = Machine(name + "-updates", [(d, "DISK1")], "secure")
    try:
        if not check(m.login(300) and m.root(), name, "root comes in by the console"):
            return tail(m)
        run = lambda c, s=60: m.run("export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8; " + c, s)
        # The node may be doing the same by itself at that moment.
        run("echo 'DPkg::Lock::Timeout \"600\";' >/etc/apt/apt.conf.d/00trial")
        before = run("uname -r")[1]
        if not check(wait(lambda: run("apt-get -qq update", 200)[0] == 0, 300, 5), name, "the lists of packages come"):
            return tail(m)
        # A machine that is on while everything under it changes.
        made = m.task("POST", "/vms", {"id": 130, "settings": {"name": "on", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
        on = m.task("POST", "/vms/130/power/start")
        process = run("pgrep -f qemu-system")[1]
        check(made[0] and on[0] and process, name, "a machine is on", made[1], on[1])
        # What the node does by itself each day, now. Then the rest, and QEMU also if there was no newer one.
        code, said = run("unattended-upgrade -v", 1500)
        check(code == 0 and "codename=trixie,label=Debian" in said, name, "the node updates itself", *([] if code == 0 else [said[-1500:]]))
        code, said = run("apt-get -qy install --reinstall qemu-system-x86 qemu-utils ovmf swtpm", 900)
        check(code == 0, name, "QEMU is installed again", *([] if code == 0 else [said[-1500:]]))
        code, said = run("apt-get -qy -o Dpkg::Options::=--force-confold dist-upgrade", 1500)
        check(code == 0, name, "everything is updated", *([] if code == 0 else [said[-1500:]]))
        newest = run("ls -v /boot/vmlinuz-* | tail -1")[1].split("vmlinuz-")[-1]
        print(f"     {before} -> {newest}", flush=True)
        # If there was nothing newer, the same one again. And a package that has a manual, documents and translations.
        code, said = run(f"apt-get -qy install --reinstall {'' if newest != before else 'linux-image-' + newest} nano", 900)
        check(code == 0, name, "the packages are installed again", *([] if code == 0 else [said[-1500:]]))
        check(process and run("pgrep -f qemu-system")[1] == process and "running" in json.dumps(m.api("GET", "/vms/130")[1]), name, "the machine did not notice", process)
        off, gone = m.task("POST", "/vms/130/power/stop"), m.task("DELETE", "/vms/130")
        check(off[0] and gone[0], name, "it is turned off and deleted", off[1], gone[1])
        code, said = run(BACK)
        check(not said, name, "what is left out did not come back", said)
        code, said = run("test -s /usr/share/doc/nano/copyright && dpkg --audit")
        check(code == 0 and not said, name, "with the licences, and nothing halfway", said)
        code, said = run(f"dpkg --verify linux-image-{newest} | grep -v ^missing", 120)
        check(not said, name, "the kernel is that of its package", said)
        code, said = run(f"test -s /boot/initrd.img-{newest} && modprobe -n vfio-pci && modprobe -n kvm && depmod -n >/dev/null")
        check(code == 0, name, "the drivers are there", said)
        m.qmp("system_powerdown")
        check(m.ended(240), name, "it turns off in order")
    finally:
        m.cut()
    works(name + "-node", [(d, "DISK1")], "secure")
    m = Machine(name + "-after", [(d, "DISK1")], "secure")
    try:
        if check(m.login(300) and m.root(), name, "root comes in again"):
            check(m.run("uname -r")[1] == newest, name, "it starts with the kernel that came")
    finally:
        m.cut()


class Hour:
    """A server of the hour, as any other of the network."""

    def __enter__(self):
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        # timesyncd asks no other port. From the test machine it is that of 10.0.2.2.
        self.s.bind(("127.0.0.1", 123))
        self.asked = 0
        threading.Thread(target=self.answers, daemon=True).start()
        return self

    def __exit__(self, *_):
        self.s.close()

    def answers(self):
        with contextlib.suppress(OSError):
            while True:
                q, who = self.s.recvfrom(512)
                now = int((time.time() + 2208988800) * 2**32).to_bytes(8, "big")
                self.s.sendto(bytes((0x24, 1, 6, 0xEC)) + bytes(8) + b"GPS\0" + now + q[40:48] + now + now, who)
                self.asked += 1


def clock():
    """A node whose clock is wrong gets the hour from the network, and shows it in its time zone."""
    name, d = "clock", disk("clock")
    if not installs(name, [(d, "DISK1")], more=as_root(), zone="Asia/Kolkata"):
        return
    inside(name, d, zone="Asia/Kolkata")
    m = Machine(name + "-node", [(d, "DISK1")])
    try:
        if not check(m.login(300) and m.root(), name, "root comes in by the console"):
            return tail(m)
        said = m.run("date +%Z%z; timedatectl show -p Timezone --value")[1].split()
        check(said == ["IST+0530", "Asia/Kolkata"], name, "its hour is that of its time zone", said)
        said = m.run("stat -c %U:%a /var/lib/oxhive/setup.json; cat /var/lib/oxhive/setup.json")[1]
        check(said.split()[:1] == ["oxhive:600"] and '"zone": "Asia/Kolkata"' in said, name, "the page knows that somebody chose it", said)
        said = m.run("systemctl is-enabled systemd-timesyncd; systemctl is-active systemd-timesyncd; timedatectl show -p NTP --value")[1].split()
        check(said == ["enabled", "active", "yes"], name, "it keeps its clock by the network without being told", said)
        said = m.run("timedatectl show-timesync -p SystemNTPServers -p FallbackNTPServers")[1]
        check(re.search(r"=\S", said), name, "and knows whom to ask", said)
        with Hour() as h:
            m.run("systemctl stop systemd-timesyncd; date -s '-3 hours'; mkdir -p /etc/systemd/timesyncd.conf.d; printf '[Time]\\nNTP=10.0.2.2\\n' >/etc/systemd/timesyncd.conf.d/trial.conf")
            far = lambda: time.time() - int(m.run("date +%s")[1])
            before = far()
            check(before > 3 * 3600 - 60 and m.run("timedatectl show -p NTPSynchronized --value")[1] == "no", name, "with a clock that is late it does not say that it is in time", f"{before:.0f} s")
            m.run("systemctl start systemd-timesyncd")
            good = wait(lambda: m.run("timedatectl show -p NTPSynchronized --value")[1] == "yes", 90, 2)
            check(good and h.asked and abs(far()) < 5, name, "the network corrects it", f"{far():.1f} s, asked {h.asked} times")
        check(m.login(30), name, "and the page goes on")
    finally:
        m.cut()


def keeper():
    """What looks at the node and repairs it, confined as the image leaves it, with its real sshd, clock and firewall: the time
    zone, SSH, and a port that is closed. It is packaging/trial/setup.py, inside of a node that was installed."""
    name, d = "keeper", disk("keeper")
    if not installs(name, [(d, "DISK1")], more=as_root()):
        return
    m = Machine(name + "-node", [(d, "DISK1")])
    folder = os.path.join(os.path.dirname(os.path.dirname(os.path.realpath(__file__))), "trial")
    serve = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(http.server.SimpleHTTPRequestHandler, directory=folder))
    threading.Thread(target=serve.serve_forever, daemon=True).start()
    try:
        if not check(m.login(300) and m.root(), name, "root comes in by the console"):
            return tail(m)
        e, said = m.run(f"python3 -c 'import urllib.request as u; u.urlretrieve(\"http://10.0.2.2:{serve.server_port}/setup.py\", \"/root/setup.py\")'")
        if e:
            raise Broke(f"the trial did not arrive in the node: {said[-500:]}")
        e, said = m.run("python3 /root/setup.py --throwaway", 1500)
        print("\n".join("    | " + l for l in said.splitlines()), flush=True)
        check(e == 0 and re.search(r"^0 failed$", said, re.M), name, "it repairs the node, and undoes it")
        if e:
            print(m.run("systemctl --no-pager --failed; journalctl --no-pager -n 80 -u oxhive-keeper -u systemd-timedated")[1], flush=True)
        check(m.login(30), name, "and the page goes on")
    finally:
        serve.shutdown()
        m.cut()


def smallest():
    """A drive of exactly what is asked for, and one with a sector less."""
    d, less = disk("smallest", SMALLEST), disk("less", SMALLEST - 512)
    before = digest(less)
    m = Machine("smallest-less", [(less, "DISK1")], image=IMAGE, answers=answers())
    r = m.until(["OXHIVE-INSTALL stopped", "OXHIVE-INSTALL done"], 300)
    time.sleep(1)
    if not check(r == "OXHIVE-INSTALL stopped" and "too small" in m.text(), "smallest", "with a sector less it is refused", r):
        tail(m)
    m.cut()
    check(digest(less) == before, "smallest", "and that drive has not changed")
    if installs("smallest", [(d, "DISK1")], more=as_root()):
        works("smallest-node", [(d, "DISK1")])
        m = Machine("smallest-room", [(d, "DISK1")])
        if check(m.login(300) and m.root(), "smallest", "root comes in by the console"):
            free = [int(x) >> 20 for x in m.run("df -B1 --output=avail / /var/lib/oxhive | tail -n 2")[1].split()]
            check(min(free) >= 1024, "smallest", "MiB free for the system and for the machines", free)
        m.cut()


def volume():
    """The volume of the machines is damaged and cannot be mounted: the node starts without it, says so, and nobody writes below. Then it is
    repaired with what docs/ISO.md says, and everything is there."""
    name, d = "volume", disk("volume")
    if not installs(name, [(d, "DISK1")], more=as_root()):
        return
    works(name + "-node", [(d, "DISK1")])
    m = Machine(name + "-damaged", [(d, "DISK1")])
    try:
        if not check(m.login(300) and m.root(), name, "root comes in by the console"):
            return tail(m)
        dev = m.run("findmnt -no SOURCE /var/lib/oxhive")[1].strip()
        m.run("dmesg -n 1")
        every = "find . -type f ! -path './lost+found/*' ! -name scratch -print0 | sort -z | xargs -0 sha256sum | sha256sum"
        before = m.run(f"systemctl stop oxhive 'oxhive-*'; cd /var/lib/oxhive && {every}; echo lost >scratch; sync")[1].split("\n")[-1]
        # A file without a name, as a cut can leave it. What the system repairs by itself does not reach that far.
        e, said = m.run(f"umount /var/lib/oxhive && debugfs -w -R 'unlink scratch' {dev} && debugfs -w -R dirty {dev}")
        check(e == 0, name, "its volume is damaged", said[-300:])
    finally:
        m.cut()
    m = Machine(name + "-without", [(d, "DISK1")])
    try:
        if not check(m.root(400), name, "the node starts without that volume, and root comes in"):
            return tail(m)
        m.run("dmesg -n 1")
        check(m.run("mountpoint -q /var/lib/oxhive")[0] != 0, name, "the volume is not there")
        check(m.run("systemctl is-active oxhive")[0] != 0 and not m.login(5), name, "Oxhive does not start over it")
        check(m.run("touch /var/lib/oxhive/x")[0] != 0 and m.run("ls -A /var/lib/oxhive")[1] == "", name, "nothing is written below, not even by root")
        check(m.run("ip -4 -brief address | grep -v '^lo' | grep -q /")[0] == 0, name, "it has network")
        check(wait(lambda: "The volume with the machines is not mounted" in m.text(), 60), name, "the console says why")
        dev = m.run("findmnt -sno SOURCE /var/lib/oxhive")[1].strip()
        dev = m.run(f"findfs {dev}")[1].strip() if "=" in dev else dev
        e, said = m.run(f"e2fsck -fn {dev}", 300)
        check(e != 0, name, "looking without changing anything finds the damage", said[-200:])
        e, said = m.run(f"e2fsck -fy {dev}", 300)
        check(e in (0, 1), name, "it is repaired", e, said[-300:])
        after = m.run(f"mount -o ro {dev} /mnt && cd /mnt && {every}; ls lost+found | wc -l; cat lost+found/*; cd /; umount /mnt")[1].split("\n")
        check(after[-3:] == [before, "1", "lost"], name, "all of it is as it was, and what had no name is in lost+found", before, after)
    finally:
        m.cut()
    m = Machine(name + "-again", [(d, "DISK1")])
    try:
        if not check(m.login(300) and m.root(), name, "after that it works"):
            return tail(m)
        check(m.api("GET", "/vms/101")[0] == 200, name, "with its machine")
    finally:
        m.cut()


def runs(m, name, what, good=True):
    """Starts the encrypted machine and turns it off, or sees that it does not start."""
    ok, v = m.task("POST", "/vms/120/power/start")
    check(ok == good, name, what, "" if ok == good else v)
    if ok:
        time.sleep(3)
        m.task("POST", "/vms/120/power/stop")


def sealed():
    """Encrypted disks in a node that the image installed: with a TPM, with another one, and in a node that never had any. Each
    start comes after pulling the plug, so what the page said that was done has to be there."""
    name, d, never = "sealed", disk("sealed"), f"{WORK}/never.img"
    if not installs(name, [(d, "DISK1")], more=as_root()):
        return
    sh("cp", "--sparse=always", d, never)
    # Where swtpm may write if its system confines it.
    paper, chips = {}, tempfile.mkdtemp(prefix="oxhive-chips-", dir="/tmp")
    state = lambda m: v if isinstance(v := m.api("GET", "/encryption")[1], dict) else {}

    @contextlib.contextmanager
    def node(drive, part, tpm=None):
        m = Machine(f"{name}-{part}", [(drive, "DISK1")], tpm=tpm and f"{chips}/{tpm}")
        try:
            if not check(m.login(300), name, part, "the page answers"):
                tail(m, 60)
                raise Broke(f"{part}: without a page the rest is not seen")
            yield m
        finally:
            m.cut()

    def begins(m, part, opens):
        s, v = m.api("POST", "/encryption/recovery", {})
        if not check(s == 200, name, part, "it shows a recovery key", s):
            raise Broke(f"{part}: without a recovery key there is nothing to try")
        paper[part] = v["recovery"]
        s, v = m.api("POST", "/encryption", {"recovery": paper[part], "opens": opens}, seconds=120)
        return s, v

    def makes(m, part):
        ok, v = m.task("POST", "/vms", {"id": 120, "settings": {"name": "locked", "cores": 1, "memory_mib": 256, "networks": []}, "disks": [{"size_gib": 1, "encrypted": True}]})
        check(ok, name, part, "an encrypted machine is made", "" if ok else v)
        runs(m, name, f"{part}: it starts")
        if not m.root():
            return check(False, name, part, "root comes in by the console")
        said = m.run("qemu-img info -U /var/lib/oxhive/vms/120/disk-0*.qcow2")[1]
        check("encrypted: yes" in said, name, part, "its disk is encrypted in the drive", "" if "encrypted: yes" in said else said)
        # The key goes in by the input, so that it is not found in the command that looks for it.
        e, said = m.run(f"cat >/run/look <<'E'\n{paper[part]}\nE\ngrep -rlFf /run/look /var/lib/oxhive /etc /var/log; journalctl --no-pager | grep -cFf /run/look; rm /run/look")
        check(said.splitlines()[-1:] == ["0"] and len(said.splitlines()) == 1, name, part, "the recovery key is written nowhere", said)

    with node(d, "tpm", "one") as m:
        check(wait(lambda: state(m).get("no_tpm", "") is None, 60), name, "it sees its TPM", state(m))
        s, v = begins(m, "tpm", {"by": "tpm"})
        if not check(s == 204, name, "the TPM opens it", s, v):
            m.root() and print(m.run("journalctl --no-pager -b -n 40 -u oxhive-seal; systemd-creds has-tpm2; ls /dev/tpm*")[1], flush=True)
            return
        makes(m, "tpm")
    with node(d, "alone", "one") as m:
        check(wait(lambda: state(m).get("state") == "open", 120), name, "it opens alone", state(m))
        runs(m, name, "and the machine starts")
    with node(d, "other", "two") as m:
        wait(lambda: state(m).get("why"), 60)
        time.sleep(20)
        v = state(m)
        check(v.get("state") == "closed" and v.get("why"), name, "with another TPM it does not open, and says why", v)
        runs(m, name, "and the machine does not start", False)
        s, v = m.api("POST", "/encryption/open", {"secret": paper["tpm"]}, seconds=120)
        check(s == 204, name, "the recovery key opens it", s, v)
        runs(m, name, "and the machine starts")
        s, v = m.api("PUT", "/encryption/opening", {"by": "tpm"}, seconds=120)
        check(s == 204, name, "the new TPM opens it from now on", s, v)
    with node(d, "again", "two") as m:
        check(wait(lambda: state(m).get("state") == "open", 120), name, "with the new one it opens alone", state(m))
        runs(m, name, "and the machine starts")

    word = "a passphrase of the trial"
    with node(never, "never") as m:
        v = wait(lambda: state(m).get("no_tpm") and state(m), 60)
        check(v, name, "never", "it says that there is no TPM", v and v["no_tpm"])
        s, v = begins(m, "never", {"by": "tpm"})
        check(s >= 400 and state(m).get("state") == "never", name, "never", "a TPM that is not there is refused, and nothing is begun", s, v)
        s, v = begins(m, "never", {"by": "passphrase", "passphrase": word})
        if not check(s == 204, name, "never", "a passphrase opens it", s, v):
            return
        makes(m, "never")
    with node(never, "waits") as m:
        time.sleep(20)
        check(state(m).get("state") == "closed", name, "waits", "it does not open until somebody writes it", state(m))
        runs(m, name, "waits: the machine does not start", False)
        s, v = m.api("POST", "/encryption/open", {"secret": "another passphrase"}, seconds=120)
        check(s >= 400 and state(m).get("state") == "closed", name, "waits", "another one does not open it", s, v)
        s, v = m.api("POST", "/encryption/open", {"secret": word}, seconds=120)
        check(s == 204, name, "waits", "the passphrase opens it", s, v)
        runs(m, name, "waits: and the machine starts")
    with node(never, "paper") as m:
        s, v = m.api("POST", "/encryption/open", {"secret": paper["never"]}, seconds=120)
        check(s == 204, name, "paper", "without the passphrase, the recovery key opens it", s, v)
        runs(m, name, "paper: and the machine starts")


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
        k(m) if callable(k) else keys(k)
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
    inside(name, d, zone="Asia/Kolkata", keyboard="us")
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
        for wait_for, answer in (("Language", "\r"), ("Keyboard", "\r"), ("Time zone", "\r"), ("City or country", "kolkata\r"), ("Asia/Kolkata", "\r"), ("Which drive", "\x1b[B\r"), ("Network card", "\r"), ("Address of the node", "\r"), ("Name of the node", "\r"), ("Password of the", PASSWORD + "\r"), ("same password again", PASSWORD + "\r"), ("Nothing has been written", "\t\r")):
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
    # This computer would put together by itself, and write to, the drives that are only looked at here.
    os.makedirs("/etc/mdadm", exist_ok=True)
    for path, text in (("/etc/mdadm/mdadm.conf", "AUTO -all\n"), ("/etc/lvm/lvmlocal.conf", "global {\n\tevent_activation = 0\n}\nactivation {\n\tauto_activation_volume_list = []\n}\n")):
        with open(path, "w") as f:
            f.write(text)
    subprocess.run(["modprobe", "raid1"], check=False)
    HASH = subprocess.run([hash_with, "hash-password"], input=PASSWORD + "\n", stdout=subprocess.PIPE, text=True, check=True).stdout.strip()


def everything(cases, known):
    for c in cases:
        print(f"== {c}", flush=True)
        try:
            known[c]()
        except Exception as e:
            if not isinstance(e, Broke):
                traceback.print_exc(file=sys.stdout)
            broke.append((c, str(e) or type(e).__name__))
            print("BROKE", *broke[-1], flush=True)
        for p in started:
            p.kill()
            p.wait()
        started.clear()
    for word, all_ in (("FAIL", failed), ("BROKE", broke)):
        print(f"{len(all_)} {word}", *(" ".join(map(str, w))[:300] for w in all_), sep="\n    ")
    sys.exit(1 if failed else 2 if broke else 0)


CASES = {"bios": bios, "keeper": keeper, "smallest": smallest, "volume": volume, "sealed": sealed, "uefi": lambda: normal("uefi"), "secure": lambda: normal("secure"), "refused": refused, "offline": offline, "asked": asked, "uefi-asked": lambda: asked("uefi-asked", "uefi"), "text": lambda: asked("text", steps=IN_TEXT, pick=1), "blind": blind, "serial": serial, "cuts": cuts, "first": first, "kernel": kernel, "clock": clock,
         "bios-drives": lambda: drives("bios", "nvme", "sas", "usb", "virtio"), "bios-raid": lambda: drives("bios", "raid"), "uefi-drives": lambda: drives("uefi", "nvme", "sas", "usb", "nvme4k", "sas4k"), "secure-drives": lambda: drives("secure", "nvme4k", "usb"),
         "cannot": cannot, "two": two, "lies": lies, "washed": washed, "woken": woken, "kept": kept}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--image", required=True)
    p.add_argument("--hash-with", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--system", metavar="FOLDER", help="use the QEMU of the system that is there, where /dev and the folder of work have to be too")
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    if a.system:
        QEMU = ["chroot", os.path.abspath(a.system), *QEMU]
    prepare(a.image, a.hash_with, a.work)
    everything(a.cases, CASES)
