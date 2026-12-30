#!/usr/bin/env python3
"""Starts a whole Debian 13, its public cloud image, in our engine: the q35 board, the processors of KVM and a disk of ours over a qcow2. It enters, looks at what there is, writes in its disk, starts again, and what was written has to be there.

    packaging/engine/debian.py ENGINE IMG IMAGE OUT [--beside PROGRAM [--turns 3]]      IMG is our `oxhive-img`; IMAGE, debian-13-nocloud-amd64.qcow2

In OUT it leaves `serial.txt` (each line with the seconds since the program began), `order.txt` (how it was started), `programs.txt` (every program that ran meanwhile), `figures.txt`, and `memory.txt` (the greatest pieces of the
memory of the program at each moment). It runs as root in a Debian 13 without QEMU (debian.sh).

With `--beside` the same is done with that program too, a QEMU, by turns and with the same order, each time with a new disk over the same image; `beside.txt` has the figures of all the turns.

With `--firmware seabios` or `ovmf` nothing is taken out of the image: the firmware of Debian looks for the disk, GRUB takes the kernel from it, with the line that the image has, and what this trial wants of systemd
(no questions, a root without password) goes as credentials by fw_cfg.
With `ovmf` it works. With `seabios` it does not until there is a screen: as soon as GRUB goes to start the kernel of this image the machine starts again, in QEMU 10.0.13 too, with nothing more changed than `-vga std` it goes on, and a screen of
SeaBIOS in the serial port (etc/sercon-port) is not enough.

With `--encrypted luks` or `qcow2` the disk of the machine is encrypted: the whole image in a LUKS one, or a qcow2 encrypted with LUKS over the image. With another password the program does not start; and at the end what the guest wrote
is not in the file in clear, and is there for who has the password.

**What is made by hand without `--firmware`**: the kernel and its first disk are taken out of the image and given to the engine, which does before they begin what a firmware would: the first registers of the board, and the tables of ACPI in the memory."""
import argparse, base64, codecs, glob, hashlib, json, mmap, os, re, shutil, socket, statistics, subprocess, sys, tarfile, threading, time

MEMORY, CORES = 2048, 2
# How many times each thing is read in each start.
READS = 5
UUID = "11223344-5566-7788-99aa-bbccddeeff00"
SEABIOS, OVMF, VARIABLES = "/usr/share/seabios/bios-256k.bin", "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
LOGIN, PROMPT = r"login: $", r"root@[^\n]*# ?$"


def sh(*a):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True).stdout


def boot_files(img, image, at):
    """The kernel, its first disk and its line, as they are in the image."""
    raw = f"{at}/raw"
    sh(img, "convert", "-O", "raw", image, raw)
    parts = json.loads(sh("sfdisk", "-J", raw))["partitiontable"]["partitions"]
    root = max(parts, key=lambda p: p["size"])
    fs = f"{raw}?offset={root['start'] * 512}"
    names = re.findall(r"/(vmlinuz-[^/]+|initrd\.img-[^/]+)/", sh("debugfs", "-R", "ls -p /boot", fs))
    for n in names:
        sh("debugfs", "-R", f"dump /boot/{n} {at}/{n}", fs)
    with open(f"{at}/grub", "w") as f:
        f.write(sh("debugfs", "-R", "cat /boot/grub/grub.cfg", fs))
    with open(f"{at}/grub") as f:
        line = re.search(r"^\s*linux\s+\S+\s+(.*)$", f.read(), re.M)[1].strip()
    os.remove(raw)
    kernel, first = (max(glob.glob(f"{at}/{p}")) for p in ("vmlinuz-*", "initrd.img-*"))
    assert os.path.getsize(kernel) and os.path.getsize(first)
    return kernel, first, line


# What the guest writes in its disk to look for it afterwards in the file: longer than a sector, so that one of them has it whole.
MARK = b"this is not to be read by who has only the file\n" * 40


def theirs(program):
    """Whether it is QEMU, which is always put in its best form: a thread of its own for the disk, the native mode of Linux, and no cache."""
    return os.path.basename(program).startswith("qemu")


def device(program):
    return ["-object", "iothread,id=io0", "-device", "virtio-blk-pci,drive=disk0,iothread=io0"] if theirs(program) else ["-device", "virtio-blk-pci,drive=disk0"]


