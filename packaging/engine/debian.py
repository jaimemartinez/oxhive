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

With `--net` it has a card of VirtIO too, on a tap of this computer with the small server of DHCP of net.py: it asks for its address, takes 200 MB and gives them back, with the same sum at both ends, and again after starting again.
With `--disk ahci` its disk is in port 0 of the controller of q35, and with `--disk ide` in the first cable of the machine `pc`; in both there is a CD too, that it reads whole.

**What is made by hand without `--firmware`**: the kernel and its first disk are taken out of the image and given to the engine, which does before they begin what a firmware would: the first registers of the board, and the tables of ACPI in the memory."""
import argparse, base64, codecs, glob, hashlib, json, os, re, shutil, socket, statistics, subprocess, sys, tarfile, threading, time

MEMORY, CORES = 2048, 2
# The board, the devices, and how the guest calls its disk.
DISKS = {
    "virtio": ("q35", ["virtio-blk-pci,drive=disk0"], "vda"),
    "ahci": ("q35", ["ide-hd,drive=disk0,bus=ide.0", "ide-cd,drive=cd0,bus=ide.2,id=reader"], "sda"),
    "ide": ("pc", ["ide-hd,drive=disk0,bus=ide.0", "ide-cd,drive=cd0,bus=ide.1,id=reader"], "sda"),
}
DISC = 40 << 20
UUID = "11223344-5566-7788-99aa-bbccddeeff00"
SEABIOS, OVMF, VARIABLES = "/usr/share/seabios/bios-256k.bin", "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
# With --net: what listens at the other end, the module net.py, and how much goes.
OTHER, NET, TAKEN = None, None, 200_000_000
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
    kernel, first = (f"{at}/{max(n for n in names if n.startswith(p))}" for p in ("vmlinuz-", "initrd.img-"))
    assert os.path.getsize(kernel) and os.path.getsize(first)
    return kernel, first, line


class Serial:
    def __init__(self, path, began, out):
        self.s, self.began, self.heard = socket.socket(socket.AF_UNIX), began, ""
        for _ in range(1000):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.01)
        self.out, self.bell, self.ended, self.line = open(out, "w"), threading.Condition(), False, ""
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
    a.add_argument("--disk", choices=DISKS, default="virtio")
    a.add_argument("--firmware", choices=["seabios", "ovmf"])
    a.add_argument("--net", action="store_true")
    a = a.parse_args()
    at = "/var/tmp/debian"
    os.makedirs(at, exist_ok=True)
    if a.net:
        global OTHER, NET
        import net as NET
        NET.tap()
        NET.Dhcp().start()
        OTHER = NET.Transfers(TAKEN)
    if a.firmware:
        start = firmware(a.firmware, at)
        files = [SEABIOS] if a.firmware == "seabios" else [OVMF, VARIABLES]
    else:
        start, files = direct(a.img, a.image, at)
    if not a.beside:
        one(a.engine, a.img, a.image, a.out, at, start, files, True, a.disk)
        return
    got = {"ours": [], "theirs": []}
    for turn in range(a.turns):
        # Who goes first changes, or the second one would always find the files read.
        for who, program in (("ours", a.engine), ("theirs", a.beside))[:: 1 if turn % 2 == 0 else -1]:
            print(f"== {who}, turn {turn + 1}", flush=True)
            got[who].append(one(program, a.img, a.image, f"{a.out}/{who}-{turn + 1}", at, start, files, False, a.disk))
    compared(*(f"{a.out}/{w}-1" for w in got))
    with open(f"{a.out}/beside.txt", "w") as f:
        for what in got["ours"][0]:
            f.write(f"{what}\n" + "".join(f"    {who:7}{statistics.median(r[what] for r in rs):12.2f}   of {', '.join(f'{r[what]:.2f}' for r in rs)}\n" for who, rs in got.items()))
    with open(f"{a.out}/beside.txt") as f:
        print(f.read())


def one(program, img, image, out, at, start, files, ours_alone, disk):
    """One start of one program with a new disk; its figures."""
    os.makedirs(out, exist_ok=True)
    for n in ("disk.qcow2", "serial", "qmp"):
        if os.path.exists(f"{at}/{n}"):
            os.remove(f"{at}/{n}")
    sh(img, "create", "-f", "qcow2", "-b", image, "-F", "qcow2", f"{at}/disk.qcow2")
    board, devices, name = DISKS[disk]
    args = [program, "-machine", board, "-accel", "kvm", "-cpu", "host", "-smp", str(CORES), "-m", str(MEMORY), "-nodefaults", "-display", "none", "-uuid", UUID]
    args += start()
    args += ["-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none"]
    if disk != "virtio":
        with open(f"{at}/disc", "wb") as f:
            f.write(os.urandom(DISC))
        args += ["-drive", f"file={at}/disc,format=raw,if=none,id=cd0,readonly=on"]
    for d in devices:
        args += ["-device", d]
    if NET:
        args += ["-netdev", f"tap,id=net0,ifname={NET.TAP},script=no,downscript=no", "-device", "virtio-net-pci,netdev=net0,mac=52:54:00:77:00:01"]
    args += ["-serial", f"unix:{at}/serial,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off", "-S"]
    with open(f"{out}/order.txt", "w") as f:
        f.write(" \\\n    ".join(a if re.fullmatch(r"[\w./:=,+-]+", a) else f"'{a}'" for a in args) + "\n")
    watch = Watch()
    watch.start()
    began = time.monotonic()
    with open(f"{out}/engine.txt", "w") as said:
        p = subprocess.Popen(args, stderr=said)
    try:
        return run(p, at, out, began, img, watch, [program, img, *files], ours_alone, name)
    except BaseException:
        with open(f"{out}/engine.txt") as f:
            print("the engine said:", f.read()[-3000:])
        print("its end:", p.poll())
        p.kill()
        raise
    finally:
        watch.on = False


def run(p, at, out, began, img, watch, files, ours_alone, name):
    figures, numbers = [], {}
    def say(what, value):
        figures.append(f"{what}: {value}")
        print(figures[-1], flush=True)
        if isinstance(value, (int, float)):
            numbers[what] = float(value)
    moments = open(f"{out}/memory.txt", "w")
    def memory(when):
        m = Memory(p.pid)
        say(f"memory without that of the guest, KiB, {when}", m.own)
        moments.write(f"{when}: {m.own} KiB. Its greatest pieces, with what they could be at the most:\n" + "".join(f"{n:8} of {size:8}  {way}  {name}\n" for n, size, way, name in m.pieces) + "\n")
        moments.flush()
        return m

    serial = Serial(f"{at}/serial", began, f"{out}/serial.txt")
    qmp = socket.socket(socket.AF_UNIX)
    qmp.connect(f"{at}/qmp")
    qmp = qmp.makefile("rw")
    def order(name):
        qmp.write(json.dumps({"execute": name}) + "\n")
        qmp.flush()
        while "return" not in (got := json.loads(qmp.readline())):
            assert "error" not in got, got
    qmp.readline()
    order("qmp_capabilities")
    order("cont")
    def enter():
        _, when = serial.until(LOGIN, 300)
        serial.s.sendall(b"root\n")
        serial.until(PROMPT, 60)
        serial.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'")
        return when

    def network(when):
        """Its address by DHCP, and the same bytes in both ways."""
        if not NET:
            return
        said = serial.ask(f"for n in $(seq 300); do ip -4 -o addr | grep -q ' {NET.THERE}/' && break; sleep 0.1; done; ip -4 -o addr; cut -d' ' -f1 /proc/uptime", 60)
        assert f" {NET.THERE}/" in said, f"it has no address by DHCP {when}: {said}"
        print(said, flush=True)
        got = serial.ask(f"exec 3<>/dev/tcp/{NET.HERE}/5001; echo {TAKEN} >&3; sha256sum <&3; exec 3>&-", 300)
        assert OTHER.sum(TAKEN) in got, f"what it took is not the same {when}: {got}"
        end = time.monotonic() + 10
        while len(OTHER.gave) == gave[0] and time.monotonic() < end:
            time.sleep(0.01)
        gave[0] = len(OTHER.gave)
        say(f"MB each second that it took by the net, {when}", round(TAKEN / 1e6 / OTHER.gave[-1][1], 1))
        before = len(OTHER.took)
        got = serial.ask(f"head -c {TAKEN} /dev/urandom >/dev/shm/up; sha256sum /dev/shm/up; cat /dev/shm/up >/dev/tcp/{NET.HERE}/5002; rm /dev/shm/up", 300)
        its, n, seconds = OTHER.last_taken(before)
        assert its in got and n == TAKEN, f"what it gave is not the same {when}: {n} bytes, {its}, and it says {got}"
        say(f"MB each second that it gave by the net, {when}", round(TAKEN / 1e6 / seconds, 1))

    gave = [len(OTHER.gave) if OTHER else 0]
    say("seconds from the start of the program to the login", round(enter(), 2))
    for o in ("cat /etc/debian_version; . /etc/os-release; echo \"$PRETTY_NAME\"", "uname -srvm", "systemd-detect-virt", "nproc; free -m",
              "command -v lspci >/dev/null && lspci -nnk || for d in /sys/bus/pci/devices/*; do echo ${d##*/} $(cat $d/vendor $d/device $d/class) $(basename $(readlink $d/driver) 2>/dev/null); done",
              "lsblk -o NAME,TYPE,SIZE,FSTYPE,MOUNTPOINTS", "findmnt -no SOURCE,FSTYPE,OPTIONS /", "grep -E 'virtio|ahci|ata_piix|ttyS|acpi|timer' /proc/interrupts", "systemd-analyze", "systemctl --failed --no-legend; journalctl -b -p err --no-pager | tail -20"):
        print(f"# {o}\n{serial.ask(o)}\n", flush=True)
    kept_tables(serial, out)
    memory("a moment after the login")
    root = serial.ask("findmnt -no SOURCE /")
    assert re.fullmatch(rf"/dev/{name}\d+", root), root
    if name != "vda":
        print(serial.ask("dmesg | grep -iE '\\bata[0-9]|ahci|sd [0-9]|sr0' | head -60"))
        disc = digest(f"{at}/disc")
        took = serial.ask("s=$(date +%s%N); sha256sum /dev/sr0; e=$(date +%s%N); echo $(((e-s)/1000000)) ms", 120)
        assert disc in took, f"the CD: {took}"
        say(f"the {DISC >> 20} MiB of its CD, the same, in ms", int(re.search(r"(\d+) ms", took)[1]))
    most = Most(p.pid)
    most.start()
    kept = serial.ask("head -c 200000000 /dev/urandom >/root/kept && sync && sha256sum /root/kept", 300)
    # The kernel says its own things in the middle.
    kept = re.search(r"[0-9a-f]{64}", kept)[0]
    say("SHA-256 of the 200 MB that were written in the disk", kept)
    seconds = serial.ask("echo 3 >/proc/sys/vm/drop_caches; s=$(date +%s%N); sha256sum /root/kept; e=$(date +%s%N); echo $(((e-s)/1000000)) ms", 300)
    assert kept in seconds, seconds
    say("memory without that of the guest, KiB, the most while it wrote and read them", most.end())
    memory("just after having written and read those 200 MB")
    say("read back from the disk, not from the memory of the guest, and the same, in ms", int(re.search(r"(\d+) ms", seconds)[1]))
    time.sleep(20)
    say("memory of the guest that is in use, KiB", memory("20 seconds after").guest)
    before = spent(p.pid)
    time.sleep(60)
    say("processor at rest, with what its guest does, in thousandths of one", round((spent(p.pid) - before) / 60 * 1000, 2))

    network("before the restart")

    again = time.monotonic() - began
    serial.s.sendall(b"reboot\n")
    say("seconds from `reboot` to the login", round(enter() - again, 2))
    after = serial.ask("sha256sum /root/kept; cat /proc/uptime; journalctl --list-boots --no-pager | wc -l", 300)
    assert kept in after, f"after the restart: {after}"
    say("after the restart it is the same", kept)
    print(after)
    if name != "vda":
        wrong = serial.ask("dmesg | grep -iE 'exception Emask|failed command|hard resetting|I/O error|lost interrupt|timed out' | head")
        assert not wrong, wrong
    network("after the restart")
    serial.s.sendall(b"poweroff\n")
    code = p.wait(120)
    say("the program ended by itself when the guest was turned off, with the code", code)
    assert code == 0
    watch.on = False
    watch.join()
    print(sh(img, "check", f"{at}/disk.qcow2"))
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