class Disk:
    """The disk of the machine: a qcow2 over the image, or an encrypted one."""

    def __init__(self, kind, img, image, at):
        self.kind, self.img, self.image, self.at = kind, img, image, at
        self.file = f"{at}/disk." + ("luks" if kind == "luks" else "qcow2")
        self.key = "encrypt.key-secret" if kind == "qcow2" else "key-secret"
        if kind:
            for name, word in (("password", b"a password of this trial"), ("another", b"not that one")):
                with open(f"{at}/{name}", "wb") as f:
                    f.write(word)

    def secret(self, password="password"):
        return ["--object", f"secret,id=key0,file={self.at}/{password}"]

    def make(self):
        if os.path.exists(self.file):
            os.remove(self.file)
        if self.kind == "luks":
            sh(self.img, "convert", *self.secret(), "-O", "luks", "-o", "key-secret=key0", self.image, self.file)
        elif self.kind:
            sh(self.img, "create", *self.secret(), "-f", "qcow2", "-b", self.image, "-F", "qcow2", "-o", "encrypt.format=luks,encrypt.key-secret=key0", self.file)
        else:
            sh(self.img, "create", "-f", "qcow2", "-b", self.image, "-F", "qcow2", self.file)
        # Or whoever starts first waits for the drive to end with it.
        os.sync()

    def order(self, program, password="password"):
        drive = f"file={self.file},format={'luks' if self.kind == 'luks' else 'qcow2'},if=none,id=disk0,cache=none" + (",aio=native" if theirs(program) else "")
        if not self.kind:
            return ["-drive", drive]
        return ["-object", self.secret(password)[1], "-drive", f"{drive},{self.key}=key0"]

    def closed_to_others(self, program):
        """With another password it ends at once and says why."""
        got = subprocess.run([program, "-machine", "q35", "-nodefaults", "-display", "none", "-S", *self.order(program, "another")], stderr=subprocess.PIPE, text=True, timeout=120)
        assert got.returncode == 1 and "Invalid password" in got.stderr, got
        print("with another password:", got.stderr.strip(), flush=True)

    def rounds(self):
        """How many of them its password takes, in the slot and in the digest, and with which hash."""
        with open(self.file, "rb") as f:
            text = f.read(4 << 20)
        at = text.index(b"LUKS\xba\xbe\x00\x01")
        return text[at + 72 : at + 104].rstrip(b"\0").decode(), int.from_bytes(text[at + 212 : at + 216], "big"), int.from_bytes(text[at + 164 : at + 168], "big")

    def looked_at(self):
        """Once the machine is off."""
        if not self.kind:
            print(sh(self.img, "check", self.file))
            return
        opened = f"driver={self.kind},file.filename={self.file},{self.key}=key0"
        if self.kind == "qcow2":
            print(sh(self.img, "check", *self.secret(), "--image-opts", opened))
        raw = f"{self.at}/raw"
        sh(self.img, "convert", *self.secret(), "--image-opts", "-O", "raw", opened, raw)
        there = has(raw, MARK[:480]), has(self.file, MARK[:48])
        os.remove(raw)
        assert there == (True, False), f"what the guest wrote: (with the password, in the file) {there}"
        print("what the guest wrote is not in the file, and with the password it is")


def has(path, what):
    with open(path, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as m:
        return m.find(what) >= 0


class Serial:
    def __init__(self, path, began, out):
        self.s, self.began, self.heard = socket.socket(socket.AF_UNIX), began, ""
        for _ in range(1000):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.01)
        self.out, self.bell, self.ended, self.line, self.lines = open(out, "w"), threading.Condition(), False, "", []
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        # A letter may come in two pieces.
        letters = codecs.getincrementaldecoder("utf-8")(errors="replace")
        while True:
            try:
                got = self.s.recv(65536)
            except OSError:
                got = b""
            now = time.monotonic() - self.began
            with self.bell:
                if not got:
                    self.ended = True
                    self.write(now, True)
                    self.bell.notify_all()
                    return
                text = letters.decode(got)
                self.line += text
                self.write(now)
                self.heard += text
                self.bell.notify_all()

    def write(self, now, rest=False):
        *whole, self.line = self.line.split("\n")
        for l in whole + ([self.line] if rest else []):
            self.out.write(f"{now:9.3f}  {clean(l)}\n")
            self.lines.append((now, clean(l)))
        self.out.flush()

    def until(self, what, limit):
        """The text up to it, which is taken out, and the second in which it was there."""
        end = time.monotonic() + limit
        with self.bell:
            while True:
                text = clean(self.heard)
                m = re.search(what, text)
                if m:
                    self.heard = ""
                    return text[: m.start()], time.monotonic() - self.began
                if self.ended or not self.bell.wait(max(0, end - time.monotonic())) and time.monotonic() >= end:
                    sys.exit(f"{what!r} did not come in {limit} s; the last that was said:\n{text[-3000:]}")

    def ask(self, order, limit=60):
        self.s.sendall(order.encode() + b"\n")
        return self.until(PROMPT, limit)[0].strip()


def clean(text):
    return re.sub(r"\x1b(\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(\x07|\x1b\\)|[()][A-Z0-9]|[=>78cM])", "", text).replace("\r", "").replace("\x07", "")


class Watch(threading.Thread):
    """Every program that runs in the computer meanwhile, by its file, and who has /dev/kvm open."""

    def __init__(self):
        super().__init__(daemon=True)
        self.seen, self.kvm, self.on = {}, set(), True

    def run(self):
        while self.on:
            for p in glob.glob("/proc/[0-9]*"):
                try:
                    exe = os.readlink(f"{p}/exe")
                    self.seen.setdefault(exe, 0)
                    self.seen[exe] += 1
                    for f in os.listdir(f"{p}/fd"):
                        if os.readlink(f"{p}/fd/{f}") in ("/dev/kvm", "anon_inode:kvm-vm"):
                            self.kvm.add(exe)
                except OSError:
                    pass
            time.sleep(0.25)


class Memory:
    """What the program takes, in KiB, without the memory of its guest, which is one piece of that size, nor the files that the kernel comes from: one program has them in its memory and another reads them."""

    def __init__(self, pid):
        self.own, self.guest, pieces = 0, 0, []
        with open(f"/proc/{pid}/smaps") as f:
            for l in f:
                if m := re.match(r"([0-9a-f]+)-([0-9a-f]+) (\S+)", l):
                    size, way, name = (int(m[2], 16) - int(m[1], 16)) >> 10, m[3], (l.split(None, 5)[5:] or ["without a name"])[0].strip()
                elif l.startswith("Pss:"):
                    n = int(l.split()[1])
                    if size >= MEMORY << 10:
                        self.guest += n
                    elif name.startswith("/var/tmp/"):
                        pass
                    else:
                        self.own += n
                        pieces.append((n, size, way, name))
        self.pieces = sorted(pieces, reverse=True)[:25]


class Most(threading.Thread):
    """The most memory that it takes while something is done."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.most, self.on = pid, 0, True

    def run(self):
        while self.on:
            self.most = max(self.most, Memory(self.pid).own)
            time.sleep(0.05)

    def end(self):
        self.on = False
        self.join()
        return self.most


def spent(pid):
    """Seconds of processor of all its threads, those of the guest and those that have ended too."""
    with open(f"/proc/{pid}/stat") as f:
        after = f.read().rsplit(")", 1)[1].split()
    return (int(after[11]) + int(after[12])) / os.sysconf("SC_CLK_TCK")


def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def direct(img, image, at):
    """The options for its kernel without firmware, and the files that they name."""
    kernel, first, line = boot_files(img, image, at)
    # The questions of its first start (language, clock, password) wait for a person: nobody is there. Without them its root has no password that is worth, so the console lets it in without one.
    line = re.sub(r"\s*console=\S+|\s*quiet", "", line) + " console=ttyS0,115200 systemd.firstboot=off systemd.set_credential=login.noauth:yes"
    return lambda: ["-kernel", kernel, "-initrd", first, "-append", line], [kernel, first]


def firmware(which, at):
    credentials = {"firstboot.locale": "C.UTF-8", "firstboot.keymap": "us", "firstboot.timezone": "UTC", "passwd.hashed-password.root": "!*", "passwd.shell.root": "/bin/bash", "login.noauth": "yes"}
    told = [a for k, v in credentials.items() for a in ("-fw_cfg", f"name=opt/io.systemd.credentials/{k},string={v}")]
    def start():
        if which == "seabios":
            return ["-bios", SEABIOS, *told]
        # Its variables are of each machine.
        shutil.copyfile(VARIABLES, f"{at}/variables.fd")
        return ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={OVMF}", "-drive", f"if=pflash,unit=1,format=raw,file={at}/variables.fd", *told]
    return start


def kept_tables(serial, out):
    """What the machine says of itself, as its kernel found it: `tables` in OUT, with SMBIOS and ACPI."""
    said = serial.ask("journalctl -b -k --no-pager | grep -E 'DMI|SMBIOS'; cat /sys/class/dmi/id/product_uuid")
    print(said, flush=True)
    assert UUID in said, said
    text = serial.ask("mkdir /run/t; for w in dmi acpi; do cp -r /sys/firmware/$w/tables /run/t/$w; done; tar -C /run/t -czf /run/tables.tgz .; base64 -w 160 /run/tables.tgz", 120)
    text = "".join(re.findall(r"^[A-Za-z0-9+/=]+$", text, re.M))
    with open(f"{out}/tables.tgz", "wb") as f:
        f.write(base64.b64decode(text))


def compared(ours, theirs):
    """The tables of both, one by one."""
    def of(at):
        with tarfile.open(f"{at}/tables.tgz") as t:
            return {m.name: t.extractfile(m).read() for m in t if m.isfile()}
    a, b = of(ours), of(theirs)
    for n in sorted(a | b):
        x, y = a.get(n), b.get(n)
        print(f"table {n}: " + (f"the same, {len(x)} bytes" if x == y else f"ours {x and len(x)}, theirs {y and len(y)}"), flush=True)


def main():
    a = argparse.ArgumentParser()
    for n in ("engine", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--beside", type=os.path.abspath)
    a.add_argument("--turns", type=int, default=3)
    a.add_argument("--firmware", choices=["seabios", "ovmf"])
    a.add_argument("--encrypted", choices=["luks", "qcow2"])
    a = a.parse_args()
    at = "/var/tmp/debian"
    os.makedirs(at, exist_ok=True)
    if a.firmware:
        start = firmware(a.firmware, at)
        files = [SEABIOS] if a.firmware == "seabios" else [OVMF, VARIABLES]
    else:
        start, files = direct(a.img, a.image, at)
    disk = Disk(a.encrypted, a.img, a.image, at)
    if a.encrypted:
        disk.make()
        for program in filter(None, (a.engine, a.beside)):
            disk.closed_to_others(program)
        disk.make()
        opening([*filter(None, (a.engine, a.beside))], disk, at, start)
    if not a.beside:
        one(a.engine, disk, a.out, at, start, files, True)
        return
    got = {"ours": [], "theirs": []}
    for turn in range(a.turns):
        # Who goes first changes, or the second one would always find the files read.
        for who, program in (("ours", a.engine), ("theirs", a.beside))[:: 1 if turn % 2 == 0 else -1]:
            print(f"== {who}, turn {turn + 1}", flush=True)
            got[who].append(one(program, disk, f"{a.out}/{who}-{turn + 1}", at, start, files, False))
    compared(*(f"{a.out}/{w}-1" for w in got))
    with open(f"{a.out}/beside.txt", "w") as f:
        for what in [w for w in got["ours"][0] if all(w in r for rs in got.values() for r in rs)]:
            f.write(f"{what}\n")
            for who, rs in got.items():
                every = [n for r in rs for n in r[what]]
                f.write(f"    {who:7}{statistics.median(every):12.2f}   from {min(every):.2f} to {max(every):.2f}, {len(every)} of them; of each start {', '.join(f'{statistics.median(r[what]):.2f}' for r in rs)}\n")
    with open(f"{a.out}/beside.txt") as f:
        print(f.read())


def machine(program):
    return [program, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(CORES), "-m", str(MEMORY), "-nodefaults", "-display", "none", "-uuid", UUID]


def opening(programs, disk, at, start, turns=7):
    """How long each program takes to answer with this disk and without it, by turns, before any guest begins: what is between the two is to open it."""
    print("rounds of the password of this disk (hash, slot, digest):", disk.rounds(), flush=True)
    got = {}
    for turn in range(turns):
        for program in programs[:: 1 if turn % 2 == 0 else -1]:
            for what, order in (("with it", disk.order(program)), ("without", [])):
                if os.path.exists(f"{at}/qmp"):
                    os.remove(f"{at}/qmp")
                began = time.monotonic()
                p = subprocess.Popen([*machine(program), *start(), *order, "-qmp", f"unix:{at}/qmp,server=on,wait=off", "-S"])
                q = Orders(f"{at}/qmp")
                q.order("query-status")
                got.setdefault((program, what), []).append(((time.monotonic() - began) * 1000, spent(p.pid) * 1000))
                p.terminate()
                p.wait(60)
    for (program, what), all in got.items():
        took, used = zip(*all)
        print(f"ms to answer {what}: {statistics.median(took):8.0f}, from {min(took):.0f} to {max(took):.0f}; of processor {statistics.median(used):6.0f}   {program}", flush=True)


class Orders:
    """The monitor of a program that begins."""

    def __init__(self, path):
        for _ in range(12000):
            s = socket.socket(socket.AF_UNIX)
            try:
                s.connect(path)
                break
            except OSError:
                s.close()
                time.sleep(0.005)
        self.f = s.makefile("rw")
        self.f.readline()
        self.order("qmp_capabilities")

    def order(self, name):
        self.f.write(json.dumps({"execute": name}) + "\n")
        self.f.flush()
        while "return" not in (got := json.loads(self.f.readline())):
            assert "error" not in got, got
        return got["return"]


def parts(lines, which, say):
    """Where the seconds of one start go, by what the firmware, the boot loader and the kernel say in the serial port."""
    marks = (("BdsDxe: loading", "the firmware goes to the disk"), ("BdsDxe: starting", "the boot loader is read"), ("GNU GRUB", "the boot loader shows its menu"),
             ("Loading Linux", "the menu ends"), ("Linux version", "the kernel and its first disk are read"), ("login:", "the login"))
    last = lines[0][0]
    for mark, what in marks:
        when = next((t for t, l in lines[1:] if mark in l), None)
        if when is not None:
            say(f"{which}, seconds until {what}", round(when - last, 3))
            last = when


def one(program, disk, out, at, start, files, ours_alone):
    """One start of one program with a new disk; its figures."""
    os.makedirs(out, exist_ok=True)
    for n in ("serial", "qmp"):
        if os.path.exists(f"{at}/{n}"):
            os.remove(f"{at}/{n}")
    disk.make()
    args = machine(program)
    args += start()
    args += [*disk.order(program), *device(program)]
    args += ["-serial", f"unix:{at}/serial,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off", "-S"]
    with open(f"{out}/order.txt", "w") as f:
        f.write(" \\\n    ".join(a if re.fullmatch(r"[\w./:=,+-]+", a) else f"'{a}'" for a in args) + "\n")
    watch = Watch()
    watch.start()
    began = time.monotonic()
    with open(f"{out}/engine.txt", "w") as said:
        p = subprocess.Popen(args, stderr=said)
    try:
        return run(p, at, out, began, disk, watch, [program, disk.img, *files], ours_alone)
    except BaseException:
        with open(f"{out}/engine.txt") as f:
            print("the engine said:", f.read()[-3000:])
        print("its end:", p.poll())
        p.kill()
        raise
    finally:
        watch.on = False


def run(p, at, out, began, disk, watch, files, ours_alone):
    figures, numbers = [], {}
    def say(what, value):
        figures.append(f"{what}: {value}")
        print(figures[-1], flush=True)
        if isinstance(value, (int, float, list)):
            numbers[what] = value if isinstance(value, list) else [float(value)]
    moments = open(f"{out}/memory.txt", "w")
    def memory(when):
        m = Memory(p.pid)
        say(f"memory without that of the guest, KiB, {when}", m.own)
        moments.write(f"{when}: {m.own} KiB. Its greatest pieces, with what they could be at the most:\n" + "".join(f"{n:8} of {size:8}  {way}  {name}\n" for n, size, way, name in m.pieces) + "\n")
        moments.flush()
        return m

    serial = Serial(f"{at}/serial", began, f"{out}/serial.txt")
    qmp = Orders(f"{at}/qmp")
    qmp.order("query-status")
    say("seconds until the program answers, with its disk open", round(time.monotonic() - began, 3))
    serial.lines.append((time.monotonic() - began, ""))
    qmp.order("cont")
    def enter(which):
        _, when = serial.until(LOGIN, 300)
        parts([*serial.lines, (when, "login:")], which, say)
        serial.s.sendall(b"root\n")
        serial.until(PROMPT, 60)
        serial.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'")
        return when

    say("seconds from the start of the program to the login", round(enter("first start"), 2))
    for o in ("cat /etc/debian_version; . /etc/os-release; echo \"$PRETTY_NAME\"", "uname -srvm", "systemd-detect-virt", "nproc; free -m",
              "command -v lspci >/dev/null && lspci -nnk || for d in /sys/bus/pci/devices/*; do echo ${d##*/} $(cat $d/vendor $d/device $d/class) $(basename $(readlink $d/driver) 2>/dev/null); done",
              "lsblk -o NAME,TYPE,SIZE,FSTYPE,MOUNTPOINTS", "findmnt -no SOURCE,FSTYPE,OPTIONS /", "grep -E 'virtio|ttyS|acpi|timer' /proc/interrupts", "systemd-analyze", "systemctl --failed --no-legend; journalctl -b -p err --no-pager | tail -20"):
        print(f"# {o}\n{serial.ask(o)}\n", flush=True)
    say("seconds of processor until a moment after the login, with those of the guest", round(spent(p.pid), 2))
    kept_tables(serial, out)
    memory("a moment after the login")
    root = serial.ask("findmnt -no SOURCE /")
    assert re.fullmatch(r"/dev/vda\d+", root), root
    most = Most(p.pid)
    most.start()
    kept = serial.ask("head -c 200000000 /dev/urandom >/root/kept && sync && sha256sum /root/kept", 300)
    serial.ask(f"yes '{MARK[:47].decode()}' | head -c 1000000 >/root/mark && sync", 60)
    # The kernel says its own things in the middle.
    kept = re.search(r"[0-9a-f]{64}", kept)[0]
    say("SHA-256 of the 200 MB that were written in the disk", kept)
    # Each kind of reading several times, always from the disk: the guest forgets what it had. The digest is made by the guest, and is most of the first one.
    for what, order in (("and the same by its digest", "sha256sum /root/kept"), ("in pieces of 1 MiB without its cache", "dd if=/root/kept of=/dev/null bs=1M iflag=direct 2>/dev/null"),
                        ("in pieces of 4 KiB without its cache, the first 20 MB", "dd if=/root/kept of=/dev/null bs=4k count=5000 iflag=direct 2>/dev/null")):
        took, used = [], []
        for _ in range(READS):
            serial.ask("echo 3 >/proc/sys/vm/drop_caches")
            before = spent(p.pid)
            got = serial.ask(f"s=$(date +%s%N); {order}; e=$(date +%s%N); echo $(((e-s)/1000)) us", 300)
            used.append((spent(p.pid) - before) * 1000)
            assert kept in got or "sha256" not in order, got
            took.append(int(re.search(r"(\d+) us", got)[1]) / 1000)
        say(f"read back from the disk, {what}, ms", took)
        say(f"read back from the disk, {what}, ms of processor with those of the guest", used)
    say("memory without that of the guest, KiB, the most while it wrote and read them", most.end())
    memory("just after having written and read those 200 MB")
    time.sleep(20)
    say("memory of the guest that is in use, KiB", memory("20 seconds after").guest)
    before = spent(p.pid)
    time.sleep(60)
    say("processor at rest, with what its guest does, in thousandths of one", round((spent(p.pid) - before) / 60 * 1000, 2))

    again = time.monotonic() - began
    serial.lines[:] = [(again, "")]
    serial.s.sendall(b"reboot\n")
    say("seconds from `reboot` to the login", round(enter("restart") - again, 2))
    after = serial.ask("sha256sum /root/kept; cat /proc/uptime; journalctl --list-boots --no-pager | wc -l", 300)
    assert kept in after, f"after the restart: {after}"
    say("after the restart it is the same", kept)
    print(after)
    serial.s.sendall(b"poweroff\n")
    code = p.wait(120)
    say("the program ended by itself when the guest was turned off, with the code", code)
    assert code == 0
    watch.on = False
    watch.join()
    disk.looked_at()
    with open(f"{out}/programs.txt", "w") as f:
        f.write("Every program that ran in this computer while the machine was on, looked at four times a second:\n\n")
        f.writelines(f"{'has KVM ' if e in watch.kvm else '        '}{e}\n" for e in sorted(watch.seen))
        f.write("\n" + "".join(f"{digest(n)}  {n}\n" for n in files))
    moments.close()
    with open(f"{out}/figures.txt", "w") as f:
        f.write("\n".join(figures) + "\n")
    if not ours_alone:
        return numbers
    others = [e for e in watch.seen if "qemu" in e.lower()]
    assert not others, others
    assert watch.kvm == {files[0]}, watch.kvm
    say("programs of QEMU that ran", len(others))
    with open(f"{out}/figures.txt", "a") as f:
        f.write(figures[-1] + "\n")
    print("ok: Debian started, wrote in its disk and started again with it")
    return numbers


if __name__ == "__main__":
    main()
